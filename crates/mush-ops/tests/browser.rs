//! An order from a browser, forwarded by a mushd, to a helper in the same process.
use anyhow::bail;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use mush_core::{passkey::*, statement::join, *};
use mush_ops::{
    Op, What, Who,
    client::Session,
    helper::{Gate, serve},
    seal::op_hash,
};
use p256::ecdsa::{Signature, SigningKey, signature::Signer};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};
use tokio::io::{duplex, split};

const ORIGIN: &str = "https://mush.example.com";
const RP: &str = "mush.example.com";
const ID: &[u8] = b"credential-1";

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}

struct Chip(SigningKey);

impl Chip {
    fn sign(&self, challenge: &[u8; 32], flags: u8) -> Assertion {
        let client_data = format!(
            r#"{{"type":"webauthn.get","challenge":"{}","origin":"{ORIGIN}"}}"#,
            URL_SAFE_NO_PAD.encode(challenge)
        )
        .into_bytes();
        let mut auth_data = Sha256::digest(RP.as_bytes()).to_vec();
        auth_data.extend_from_slice(&[flags, 0, 0, 0, 1]);
        let mut message = auth_data.clone();
        message.extend_from_slice(&Sha256::digest(&client_data));
        let sig: Signature = self.0.sign(&message);
        Assertion {
            auth_data,
            client_data,
            signature: sig.to_der().as_bytes().to_vec(),
        }
    }
}

struct Machine {
    store: Mutex<Store>,
    key: Key,
    seen: Mutex<HashSet<[u8; 16]>>,
}

impl Gate for Machine {
    fn mesh(&self) -> Id {
        self.store.lock().unwrap().mesh()
    }
    fn machine(&self) -> Key {
        self.key
    }
    fn caps(&self, key: &Key) -> anyhow::Result<Caps> {
        Ok(self.store.lock().unwrap().roster().caps(key))
    }
    fn default_user(&self) -> Option<String> {
        None
    }
    fn can_change_user(&self) -> bool {
        false
    }
    fn record(&self, _: &str, _: &Op, _: &str) {}
    fn worker(&self) -> Vec<String> {
        vec![env!("CARGO_BIN_EXE_mush-test-worker").into()]
    }
    fn order(&self, o: &SignedOrder, op: &[u8; 32]) -> anyhow::Result<(Vec<u8>, Caps)> {
        let found = o.check(self.store.lock().unwrap().roster(), &self.key, op, now())?;
        if !self.seen.lock().unwrap().insert(o.order.nonce) {
            bail!("this order came before");
        }
        Ok(found)
    }
    fn passkey_caps(&self, id: &[u8]) -> anyhow::Result<Caps> {
        Ok(self.store.lock().unwrap().roster().passkey_caps(id))
    }
}

fn echo(who: Who) -> Op {
    let command = if cfg!(windows) {
        vec!["cmd.exe".into(), "/d".into(), "/c".into(), "echo hi".into()]
    } else {
        vec!["sh".into(), "-c".into(), "echo hi".into()]
    };
    Op {
        who,
        what: What::Run {
            command,
            dir: None,
            window: None,
            term: None,
        },
    }
}

/// The helper of the machine, and the side of the mushd that forwards.
async fn send(m: &Arc<Machine>, order: &SignedOrder, op: &Op) -> anyhow::Result<Session> {
    let (near, far) = duplex(64 * 1024);
    let g = m.clone();
    tokio::spawn(async move {
        let (r, w) = split(far);
        serve(&*g, Box::new(r), Box::new(w)).await
    });
    let (r, w) = split(near);
    Session::open_order(Box::new(r), Box::new(w), order, op).await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_browser_order_runs_once_and_only_with_its_rights() {
    let chip = Chip(SigningKey::from_slice(&[7; 32]).unwrap());
    let root = Root::generate().secret();
    let mut store = Store::new(Statement::genesis(&root, "home").unwrap()).unwrap();
    let invite = Secret::generate();
    store
        .sign(
            &root,
            Kind::InviteOpen {
                key: invite.public(),
                uses: 1,
                not_after: u64::MAX,
                tags: vec![],
            },
        )
        .unwrap();
    let nas = Secret::generate();
    assert_eq!(
        store
            .insert([join(&invite, &nas, store.mesh(), "nas").unwrap()])
            .1,
        []
    );
    store
        .sign(
            &root,
            Kind::PasskeyAdd {
                id: ID.to_vec(),
                public: chip
                    .0
                    .verifying_key()
                    .to_encoded_point(false)
                    .as_bytes()
                    .to_vec(),
                rp: RP.into(),
                origins: vec![ORIGIN.into()],
                name: "phone".into(),
                caps: Caps::parse("view,user,root").unwrap(),
            },
        )
        .unwrap();
    let mesh = store.mesh();
    let m = Arc::new(Machine {
        store: Mutex::new(store),
        key: nas.public(),
        seen: Mutex::default(),
    });

    // One tap: the grant for the session key of the tab.
    let session = Secret::generate();
    let grant = Grant {
        mesh,
        passkey: ID.to_vec(),
        session: session.public(),
        caps: Caps::ALL,
        made: now(),
        not_after: now() + 3_600_000,
    };
    let grant = SignedGrant {
        assertion: chip.sign(&grant.challenge(), 0x01),
        grant,
    };
    let by_session = |op: &Op, machine: Key| {
        let order = Order {
            mesh,
            machine,
            op: op_hash(op).unwrap(),
            at: now(),
            nonce: keys::random(),
        };
        SignedOrder {
            proof: Proof::Session {
                grant: grant.clone(),
                signature: session.sign(&order.bytes()).to_vec(),
            },
            order,
        }
    };

    let op = echo(Who::Default);
    let order = by_session(&op, nas.public());
    let (code, out, _) = send(&m, &order, &op)
        .await
        .unwrap()
        .collect()
        .await
        .unwrap();
    assert_eq!((code, String::from_utf8(out).unwrap().trim()), (0, "hi"));

    let again = send(&m, &order, &op).await.err().expect("a copy must fail");
    assert!(again.to_string().contains("came before"), "{again:#}");

    // A changed operation with the old order.
    let other = echo(Who::Named("someone".into()));
    let changed = send(&m, &by_session(&op, nas.public()), &other)
        .await
        .err()
        .expect("a different operation must fail");
    assert!(
        changed.to_string().contains("different operation"),
        "{changed:#}"
    );

    // Root with only the session key.
    let root_op = Op {
        who: Who::Root,
        what: What::Reboot,
    };
    let no_root = send(&m, &by_session(&root_op, nas.public()), &root_op)
        .await
        .err()
        .expect("root needs a tap");
    assert!(no_root.to_string().contains("right"), "{no_root:#}");

    // An order for a different machine.
    let wrong = send(&m, &by_session(&op, Secret::generate().public()), &op)
        .await
        .err()
        .expect("a different machine must fail");
    assert!(
        wrong.to_string().contains("different mesh or machine"),
        "{wrong:#}"
    );

    // A removed passkey.
    m.store
        .lock()
        .unwrap()
        .sign(&root, Kind::PasskeyRemove { id: ID.to_vec() })
        .unwrap();
    let gone = send(&m, &by_session(&op, nas.public()), &op)
        .await
        .err()
        .expect("a removed passkey must fail");
    assert!(gone.to_string().contains("removed"), "{gone:#}");
}
