//! The messages between two devices, the presence record and the invite text.
use anyhow::{Context, Result, bail};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use iroh::{
    EndpointAddr, TransportAddr,
    endpoint::{RecvStream, SendStream},
};
use mush_core::{Id, Key, MeetingKey, Secret, sync};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::time::Duration;
use tokio::time::timeout;

/// A frame can contain a full sync message.
const MAX_FRAME: usize = sync::MAX_MESSAGE + 64;
/// A stranger can send only small frames.
pub const SMALL_FRAME: usize = 8 * 1024 + 64;
pub const MAX_PRESENCE: usize = 1024;
/// A peer that sends nothing for this time has a fault.
pub const PATIENCE: Duration = Duration::from_secs(30);

#[derive(Debug, Serialize, Deserialize)]
pub enum Msg {
    Sync(sync::Message),
    /// New statements, and the hash of the full set of the sender.
    Push {
        top: [u8; 32],
        list: Vec<Vec<u8>>,
    },
    /// Presence records, with the seconds since the sender heard each one.
    Presence(Vec<(Vec<u8>, u64)>),
    AskPresence,
    AskMeeting,
    Meeting(Option<MeetingKey>),
    AskGenesis,
    Genesis(Vec<u8>),
    /// A `machine.join` statement.
    Join(Vec<u8>),
    /// The machine is in the mesh. This is the genesis.
    Joined(Vec<u8>),
    /// A different machine has this name. Use the new one.
    NameTaken(String),
    Refused(String),
    /// The statements show that the sender is a member. It can sync now.
    Again,
    /// Facts records, with the seconds since the sender heard each one. From version 0.1.3.
    /// A list has at most [`crate::facts::PER_MESSAGE`] records.
    Facts(Vec<(Vec<u8>, u64)>),
    /// The answer is one or more `Facts` messages.
    AskFacts,
}

pub async fn send(to: &mut SendStream, m: &impl Serialize) -> Result<()> {
    let bytes = postcard::to_stdvec(m)?;
    if bytes.len() > MAX_FRAME {
        bail!("a message of {} bytes is too large", bytes.len());
    }
    timeout(PATIENCE, async {
        to.write_all(&(bytes.len() as u32).to_be_bytes()).await?;
        to.write_all(&bytes).await
    })
    .await
    .context("the other device does not read")??;
    Ok(())
}

pub async fn receive<T: DeserializeOwned>(from: &mut RecvStream) -> Result<T> {
    receive_within(from, MAX_FRAME, PATIENCE).await
}

pub async fn receive_within<T: DeserializeOwned>(
    from: &mut RecvStream,
    max: usize,
    wait: Duration,
) -> Result<T> {
    let read = async {
        let mut size = [0; 4];
        from.read_exact(&mut size).await?;
        let size = u32::from_be_bytes(size) as usize;
        if size > max {
            bail!("a message of {size} bytes is too large");
        }
        let mut bytes = vec![0; size];
        from.read_exact(&mut bytes).await?;
        Ok(bytes)
    };
    let bytes = timeout(wait, read)
        .await
        .context("the other device does not answer")??;
    match postcard::take_from_bytes(&bytes) {
        Ok((m, [])) => Ok(m),
        _ => bail!("the other device sent a wrong message"),
    }
}

/// A short report that each member sends about itself.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Presence {
    pub mesh: Id,
    pub key: Key,
    /// The highest number wins. It is the time in milliseconds, but always more than the last one.
    pub number: u64,
    pub version: String,
    pub os: String,
    pub addrs: Vec<TransportAddr>,
    /// The public TLS key of the machine (SPKI, DER), or empty. It comes after the other fields,
    /// so a machine of version 0.1.0 reads the record and does not see it.
    #[serde(skip)]
    pub tls: Vec<u8>,
    /// The networks of the machine, for Wake-on-LAN. It comes after `tls`.
    #[serde(skip)]
    pub lan: Vec<Lan>,
    /// True when this mushd does not update itself (no helper, for example a test daemon).
    /// The rollout of a release does not wait for it. It comes after `lan`.
    #[serde(skip)]
    pub manual: bool,
    /// What this mushd can do, for example `facts` or `portal` (see [`caps`]). From 0.1.3.
    /// It comes after `manual`.
    #[serde(skip)]
    pub caps: Vec<String>,
}

