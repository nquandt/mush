//! Orders from a browser: a test authenticator signs like WebAuthn.
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use mush_core::{passkey::*, *};
use p256::ecdsa::{Signature, SigningKey, signature::Signer};
use sha2::{Digest, Sha256};

const ORIGIN: &str = "https://mush.example.com";
const RP: &str = "mush.example.com";
const NOW: u64 = 1_800_000_000_000;

/// A test authenticator.
struct Chip(SigningKey);

impl Chip {
    fn new() -> Chip {
        Chip(SigningKey::from_slice(&[7; 32]).unwrap())
    }
    fn public(&self) -> Vec<u8> {
        self.0
            .verifying_key()
            .to_encoded_point(false)
            .as_bytes()
            .to_vec()
    }
    fn sign(&self, challenge: &[u8; 32], origin: &str, flags: u8) -> Assertion {
        let client_data = format!(
            r#"{{"type":"webauthn.get","challenge":"{}","origin":"{origin}","crossOrigin":false}}"#,
            URL_SAFE_NO_PAD.encode(challenge)
        )
        .into_bytes();
        let mut auth_data = Sha256::digest(RP.as_bytes()).to_vec();
        auth_data.push(flags);
        auth_data.extend_from_slice(&[0, 0, 0, 1]);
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

const ID: &[u8] = b"credential-1";

fn mesh_with_passkey(chip: &Chip, caps: Caps, by_root: bool) -> (Store, Secret, Key) {
    let root = Root::generate().secret();
    let mut store = Store::new(Statement::genesis(&root, "home").unwrap()).unwrap();
    let invite = Secret::generate();
    store
        .sign(
            &root,
            Kind::InviteOpen {
                key: invite.public(),
                uses: 10,
                not_after: u64::MAX,
                tags: vec![],
            },
        )
        .unwrap();
    let m = Secret::generate();
    let s = statement::join(&invite, &m, store.mesh(), "nas").unwrap();
    assert_eq!(store.insert([s]).1, []);
    // A controller with only `view` and `manage`.
    let small = Secret::generate();
    store
        .sign(
            &root,
            Kind::ControllerAdd {
                key: small.public(),
                name: "small".into(),
                caps: Caps::parse("view,manage").unwrap(),
            },
        )
        .unwrap();
    let signer = if by_root { &root } else { &small };
    store
        .sign(
            signer,
            Kind::PasskeyAdd {
                id: ID.to_vec(),
                public: chip.public(),
                rp: RP.into(),
                origins: vec![ORIGIN.into()],
                name: "phone".into(),
                caps,
            },
        )
        .unwrap();
    (store, root, m.public())
}

fn session(chip: &Chip, mesh: Id, caps: Caps, origin: &str) -> (Secret, SignedGrant) {
    let key = Secret::generate();
    let grant = Grant {
        mesh,
        passkey: ID.to_vec(),
        session: key.public(),
        caps,
        made: NOW - 1000,
        not_after: NOW + 3_600_000,
    };
    let assertion = chip.sign(&grant.challenge(), origin, 0x01);
    (key, SignedGrant { grant, assertion })
}

fn order(mesh: Id, machine: Key, op: [u8; 32]) -> Order {
    Order {
        mesh,
        machine,
        op,
        at: NOW,
        nonce: [9; 16],
    }
}

#[test]
fn a_session_runs_user_orders_but_not_root() {
    let chip = Chip::new();
    let (store, _, nas) = mesh_with_passkey(&chip, Caps::parse("view,user,root").unwrap(), true);
    let r = store.roster();
    assert_eq!(r.passkey_caps(ID), Caps::parse("view,user,root").unwrap());
    let (key, grant) = session(&chip, r.mesh, Caps::ALL, ORIGIN);
    let op = [1; 32];
    let o = order(r.mesh, nas, op);
    let signed = SignedOrder {
        proof: Proof::Session {
            grant: grant.clone(),
            signature: key.sign(&o.bytes()).to_vec(),
        },
        order: o.clone(),
    };
    let (_, caps) = signed.check(r, &nas, &op, NOW).unwrap();
    assert!(caps.has(Caps::USER) && caps.has(Caps::VIEW));
    assert!(!caps.has(Caps::ROOT), "a session key never has root");

    // A different operation, machine or time.
    assert_eq!(signed.check(r, &nas, &[2; 32], NOW), Err(Refusal::Target));
    assert_eq!(
        signed.check(r, &Secret::generate().public(), &op, NOW),
        Err(Refusal::Target)
    );
    assert_eq!(
        signed.check(r, &nas, &op, NOW + ORDER_WINDOW_MS + 1),
        Err(Refusal::Time)
    );
    // A changed order.
    let mut changed = signed.clone();
    changed.order.nonce = [8; 16];
    assert_eq!(changed.check(r, &nas, &op, NOW), Err(Refusal::Signature));
    // The end of the session: a new order after the end of the grant.
    let late = Order {
        at: NOW + 3_600_001,
        ..o.clone()
    };
    let after = SignedOrder {
        proof: Proof::Session {
            grant: grant.clone(),
            signature: key.sign(&late.bytes()).to_vec(),
        },
        order: late,
    };
    assert_eq!(
        after.check(r, &nas, &op, NOW + 3_600_001),
        Err(Refusal::Expired)
    );

    // Root: the passkey signs the order, with user verification.
    let root_order = SignedOrder {
        proof: Proof::Passkey {
            passkey: ID.to_vec(),
            assertion: chip.sign(&o.challenge(), ORIGIN, 0x05),
        },
        order: o.clone(),
    };
    assert!(
        root_order
            .check(r, &nas, &op, NOW)
            .unwrap()
            .1
            .has(Caps::ROOT)
    );
    let touch_only = SignedOrder {
        proof: Proof::Passkey {
            passkey: ID.to_vec(),
            assertion: chip.sign(&o.challenge(), ORIGIN, 0x01),
        },
        order: o,
    };
    assert_eq!(touch_only.check(r, &nas, &op, NOW), Err(Refusal::Signature));
}

#[test]
fn a_wrong_page_a_long_session_and_a_removed_passkey_fail() {
    let chip = Chip::new();
    let (mut store, root, nas) = mesh_with_passkey(&chip, Caps::parse("view,user").unwrap(), true);
    let mesh = store.mesh();
    let op = [1; 32];
    let o = order(mesh, nas, op);

    let (key, grant) = session(&chip, mesh, Caps::ALL, "https://evil.example.net");
    let s = SignedOrder {
        proof: Proof::Session {
            grant,
            signature: key.sign(&o.bytes()).to_vec(),
        },
        order: o.clone(),
    };
    assert_eq!(
        s.check(store.roster(), &nas, &op, NOW),
        Err(Refusal::Origin)
    );

    let (key, mut grant) = session(&chip, mesh, Caps::ALL, ORIGIN);
    grant.grant.not_after = grant.grant.made + MAX_SESSION_MS + 1;
    grant.assertion = chip.sign(&grant.grant.challenge(), ORIGIN, 0x01);
    let s = SignedOrder {
        proof: Proof::Session {
            grant,
            signature: key.sign(&o.bytes()).to_vec(),
        },
        order: o.clone(),
    };
    assert_eq!(
        s.check(store.roster(), &nas, &op, NOW),
        Err(Refusal::Expired)
    );

    let (key, grant) = session(&chip, mesh, Caps::ALL, ORIGIN);
    let s = SignedOrder {
        proof: Proof::Session {
            grant,
            signature: key.sign(&o.bytes()).to_vec(),
        },
        order: o,
    };
    assert!(s.check(store.roster(), &nas, &op, NOW).is_ok());
    store
        .sign(&root, Kind::PasskeyRemove { id: ID.to_vec() })
        .unwrap();
    assert_eq!(
        s.check(store.roster(), &nas, &op, NOW),
        Err(Refusal::Unknown)
    );
}

#[test]
fn a_controller_gives_only_rights_that_it_has() {
    let chip = Chip::new();
    // `small` has view and manage, not user.
    let (store, _, _) = mesh_with_passkey(&chip, Caps::parse("view,user").unwrap(), false);
    assert_eq!(store.roster().passkey_caps(ID), Caps::NONE);
    let (store, _, _) = mesh_with_passkey(&chip, Caps::VIEW, false);
    assert_eq!(store.roster().passkey_caps(ID), Caps::VIEW);
}
