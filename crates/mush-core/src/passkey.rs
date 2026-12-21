//! Orders from a browser (section 9.1 of the architecture).
//!
//! A passkey in the roster signs a **grant** for a session key of one browser tab. The session
//! key then signs each **order**. For `root` the passkey signs the order itself. The machine
//! that runs the order checks all of this; the machine that serves the page only forwards it.
//!
//! A passkey signs with WebAuthn: the signed bytes are `authenticatorData ||
//! SHA-256(clientDataJSON)`, and the JSON holds our challenge and the origin of the page.
use crate::{
    keys::Key,
    roster::{Passkey, Roster},
    statement::{Caps, Id},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use p256::ecdsa::{Signature, VerifyingKey, signature::Verifier};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// The longest session.
pub const MAX_SESSION_MS: u64 = 12 * 60 * 60 * 1000;
/// An order is good this long before and after its time. The machine keeps the random numbers
/// of this time, so it refuses a copy.
pub const ORDER_WINDOW_MS: u64 = 2 * 60 * 1000;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Assertion {
    pub auth_data: Vec<u8>,
    pub client_data: Vec<u8>,
    /// ASN.1 DER, as WebAuthn gives it.
    pub signature: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Grant {
    pub mesh: Id,
    pub passkey: Vec<u8>,
    pub session: Key,
    pub caps: Caps,
    pub made: u64,
    pub not_after: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedGrant {
    pub grant: Grant,
    pub assertion: Assertion,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Order {
    pub mesh: Id,
    pub machine: Key,
    /// The hash of the operation, as the program that runs it encodes it.
    pub op: [u8; 32],
    pub at: u64,
    pub nonce: [u8; 16],
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Proof {
    /// The session key signed the order. 64 bytes of Ed25519.
    Session {
        grant: SignedGrant,
        signature: Vec<u8>,
    },
    /// The passkey signed the order. Necessary for `root`.
    Passkey {
        passkey: Vec<u8>,
        assertion: Assertion,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedOrder {
    pub order: Order,
    pub proof: Proof,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum Refusal {
    #[error("the passkey is not in the roster, or it was removed")]
    Unknown,
    #[error("the passkey signature is not correct")]
    Signature,
    #[error("the page or the domain is not one that the passkey may use")]
    Origin,
    #[error("the session ended, or it is too long")]
    Expired,
    #[error("the order is too old, or its clock is wrong")]
    Time,
    #[error("the order is for a different mesh or machine, or for a different operation")]
    Target,
    #[error("the order needs a right that it does not have")]
    Rights,
}

fn hash(context: &str, bytes: &[u8]) -> [u8; 32] {
    blake3::derive_key(context, bytes)
}

impl Grant {
    /// The WebAuthn challenge for this grant. It does not contain the passkey: the browser must
    /// know the challenge before the owner selects a passkey. Only the passkey in `passkey` can
    /// make a signature that the check accepts.
    pub fn challenge(&self) -> [u8; 32] {
        let parts = (
            self.mesh,
            self.session,
            self.caps,
            self.made,
            self.not_after,
        );
        hash(
            "mush passkey grant 1",
            &postcard::to_stdvec(&parts).expect("plain data always encodes"),
        )
    }
}

/// A browser asks to become a controller: the text that the owner approves on a control device.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    pub id: Vec<u8>,
    pub public: Vec<u8>,
    pub rp: String,
    pub origin: String,
    pub name: String,
}

const REQUEST: &str = "mushpk1-";

impl Request {
    pub fn to_text(&self) -> String {
        let bytes = postcard::to_stdvec(self).expect("plain data always encodes");
        format!("{REQUEST}{}", URL_SAFE_NO_PAD.encode(bytes))
    }

    pub fn from_text(text: &str) -> Option<Request> {
        let bytes = URL_SAFE_NO_PAD
            .decode(text.trim().strip_prefix(REQUEST)?)
            .ok()?;
        let r: Request = postcard::from_bytes(&bytes).ok()?;
        VerifyingKey::from_sec1_bytes(&r.public).ok()?;
        (!r.id.is_empty() && r.id.len() <= 255 && crate::statement::good_name(&r.name)).then_some(r)
    }

    /// The check code that both screens show.
    pub fn code(&self, mesh: Id) -> String {
        crate::keys::check_code(&[&mesh.0, &self.id, &self.public])
    }
}

impl Order {
    pub fn bytes(&self) -> Vec<u8> {
        let mut b = b"mush order 1\0".to_vec();
        b.extend(postcard::to_stdvec(self).expect("plain data always encodes"));
        b
    }

    /// The WebAuthn challenge when the passkey signs the order itself.
    pub fn challenge(&self) -> [u8; 32] {
        hash("mush passkey order 1", &self.bytes())
    }
}

/// Checks one WebAuthn signature of `p` over `challenge`. `verified`: the user must have given
/// a PIN, a finger or a face, not only a touch.
pub fn check_assertion(
    p: &Passkey,
    challenge: &[u8; 32],
    a: &Assertion,
    verified: bool,
) -> Result<(), Refusal> {
    #[derive(Deserialize)]
    struct Client<'a> {
        #[serde(rename = "type")]
        kind: &'a str,
        challenge: &'a str,
        origin: &'a str,
    }
    let c: Client = serde_json::from_slice(&a.client_data).map_err(|_| Refusal::Signature)?;
    if c.kind != "webauthn.get" || c.challenge != URL_SAFE_NO_PAD.encode(challenge) {
        return Err(Refusal::Signature);
    }
    if !p.origins.iter().any(|o| o == c.origin) {
        return Err(Refusal::Origin);
    }
    let d = &a.auth_data;
    if d.len() < 37 || d[..32] != Sha256::digest(p.rp.as_bytes())[..] {
        return Err(Refusal::Origin);
    }
    let flags = d[32];
    let (present, user_verified) = (flags & 0x01 != 0, flags & 0x04 != 0);
    if !present || (verified && !user_verified) {
        return Err(Refusal::Signature);
    }
    let key = VerifyingKey::from_sec1_bytes(&p.public).map_err(|_| Refusal::Signature)?;
    let sig = Signature::from_der(&a.signature).map_err(|_| Refusal::Signature)?;
    let mut message = d.clone();
    message.extend_from_slice(&Sha256::digest(&a.client_data));
    key.verify(&message, &sig).map_err(|_| Refusal::Signature)
}

impl SignedOrder {
    /// Checks the order for this machine and this operation. Gives the passkey and the rights
    /// of the order. The caller must refuse an order with a random number that it saw before.
    pub fn check(
        &self,
        r: &Roster,
        machine: &Key,
        op: &[u8; 32],
        now: u64,
    ) -> Result<(Vec<u8>, Caps), Refusal> {
        let o = &self.order;
        if o.mesh != r.mesh || o.machine != *machine || o.op != *op {
            return Err(Refusal::Target);
        }
        if o.at.abs_diff(now) > ORDER_WINDOW_MS {
            return Err(Refusal::Time);
        }
        let found = |id: &[u8]| match r.passkeys.get(id) {
            Some(p) if !p.removed => Ok(p),
            _ => Err(Refusal::Unknown),
        };
        match &self.proof {
            Proof::Passkey { passkey, assertion } => {
                let p = found(passkey)?;
                check_assertion(p, &o.challenge(), assertion, true)?;
                Ok((passkey.clone(), p.caps))
            }
            Proof::Session { grant, signature } => {
                let caps = grant.check(r, now)?;
                let sig: &[u8; 64] = signature
                    .as_slice()
                    .try_into()
                    .map_err(|_| Refusal::Signature)?;
                if !grant.grant.session.verify(&o.bytes(), sig) {
                    return Err(Refusal::Signature);
                }
                Ok((grant.grant.passkey.clone(), caps))
            }
        }
    }
}

impl SignedGrant {
    /// Checks the grant. Gives the rights of the session key: never `root` or `manage`, because
    /// those need a new tap.
    pub fn check(&self, r: &Roster, now: u64) -> Result<Caps, Refusal> {
        let g = &self.grant;
        let p = match r.passkeys.get(&g.passkey) {
            Some(p) if !p.removed => p,
            _ => return Err(Refusal::Unknown),
        };
        if g.mesh != r.mesh {
            return Err(Refusal::Target);
        }
        if g.not_after < now
            || g.not_after.saturating_sub(g.made) > MAX_SESSION_MS
            || g.made > now + ORDER_WINDOW_MS
        {
            return Err(Refusal::Expired);
        }
        check_assertion(p, &g.challenge(), &self.assertion, false)?;
        Ok(g.caps.and(p.caps).without(Caps::ROOT).without(Caps::MANAGE))
    }
}

/// The rights that the order must have, so that the check above gives a clear refusal.
pub fn need(have: Caps, need: Caps) -> Result<(), Refusal> {
    if have.has(need) {
        Ok(())
    } else {
        Err(Refusal::Rights)
    }
}