/// The names of the capabilities in a presence record. A program that does not know a name
/// ignores it.
pub mod caps {
    /// It sends and reads facts records (`Msg::Facts`).
    pub const FACTS: &str = "facts";
    /// It runs shells, commands and file operations (`mush/op/1`).
    pub const WORKER: &str = "worker";
    /// It has a helper with admin rights: root sessions, power, wake and updates.
    pub const HELPER: &str = "helper";
    /// It serves the portal.
    pub const PORTAL: &str = "portal";
    /// Private names, the mesh CA and port forward (`mush/fwd/1`).
    pub const NAMES: &str = "names";
}

/// A network card of a machine with an IPv4 network.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lan {
    pub mac: [u8; 6],
    pub ip: [u8; 4],
    pub prefix: u8,
}

impl Lan {
    fn mask(&self) -> u32 {
        u32::MAX
            .checked_shl(32 - u32::from(self.prefix.min(32)))
            .unwrap_or(0)
    }

    /// The two cards are on the same network.
    pub fn same_net(&self, other: &Lan) -> bool {
        let m = self.mask();
        self.prefix == other.prefix
            && u32::from_be_bytes(self.ip) & m == u32::from_be_bytes(other.ip) & m
    }

    pub fn broadcast(&self) -> [u8; 4] {
        (u32::from_be_bytes(self.ip) | !self.mask()).to_be_bytes()
    }
}

const SIGN: &[u8] = b"mush presence v1\0";

impl Presence {
    pub fn sign(&self, secret: &Secret) -> Result<Vec<u8>> {
        let mut bytes = postcard::to_stdvec(self)?;
        // The fields after the first part, in order. A field is written if it or a later one
        // has a value, so an old reader stops where its fields end.
        let more = [
            (!self.tls.is_empty(), postcard::to_stdvec(&self.tls)?),
            (!self.lan.is_empty(), postcard::to_stdvec(&self.lan)?),
            (self.manual, postcard::to_stdvec(&self.manual)?),
            (!self.caps.is_empty(), postcard::to_stdvec(&self.caps)?),
        ];
        let used = more.iter().rposition(|(set, _)| *set).map_or(0, |i| i + 1);
        for (_, field) in &more[..used] {
            bytes.extend(field);
        }
        let signature = secret.sign(&[SIGN, &bytes].concat());
        bytes.extend_from_slice(&signature);
        Ok(bytes)
    }

    pub fn parse(bytes: &[u8], mesh: Id) -> Option<Presence> {
        let (body, signature) = bytes
            .split_last_chunk::<64>()
            .filter(|_| bytes.len() <= MAX_PRESENCE)?;
        let (mut p, rest): (Presence, _) = postcard::take_from_bytes(body).ok()?;
        // A newer version can add more fields after these.
        if let Ok((tls, rest)) = postcard::take_from_bytes::<Vec<u8>>(rest) {
            p.tls = tls;
            if let Ok((lan, rest)) = postcard::take_from_bytes::<Vec<Lan>>(rest) {
                p.lan = lan;
                if let Ok((manual, rest)) = postcard::take_from_bytes::<bool>(rest) {
                    p.manual = manual;
                    if let Ok((caps, _)) = postcard::take_from_bytes::<Vec<String>>(rest) {
                        p.caps = caps;
                    }
                }
            }
        }
        (p.mesh == mesh && p.key.verify(&[SIGN, body].concat(), signature)).then_some(p)
    }

