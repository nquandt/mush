//! The portal in mushd: a browser with a passkey is the control device. See section 9.1 of the
//! architecture.
//!
//! This mushd holds no key that controls a machine. The browser signs each order with its
//! session key, or with the passkey for `root`. This mushd only prepares the bytes to sign and
//! forwards the signed order. The target machine checks it.
//!
//! A request carries the grant in the header `x-mush-grant`, and the signed orders in
//! `x-mush-orders`. If an order is missing, the answer is 428 with the orders to sign. The page
//! signs them and sends the same request again.
use anyhow::{Context, Result};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use mush_core::{
    Caps, Key,
    passkey::{Assertion, Grant, MAX_SESSION_MS, Order, Proof, Request, SignedGrant, SignedOrder},
};
use mush_net::{Node, now_ms};
use mush_ops::{Op, seal::op_hash};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

pub const GRANT_HEADER: &str = "x-mush-grant";
pub const ORDERS_HEADER: &str = "x-mush-orders";
/// The rights that the portal asks for. A session never has `root` or `manage`.
const SESSION_CAPS: Caps = Caps::VIEW.with(Caps::USER);

/// The browser of one request: its grant, and the orders that it signed.
pub struct Browser {
    pub grant: SignedGrant,
    /// The rights of the session key, from the grant and the roster.
    pub caps: Caps,
    given: Mutex<Vec<Given>>,
}

tokio::task_local! {
    /// The browser of the request. Only in the portal of a mushd.
    pub static BROWSER: Arc<Browser>;
}

/// The browser of this request, if the portal is in mushd.
pub fn current() -> Option<Arc<Browser>> {
    BROWSER.try_with(Arc::clone).ok()
}

/// An order that the browser signed.
struct Given {
    order: Order,
    proof: GivenProof,
}

enum GivenProof {
    Session(Vec<u8>),
    Passkey(Vec<u8>, Assertion),
}

#[derive(Deserialize)]
pub struct AssertionJson {
    pub auth_data: String,
    pub client_data: String,
    pub signature: String,
}

impl AssertionJson {
    fn decode(&self) -> Result<Assertion> {
        Ok(Assertion {
            auth_data: B64.decode(&self.auth_data)?,
            client_data: B64.decode(&self.client_data)?,
            signature: B64.decode(&self.signature)?,
        })
    }
}

#[derive(Deserialize)]
struct GivenJson {
    order: String,
    signature: Option<String>,
    passkey: Option<String>,
    assertion: Option<AssertionJson>,
}

/// The orders that a request must have. The answer 428 contains them.
#[derive(Debug)]
pub struct Missing(pub Vec<Value>);

impl std::fmt::Display for Missing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the browser must sign {} orders", self.0.len())
    }
}

impl std::error::Error for Missing {}

impl Browser {
    /// Reads the headers of a request. The error is for a person.
    pub fn from_headers(node: &Node, grant: Option<&str>, orders: Option<&str>) -> Result<Browser> {
        let grant = grant.context("sign in with a passkey")?;
        let grant: SignedGrant = B64
            .decode(grant.trim())
            .ok()
            .and_then(|b| postcard::from_bytes(&b).ok())
            .context("the sign-in is not correct: sign in again")?;
        let caps = grant
            .check(&node.roster(), now_ms())
            .map_err(|e| anyhow::anyhow!("{e}: sign in again"))?;
        let given = match orders {
            Some(text) if !text.is_empty() => parse_orders(text)?,
            _ => vec![],
        };
        Ok(Browser {
            grant,
            caps,
            given: Mutex::new(given),
        })
    }

    fn find(&self, machine: &Key, hash: &[u8; 32], take: bool) -> Option<SignedOrder> {
        let mut given = self.given.lock().unwrap_or_else(|e| e.into_inner());
        let i = given
            .iter()
            .position(|g| g.order.machine == *machine && g.order.op == *hash)?;
        let g = if take {
            given.remove(i)
        } else {
            let g = &given[i];
            Given {
                order: g.order.clone(),
                proof: match &g.proof {
                    GivenProof::Session(s) => GivenProof::Session(s.clone()),
                    GivenProof::Passkey(p, a) => GivenProof::Passkey(p.clone(), a.clone()),
                },
            }
        };
        let proof = match g.proof {
            GivenProof::Session(signature) => Proof::Session {
                grant: self.grant.clone(),
                signature,
            },
            GivenProof::Passkey(passkey, assertion) => Proof::Passkey { passkey, assertion },
        };
        Some(SignedOrder {
            order: g.order,
            proof,
        })
    }

    /// The signed order for this operation on this machine. It can be used one time.
    pub fn take(&self, node: &Node, machine: &Key, op: &Op) -> Result<SignedOrder> {
        let hash = op_hash(op)?;
        match self.find(machine, &hash, true) {
            Some(o) => Ok(o),
            None => Err(Missing(vec![need(node, machine, op)?]).into()),
        }
    }

    /// Before a request starts many sessions: are all the orders there? If one is missing, the
    /// error asks for all of them again, so that no session runs two times.
    pub fn ready(&self, node: &Node, ops: &[(Key, &Op)]) -> Result<()> {
        let mut missing = false;
        for (k, op) in ops {
            if self.find(k, &op_hash(op)?, false).is_none() {
                missing = true;
            }
        }
        if !missing {
            return Ok(());
        }
        let all = ops
            .iter()
            .map(|(k, op)| need(node, k, op))
            .collect::<Result<_>>()?;
        Err(Missing(all).into())
    }
}

