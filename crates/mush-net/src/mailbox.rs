//! The optional mailbox (section 5.4 of the architecture): a bucket with an S3 API, for two
//! machines that are never online at the same time.
//!
//! - Each statement is one object. The provider sees only random names, sizes and times.
//! - The name is `<mesh part>/<meeting key number>-<keyed hash of the statement id>`. The mesh
//!   part does not change, so one list finds all objects of the mesh.
//! - The content is XChaCha20-Poly1305 with a key from the meeting key: a nonce of 24 bytes, then
//!   the encrypted statement. A removed device does not get the next meeting key, so it cannot
//!   read the objects that come after its removal.
//! - Each round, a machine lists the objects and writes the statements that the bucket does not
//!   have. Only a machine with no neighbor reads objects: the others get the same statements
//!   with sync.
use crate::Node;
use anyhow::{Context, Result, anyhow};
use chacha20poly1305::{KeyInit, XChaCha20Poly1305, aead::Aead};
use mush_core::{Id, MeetingKey, Statement, keys::random};
use std::{collections::HashSet, future::Future};
use tracing::{debug, info};

/// The operations of a bucket. Names have only a-z, 0-9, `/` and `-`.
pub trait Bucket: Send + Sync {
    fn list(&self, prefix: &str) -> impl Future<Output = Result<Vec<String>>> + Send;
    fn get(&self, name: &str) -> impl Future<Output = Result<Vec<u8>>> + Send;
    fn put(&self, name: &str, body: Vec<u8>) -> impl Future<Output = Result<()>> + Send;
}

/// The part of each name that the whole mesh shares.
pub fn prefix(mesh: &Id) -> String {
    let h = blake3::keyed_hash(
        &blake3::derive_key("mush mailbox prefix v1", &mesh.0),
        b"mesh",
    );
    format!("mush/{}", &h.to_hex()[..32])
}

struct BoxKey {
    number: u32,
    names: [u8; 32],
    cipher: XChaCha20Poly1305,
}

impl BoxKey {
    fn new(k: &MeetingKey) -> BoxKey {
        BoxKey {
            number: k.number,
            names: blake3::derive_key("mush mailbox names v1", &k.encrypt),
            cipher: XChaCha20Poly1305::new(
                &blake3::derive_key("mush mailbox content v1", &k.encrypt).into(),
            ),
        }
    }

    fn name(&self, prefix: &str, id: &Id) -> String {
        let h = blake3::keyed_hash(&self.names, &id.0);
        format!("{prefix}/{}-{}", self.number, &h.to_hex()[..40])
    }

    fn seal(&self, s: &Statement) -> Result<Vec<u8>> {
        let nonce: [u8; 24] = random();
        let body = self
            .cipher
            .encrypt(&nonce.into(), s.bytes())
            .map_err(|_| anyhow!("cannot encrypt"))?;
        Ok([nonce.as_slice(), &body].concat())
    }

    fn open(&self, raw: &[u8]) -> Result<Statement> {
        let (nonce, body) = raw
            .split_first_chunk::<24>()
            .context("the object is too short")?;
        let plain = self
            .cipher
            .decrypt(&(*nonce).into(), body)
            .map_err(|_| anyhow!("cannot decrypt"))?;
        Statement::parse(&plain).map_err(|e| anyhow!("not a statement: {e:?}"))
    }
}

/// The result of one round.
#[derive(Debug, Default, PartialEq)]
pub struct Round {
    pub listed: usize,
    pub written: usize,
    pub read: usize,
    pub new: usize,
}

/// One round: list, write what the bucket does not have, and read if `read` is true.
pub async fn round(node: &Node, bucket: &impl Bucket, read: bool) -> Result<Round> {
    let store = node.store();
    let prefix = prefix(&store.mesh());
    let keys: Vec<BoxKey> = node.meeting_keys().iter().map(BoxKey::new).collect();
    let now = node.meeting_key().map(|k| BoxKey::new(&k));
    let listed: HashSet<String> = bucket.list(&prefix).await?.into_iter().collect();
    let mut r = Round {
        listed: listed.len(),
        ..Round::default()
    };
    if let Some(k) = &now {
        for s in store.statements() {
            let name = k.name(&prefix, &s.id);
            if !listed.contains(&name) {
                bucket.put(&name, k.seal(s)?).await?;
                r.written += 1;
            }
        }
    }
    if read {
        let known: HashSet<String> = keys
            .iter()
            .flat_map(|k| store.statements().map(|s| k.name(&prefix, &s.id)))
            .collect();
        let mut found = Vec::new();
        for name in listed.difference(&known) {
            let number = name
                .rsplit('/')
                .next()
                .and_then(|n| n.split_once('-'))
                .and_then(|(n, _)| n.parse::<u32>().ok());
            // An object for a meeting key that this device never had: it cannot read it.
            let Some(k) = keys.iter().find(|k| Some(k.number) == number) else {
                continue;
            };
            match bucket.get(name).await.and_then(|raw| k.open(&raw)) {
                Ok(s) => found.push(s),
                Err(e) => debug!("mailbox object {name}: {e:#}"),
            }
            r.read += 1;
        }
        if !found.is_empty() {
            r.new = node.merge(found)?;
        }
    }
    if r.written > 0 || r.new > 0 {
        info!(
            "mailbox: {} objects, {} written, {} new statements",
            r.listed, r.written, r.new
        );
    }
    Ok(r)
}
