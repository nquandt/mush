//! Signed statements. The roster is the result of a set of them.
use crate::keys::{Key, Secret};
use serde::{Deserialize, Serialize};
use std::fmt;

/// The largest statement that a machine accepts. One place sets this limit.
pub const MAX_STATEMENT: usize = 8 * 1024;

const SIGN: &[u8] = b"mush statement v1\0";
const JOIN: &[u8] = b"mush invite use v1\0";

/// The hash of a statement.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Id(pub [u8; 32]);

impl Id {
    pub const ZERO: Id = Id([0; 32]);
}

impl fmt::Display for Id {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.iter().try_for_each(|b| write!(f, "{b:02x}"))
    }
}

impl fmt::Debug for Id {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_string()[..8])
    }
}

/// The rights of a control device.
#[derive(Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Caps(u8);

impl Caps {
    pub const NONE: Caps = Caps(0);
    pub const VIEW: Caps = Caps(1);
    pub const USER: Caps = Caps(2);
    pub const ROOT: Caps = Caps(4);
    pub const MANAGE: Caps = Caps(8);
    pub const ALL: Caps = Caps(15);
    const NAMES: [(Caps, &str); 4] = [
        (Self::VIEW, "view"),
        (Self::USER, "user"),
        (Self::ROOT, "root"),
        (Self::MANAGE, "manage"),
    ];

    pub const fn has(self, other: Caps) -> bool {
        self.0 & other.0 == other.0
    }

    pub const fn with(self, other: Caps) -> Caps {
        Caps(self.0 | other.0)
    }

    /// Only the rights in both.
    pub const fn and(self, other: Caps) -> Caps {
        Caps(self.0 & other.0)
    }

    pub const fn without(self, other: Caps) -> Caps {
        Caps(self.0 & !other.0)
    }

    /// Reads a list such as `view,user`.
    pub fn parse(list: &str) -> Option<Caps> {
        list.split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .try_fold(Caps::NONE, |caps, name| {
                Self::NAMES
                    .iter()
                    .find(|(_, n)| *n == name)
                    .map(|(c, _)| caps.with(*c))
            })
    }
}

impl fmt::Display for Caps {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let names: Vec<_> = Self::NAMES
            .iter()
            .filter(|(c, _)| self.has(*c))
            .map(|(_, n)| *n)
            .collect();
        f.write_str(&if names.is_empty() {
            "none".to_owned()
        } else {
            names.join(", ")
        })
    }
}

impl fmt::Debug for Caps {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

/// What a statement says. A new variant always gets a new number in `encode`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    Genesis {
        name: String,
        nonce: [u8; 16],
    },
    ControllerAdd {
        key: Key,
        name: String,
        caps: Caps,
    },
    /// All statements of `key` after `last_good` have no effect.
    ControllerRemove {
        key: Key,
        last_good: Option<Id>,
    },
    InviteOpen {
        key: Key,
        uses: u32,
        not_after: u64,
        tags: Vec<String>,
    },
    /// Only the machines in `joined` stay members through this invite.
    InviteClose {
        key: Key,
        joined: Vec<Key>,
    },
    /// The machine signs this statement. `proof` is the signature of the invite key.
    MachineJoin {
        invite: Key,
        proof: Vec<u8>,
        name: String,
    },
    MachineConfirm {
        keys: Vec<Key>,
    },
    MachineRemove {
        key: Key,
    },
    MachineLabel {
        key: Key,
        name: Option<String>,
        tags: Option<Vec<String>>,
    },
    Setting {
        name: String,
        value: String,
    },
    ReleaseApprove {
        version: String,
        hash: [u8; 32],
    },
    /// `check` comes from `MeetingKey::check`, so a member knows if it got the correct key.
    MeetingNext {
        number: u32,
        check: [u8; 32],
    },
    /// A passkey of a browser becomes a controller. `public` is the SEC1 point of the P-256 key.
    /// `rp` is the domain of the passkey, and `origins` are the pages that may use it.
    PasskeyAdd {
        id: Vec<u8>,
        public: Vec<u8>,
        rp: String,
        origins: Vec<String>,
        name: String,
        caps: Caps,
    },
    PasskeyRemove {
        id: Vec<u8>,
    },
    /// A statement of a newer mush version.
    Unknown {
        code: u16,
        data: Vec<u8>,
    },
}