fn parse_orders(text: &str) -> Result<Vec<Given>> {
    let bytes = B64
        .decode(text.trim())
        .context("the orders are not correct")?;
    let list: Vec<GivenJson> =
        serde_json::from_slice(&bytes).context("the orders are not correct")?;
    if list.len() > 1000 {
        anyhow::bail!("too many orders");
    }
    list.into_iter()
        .map(|g| {
            let order: Order = postcard::from_bytes(&B64.decode(&g.order)?)?;
            let proof = match (g.signature, g.passkey, g.assertion) {
                (Some(s), None, None) => GivenProof::Session(B64.decode(s)?),
                (None, Some(p), Some(a)) => GivenProof::Passkey(B64.decode(p)?, a.decode()?),
                _ => anyhow::bail!("an order needs a signature, or a passkey and an assertion"),
            };
            Ok(Given { order, proof })
        })
        .collect::<Result<_>>()
        .context("the orders are not correct")
}

/// A new order, for the browser to sign.
fn need(node: &Node, machine: &Key, op: &Op) -> Result<Value> {
    let nonce: [u8; 16] = mush_core::Secret::generate().public().0[..16]
        .try_into()
        .expect("16 of 32 bytes");
    let order = Order {
        mesh: node.roster().mesh,
        machine: *machine,
        op: op_hash(op)?,
        at: now_ms(),
        nonce,
    };
    Ok(json!({
        "machine": machine.to_string(),
        "order": B64.encode(postcard::to_stdvec(&order)?),
        "bytes": B64.encode(order.bytes()),
        "challenge": B64.encode(order.challenge()),
        "root": op.needs().has(Caps::ROOT),
        "what": op.summary(),
    }))
}

// ---- sign-in, before a grant ----

/// What a page needs before the sign-in. It shows no machines.
pub fn hello(node: &Node, rp: &str) -> Value {
    let r = node.roster();
    let me = r.machines.get(&node.key()).map(|m| m.name.clone());
    let passkeys: Vec<String> = r
        .passkeys
        .iter()
        .filter(|(_, p)| !p.removed && p.rp == rp)
        .map(|(id, _)| B64.encode(id))
        .collect();
    json!({
        "version": env!("CARGO_PKG_VERSION"),
        "mesh": { "name": r.name, "id": r.mesh.to_string() },
        "machine": me,
        "rp": rp,
        "passkeys": passkeys,
    })
}

/// The DER prefix of a P-256 public key in SubjectPublicKeyInfo. WebAuthn `getPublicKey()` gives it.
const P256_SPKI: [u8; 26] = [
    0x30, 0x59, 0x30, 0x13, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01, 0x06, 0x08, 0x2a,
    0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07, 0x03, 0x42, 0x00,
];

#[derive(Deserialize)]
pub struct RequestBody {
    pub id: String,
    /// SubjectPublicKeyInfo, from `getPublicKey()`.
    pub public: String,
    pub name: String,
}

/// A new passkey asks to become a controller. The owner approves the text on a control device.
pub fn request(node: &Node, rp: &str, origin: &str, b: &RequestBody) -> Result<Value> {
    let spki = B64.decode(&b.public)?;
    let public = spki
        .strip_prefix(P256_SPKI.as_slice())
        .filter(|p| p.len() == 65)
        .context("the passkey must use P-256 (ES256)")?
        .to_vec();
    let name = b.name.trim().to_string();
    if !mush_core::statement::good_name(&name) {
        anyhow::bail!("the name of the browser can contain only a-z, 0-9 and -, and 63 characters");
    }
    let r = Request {
        id: B64.decode(&b.id)?,
        public,
        rp: rp.into(),
        origin: origin.into(),
        name,
    };
    let text = r.to_text();
    Request::from_text(&text).context("the passkey is not correct")?;
    Ok(json!({
        "request": text,
        "code": r.code(node.roster().mesh),
        "command": format!("mush passkey approve {text}"),
    }))
}

/// The first half of a sign-in: the grant to sign. It does not name the passkey yet.
pub fn grant_start(node: &Node, session: &str) -> Result<Value> {
    let session = Key(B64
        .decode(session)?
        .try_into()
        .ok()
        .context("the session key must have 32 bytes")?);
    let now = now_ms();
    let grant = Grant {
        mesh: node.roster().mesh,
        passkey: vec![],
        session,
        caps: SESSION_CAPS,
        made: now,
        not_after: now + MAX_SESSION_MS,
    };
    Ok(json!({
        "grant": B64.encode(postcard::to_stdvec(&grant)?),
        "challenge": B64.encode(grant.challenge()),
    }))
}

#[derive(Deserialize)]
pub struct GrantBody {
    pub grant: String,
    pub passkey: String,
    pub assertion: AssertionJson,
}

/// The second half: the passkey signed. Gives the value for `x-mush-grant`.
pub fn grant_finish(node: &Node, b: &GrantBody) -> Result<Value> {
    let mut grant: Grant = postcard::from_bytes(&B64.decode(&b.grant)?)?;
    grant.passkey = B64.decode(&b.passkey)?;
    let signed = SignedGrant {
        grant,
        assertion: b.assertion.decode()?,
    };
    let r = node.roster();
    let caps = signed
        .check(&r, now_ms())
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    let name = r
        .passkeys
        .get(&signed.grant.passkey)
        .map(|p| p.name.clone());
    Ok(json!({
        "token": B64.encode(postcard::to_stdvec(&signed)?),
        "name": name,
        "caps": crate::ui::cap_names(caps),
        "until": signed.grant.not_after,
    }))
}
