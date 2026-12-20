//! The meeting record: a small encrypted list of members that are online, in public services.
//!
//! The record gives no trust. It only tells a device which IDs it can dial.
use anyhow::{Context, Result, anyhow, bail};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use chacha20poly1305::{KeyInit, XChaCha20Poly1305, aead::Aead};
use mush_core::{Key, MeetingKey, keys::random};
use pkarr::{
    Client, Keypair, ResolvePolicy, SignedPacket, Timestamp,
    dns::rdata::{RData, TXT},
};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};

const N0: &str = "https://dns.iroh.link/pkarr";
/// The name in the public record. It does not say which mesh or which person this is.
const NAME: &str = "_m";
/// More IDs do not go into one record of 1,000 bytes.
pub const MAX_IDS: usize = 20;

/// Where the records are.
#[derive(Clone)]
pub enum Meeting {
    /// The DNS service of n0, and the BitTorrent DHT.
    Public,
    /// Records in memory, for tests.
    Memory(Arc<Mutex<HashMap<[u8; 32], SignedPacket>>>),
    Off,
}

#[derive(Debug)]
pub struct Found {
    pub ids: Vec<Key>,
    pub age: Duration,
}

impl Meeting {
    pub fn memory() -> Meeting {
        Meeting::Memory(Arc::default())
    }

    /// Writes the record, and reads it again: a service can answer "OK" and ignore the record.
    /// It is good if one service has it.
    pub async fn write(&self, key: &MeetingKey, ids: &[Key]) -> Result<()> {
        let packet = seal(key, ids, Timestamp::now())?;
        match self {
            Meeting::Off => return Ok(()),
            Meeting::Memory(m) => {
                let mut m = m.lock().unwrap();
                let old = m
                    .get(&key.sign)
                    .is_some_and(|p| p.timestamp() > packet.timestamp());
                if !old {
                    m.insert(key.sign, packet.clone());
                }
            }
            Meeting::Public => {
                let (a, b) = tokio::join!(publish(false, &packet), publish(true, &packet));
                if let (Err(a), Err(b)) = (a, b) {
                    bail!("no service accepts the meeting record: {a:#}; {b:#}");
                }
            }
        }
        match self.read(key).await? {
            Some(f) if f.ids == ids => Ok(()),
            _ => bail!("the meeting record is not the one that this device wrote"),
        }
    }

    /// The newest record that the key can open.
    pub async fn read(&self, key: &MeetingKey) -> Result<Option<Found>> {
        let packets = match self {
            Meeting::Off => vec![],
            Meeting::Memory(m) => m
                .lock()
                .unwrap()
                .get(&key.sign)
                .cloned()
                .into_iter()
                .collect(),
            Meeting::Public => {
                let (a, b) = tokio::join!(resolve(false, key), resolve(true, key));
                if let (Err(a), Err(b)) = (&a, &b) {
                    bail!("cannot read the meeting record: {a:#}; {b:#}");
                }
                [a, b].into_iter().flatten().flatten().collect()
            }
        };
        let newest = packets
            .iter()
            .filter_map(|p| Some((p.timestamp(), open(key, p).ok()?)))
            .max_by_key(|(t, _)| *t);
        Ok(newest.map(|(at, ids)| {
            let age = Timestamp::now().as_u64().saturating_sub(at.as_u64());
            Found {
                ids,
                age: Duration::from_micros(age),
            }
        }))
    }
}

fn client(dht: bool) -> Result<Client> {
    let mut b = Client::builder();
    if dht {
        b.no_relays();
    } else {
        b.no_dht().relays(&[N0])?;
        b.relay_request_timeout(Duration::from_secs(10));
    }
    // No cache: this code always wants the newest record.
    Ok(b.cache_size(0).build()?)
}

async fn publish(dht: bool, packet: &SignedPacket) -> Result<()> {
    tokio::time::timeout(Duration::from_secs(30), client(dht)?.publish(packet))
        .await
        .context("no answer")??;
    Ok(())
}

async fn resolve(dht: bool, key: &MeetingKey) -> Result<Option<SignedPacket>> {
    let id = Keypair::from_secret_key(&key.sign).public_key();
    let c = client(dht)?;
    let r = tokio::time::timeout(
        Duration::from_secs(30),
        c.resolve(&id, ResolvePolicy::NetworkOnly),
    )
    .await;
    match r.context("no answer")? {
        Ok(p) => Ok(Some(p)),
        Err(pkarr::errors::ResolveError::NotFound) => Ok(None),
        Err(e) => Err(e.into()),
    }
}

fn cipher(key: &MeetingKey) -> XChaCha20Poly1305 {
    XChaCha20Poly1305::new(&key.encrypt.into())
}

fn seal(key: &MeetingKey, ids: &[Key], at: Timestamp) -> Result<SignedPacket> {
    if ids.len() > MAX_IDS {
        bail!("the meeting record has a limit of {MAX_IDS} members");
    }
    let nonce: [u8; 24] = random();
    let plain: Vec<u8> = ids.iter().flat_map(|k| k.0).collect();
    let body = cipher(key)
        .encrypt(&nonce.into(), plain.as_slice())
        .map_err(|_| anyhow!("cannot encrypt"))?;
    let text = B64.encode([nonce.as_slice(), &body].concat());
    let mut txt = TXT::new();
    for part in text.as_bytes().chunks(255) {
        txt.add_string(std::str::from_utf8(part)?)?;
    }
    let keys = Keypair::from_secret_key(&key.sign);
    Ok(SignedPacket::builder()
        .txt(NAME.try_into()?, txt, 300)
        .timestamp(at)
        .sign(&keys)?)
}

fn open(key: &MeetingKey, p: &SignedPacket) -> Result<Vec<Key>> {
    let text = p
        .all_resource_records()
        .find_map(|r| match &r.rdata {
            RData::TXT(t) => String::try_from(t.clone()).ok(),
            _ => None,
        })
        .context("no TXT record")?;
    let raw = B64.decode(text)?;
    let (nonce, body) = raw
        .split_first_chunk::<24>()
        .context("the record is too short")?;
    let plain = cipher(key)
        .decrypt(&(*nonce).into(), body)
        .map_err(|_| anyhow!("cannot decrypt"))?;
    Ok(plain
        .as_chunks::<32>()
        .0
        .iter()
        .take(MAX_IDS)
        .map(|k| Key(*k))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use mush_core::Root;

    #[tokio::test]
    async fn only_the_correct_key_opens_the_record() {
        let root = Root::generate();
        let (a, b) = (root.meeting_key(0), root.meeting_key(1));
        let ids: Vec<Key> = (0..MAX_IDS).map(|_| Key(random())).collect();
        let m = Meeting::memory();
        m.write(&a, &ids).await.unwrap();
        assert_eq!(m.read(&a).await.unwrap().unwrap().ids, ids);
        assert!(m.read(&b).await.unwrap().is_none());
        let p = seal(&a, &ids, Timestamp::now()).unwrap();
        assert!(open(&b, &p).is_err());
        assert!(seal(&a, &[ids, vec![Key([0; 32])]].concat(), Timestamp::now()).is_err());
    }
}