impl Kind {
    fn encode(&self) -> (u16, Vec<u8>) {
        fn p<T: Serialize>(code: u16, v: &T) -> (u16, Vec<u8>) {
            (
                code,
                postcard::to_stdvec(v).expect("plain data always encodes"),
            )
        }
        match self {
            Kind::Genesis { name, nonce } => p(1, &(name, nonce)),
            Kind::ControllerAdd { key, name, caps } => p(2, &(key, name, caps)),
            Kind::ControllerRemove { key, last_good } => p(3, &(key, last_good)),
            Kind::InviteOpen {
                key,
                uses,
                not_after,
                tags,
            } => p(4, &(key, uses, not_after, tags)),
            Kind::InviteClose { key, joined } => p(5, &(key, joined)),
            Kind::MachineJoin {
                invite,
                proof,
                name,
            } => p(6, &(invite, proof, name)),
            Kind::MachineConfirm { keys } => p(7, &keys),
            Kind::MachineRemove { key } => p(8, &key),
            Kind::MachineLabel { key, name, tags } => p(9, &(key, name, tags)),
            Kind::Setting { name, value } => p(10, &(name, value)),
            Kind::ReleaseApprove { version, hash } => p(11, &(version, hash)),
            Kind::MeetingNext { number, check } => p(12, &(number, check)),
            Kind::PasskeyAdd {
                id,
                public,
                rp,
                origins,
                name,
                caps,
            } => p(13, &(id, public, rp, origins, name, caps)),
            Kind::PasskeyRemove { id } => p(14, id),
            Kind::Unknown { code, data } => (*code, data.clone()),
        }
    }

    fn decode(code: u16, data: &[u8]) -> Result<Kind, Invalid> {
        fn p<'a, T: Deserialize<'a>>(data: &'a [u8]) -> Result<T, Invalid> {
            match postcard::take_from_bytes(data) {
                Ok((v, [])) => Ok(v),
                _ => Err(Invalid::Format),
            }
        }
        Ok(match code {
            1 => p(data).map(|(name, nonce)| Kind::Genesis { name, nonce })?,
            2 => p(data).map(|(key, name, caps)| Kind::ControllerAdd { key, name, caps })?,
            3 => p(data).map(|(key, last_good)| Kind::ControllerRemove { key, last_good })?,
            4 => p(data).map(|(key, uses, not_after, tags)| Kind::InviteOpen {
                key,
                uses,
                not_after,
                tags,
            })?,
            5 => p(data).map(|(key, joined)| Kind::InviteClose { key, joined })?,
            6 => p(data).map(|(invite, proof, name)| Kind::MachineJoin {
                invite,
                proof,
                name,
            })?,
            7 => p(data).map(|keys| Kind::MachineConfirm { keys })?,
            8 => p(data).map(|key| Kind::MachineRemove { key })?,
            9 => p(data).map(|(key, name, tags)| Kind::MachineLabel { key, name, tags })?,
            10 => p(data).map(|(name, value)| Kind::Setting { name, value })?,
            11 => p(data).map(|(version, hash)| Kind::ReleaseApprove { version, hash })?,
            12 => p(data).map(|(number, check)| Kind::MeetingNext { number, check })?,
            13 => p(data).map(|(id, public, rp, origins, name, caps)| Kind::PasskeyAdd {
                id,
                public,
                rp,
                origins,
                name,
                caps,
            })?,
            14 => p(data).map(|id| Kind::PasskeyRemove { id })?,
            _ => Kind::Unknown {
                code,
                data: data.to_vec(),
            },
        })
    }

    fn names_ok(&self) -> bool {
        match self {
            Kind::Genesis { name, .. }
            | Kind::ControllerAdd { name, .. }
            | Kind::PasskeyAdd { name, .. }
            | Kind::MachineJoin { name, .. } => good_name(name),
            Kind::InviteOpen { tags, .. } => tags.iter().all(|t| good_name(t)),
            Kind::MachineLabel { name, tags, .. } => {
                name.iter().all(|n| good_name(n)) && tags.iter().flatten().all(|t| good_name(t))
            }
            _ => true,
        }
    }
}

/// A name becomes a part of a DNS name, so it obeys the DNS rules.
pub fn good_name(name: &str) -> bool {
    (1..=63).contains(&name.len())
        && !name.starts_with('-')
        && !name.ends_with('-')
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum Invalid {
    #[error("the statement is too large")]
    Size,
    #[error("the statement has a wrong format")]
    Format,
    #[error("the signature is not correct")]
    Signature,
    #[error("a name can contain only a-z, 0-9 and -, and 63 characters")]
    Name,
}

#[derive(Serialize, Deserialize)]
struct Body {
    mesh: Id,
    signer: Key,
    seq: u64,
    prev: Id,
    clock: u64,
    critical: bool,
    code: u16,
    data: Vec<u8>,
}

/// A statement with a correct signature and format. Its effect depends on the roster.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Statement {
    pub id: Id,
    /// The mesh ID. It is `Id::ZERO` in the genesis, because the mesh ID is the genesis hash.
    pub mesh: Id,
    pub signer: Key,
    /// The number of the statement in the chain of its signer, from 0.
    pub seq: u64,
    pub prev: Id,
    pub clock: u64,
    /// A machine that does not know this kind must get an update before it opens sessions.
    pub critical: bool,
    pub kind: Kind,
    bytes: Vec<u8>,
}