    pub fn addr(&self) -> Option<EndpointAddr> {
        Some(EndpointAddr::from_parts(
            endpoint_id(&self.key)?,
            self.addrs.iter().cloned(),
        ))
    }
}

pub fn endpoint_id(key: &Key) -> Option<iroh::EndpointId> {
    iroh::EndpointId::from_bytes(&key.0).ok()
}

/// The text that a person gives to a new machine.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InviteToken {
    pub mesh: Id,
    pub seed: [u8; 32],
    /// Members that the new machine can dial.
    pub members: Vec<Key>,
}

const INVITE: &str = "mush1_";

impl InviteToken {
    pub fn text(&self) -> String {
        format!(
            "{INVITE}{}",
            B64.encode(postcard::to_stdvec(self).expect("plain data always encodes"))
        )
    }

    pub fn parse(text: &str) -> Result<InviteToken> {
        let wrong = "this is not a mush invite. An invite starts with `mush1_`";
        let body = text.trim().strip_prefix(INVITE).context(wrong)?;
        postcard::from_bytes(&B64.decode(body).context(wrong)?).context(wrong)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The record of version 0.1.0, with no TLS key.
    #[derive(Serialize, Deserialize)]
    struct Old {
        mesh: Id,
        key: Key,
        number: u64,
        version: String,
        os: String,
        addrs: Vec<TransportAddr>,
    }

    #[test]
    fn presence_with_and_without_tls() {
        let secret = Secret::from_seed(&[7; 32]);
        let mesh = Id([3; 32]);
        let mut p = Presence {
            mesh,
            key: secret.public(),
            number: 5,
            version: "0.2.0".into(),
            os: "linux x86_64".into(),
            addrs: vec![],
            tls: vec![],
            lan: vec![],
            manual: false,
            caps: vec![],
        };
        let plain = p.sign(&secret).unwrap();
        assert_eq!(Presence::parse(&plain, mesh), Some(p.clone()));

        p.tls = vec![1; 91];
        let bytes = p.sign(&secret).unwrap();
        assert_eq!(Presence::parse(&bytes, mesh), Some(p.clone()));
        // A machine of version 0.1.0 reads the same record.
        let body = &bytes[..bytes.len() - 64];
        let old: Old = postcard::from_bytes(body).unwrap();
        assert_eq!((old.number, old.version.as_str()), (5, "0.2.0"));
        assert!(secret.public().verify(
            &[SIGN, body].concat(),
            bytes[bytes.len() - 64..].try_into().unwrap()
        ));
        // Networks with no TLS key.
        p.tls = vec![];
        p.lan = vec![Lan {
            mac: [1, 2, 3, 4, 5, 6],
            ip: [192, 168, 1, 20],
            prefix: 24,
        }];
        assert_eq!(
            Presence::parse(&p.sign(&secret).unwrap(), mesh),
            Some(p.clone())
        );
        // A daemon that does not update itself, with no networks and no TLS key.
        p.lan = vec![];
        p.manual = true;
        assert_eq!(
            Presence::parse(&p.sign(&secret).unwrap(), mesh),
            Some(p.clone())
        );
        // The capabilities, also without the fields before them.
        p.caps = vec![caps::FACTS.into(), "later".into()];
        assert_eq!(
            Presence::parse(&p.sign(&secret).unwrap(), mesh),
            Some(p.clone())
        );
        p.manual = false;
        let with_caps = p.sign(&secret).unwrap();
        assert_eq!(Presence::parse(&with_caps, mesh), Some(p.clone()));
        // A machine of version 0.1.0 reads the record with all new fields.
        let body = &with_caps[..with_caps.len() - 64];
        let old: Old = postcard::from_bytes(body).unwrap();
        assert_eq!(old.version, "0.2.0");
        p.caps = vec![];
        // A changed key makes the signature wrong.
        let mut bad = bytes.clone();
        bad[body.len() - 1] ^= 1;
        assert_eq!(Presence::parse(&bad, mesh), None);
    }
}