/// The position of a new statement: the chain of its signer, and the logical clock.
#[derive(Clone, Copy, Debug)]
pub struct Place {
    pub mesh: Id,
    pub seq: u64,
    pub prev: Id,
    pub clock: u64,
}

impl Statement {
    pub fn sign(secret: &Secret, at: Place, kind: Kind) -> Result<Statement, Invalid> {
        Self::sign_with(secret, at, kind, false)
    }

    pub fn sign_with(
        secret: &Secret,
        at: Place,
        kind: Kind,
        critical: bool,
    ) -> Result<Statement, Invalid> {
        let (code, data) = kind.encode();
        let Place {
            mesh,
            seq,
            prev,
            clock,
        } = at;
        let body = Body {
            mesh,
            signer: secret.public(),
            seq,
            prev,
            clock,
            critical,
            code,
            data,
        };
        let mut bytes = postcard::to_stdvec(&body).map_err(|_| Invalid::Format)?;
        let signature = secret.sign(&[SIGN, &bytes].concat());
        bytes.extend_from_slice(&signature);
        Self::parse(&bytes)
    }

    /// The first statement of a mesh. Its hash is the mesh ID.
    pub fn genesis(root: &Secret, name: &str) -> Result<Statement, Invalid> {
        let kind = Kind::Genesis {
            name: name.to_owned(),
            nonce: crate::keys::random(),
        };
        Self::sign(
            root,
            Place {
                mesh: Id::ZERO,
                seq: 0,
                prev: Id::ZERO,
                clock: 0,
            },
            kind,
        )
    }

    /// Reads a statement and checks its size, format, names and signature.
    pub fn parse(bytes: &[u8]) -> Result<Statement, Invalid> {
        if bytes.len() > MAX_STATEMENT {
            return Err(Invalid::Size);
        }
        let (signed, signature) = bytes.split_last_chunk::<64>().ok_or(Invalid::Format)?;
        let (body, rest) =
            postcard::take_from_bytes::<Body>(signed).map_err(|_| Invalid::Format)?;
        // One statement has only one form. If not, two machines could store two hashes for it.
        if !rest.is_empty() || postcard::to_stdvec(&body).ok().as_deref() != Some(signed) {
            return Err(Invalid::Format);
        }
        let kind = Kind::decode(body.code, &body.data)?;
        if kind.encode().1 != body.data {
            return Err(Invalid::Format);
        }
        if !kind.names_ok() {
            return Err(Invalid::Name);
        }
        if !body.signer.verify(&[SIGN, signed].concat(), signature) {
            return Err(Invalid::Signature);
        }
        let Body {
            mesh,
            signer,
            seq,
            prev,
            clock,
            critical,
            ..
        } = body;
        if let Kind::MachineJoin { invite, proof, .. } = &kind {
            let proof = proof.as_slice().try_into().map_err(|_| Invalid::Format)?;
            if !invite.verify(&join_message(mesh, signer), proof) {
                return Err(Invalid::Signature);
            }
        }
        // The hash does not cover the signature: the same body is the same statement.
        let id = Id(*blake3::hash(signed).as_bytes());
        Ok(Statement {
            id,
            mesh,
            signer,
            seq,
            prev,
            clock,
            critical,
            kind,
            bytes: bytes.to_vec(),
        })
    }

    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
}

fn join_message(mesh: Id, machine: Key) -> Vec<u8> {
    [JOIN, &mesh.0, &machine.0].concat()
}

/// The machine makes this statement with the invite key and its own key.
pub fn join(invite: &Secret, machine: &Secret, mesh: Id, name: &str) -> Result<Statement, Invalid> {
    let proof = invite.sign(&join_message(mesh, machine.public())).to_vec();
    let kind = Kind::MachineJoin {
        invite: invite.public(),
        proof,
        name: name.to_owned(),
    };
    Statement::sign(
        machine,
        Place {
            mesh,
            seq: 0,
            prev: Id::ZERO,
            clock: 0,
        },
        kind,
    )
}
