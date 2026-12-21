//! The facts of a machine: its hardware, its system and how full it is.
//!
//! Each machine signs its own facts record and sends it to the mesh, as it does with the
//! presence record. So each member knows the facts of all machines, also of a machine that is
//! off now. The record is larger than the presence record and changes less often, so it travels
//! in its own messages ([`crate::wire::Msg::Facts`]).
use anyhow::Result;
use mush_core::{Id, Key, Secret};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The largest signed facts record.
pub const MAX_FACTS: usize = 4 * 1024;
/// The number of records in one message.
pub const PER_MESSAGE: usize = 200;
/// The first version that sends and reads facts records.
pub const FIRST_VERSION: &str = "0.1.3";

const SIGN: &[u8] = b"mush facts v1\0";

/// A disk or a volume.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Disk {
    /// The mount point, for example `/` or `C:\`.
    pub mount: String,
    /// The file system, for example `ext4` or `NTFS`.
    pub fs: String,
    pub total: u64,
    pub free: u64,
    pub removable: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Facts {
    pub mesh: Id,
    pub key: Key,
    /// The highest number wins. It is the time in milliseconds when the machine collected the facts.
    pub number: u64,
    /// The name that the system gives itself. It can be different from the name in the mesh.
    pub host: String,
    /// For example `Ubuntu 24.04.1 LTS`, `macOS 15.2` or `Windows 11 Pro 24H2`.
    pub system: String,
    pub kernel: String,
    /// For example `x86_64` or `aarch64`.
    pub arch: String,
    /// The CPU model.
    pub cpu: String,
    pub cores: u32,
    pub threads: u32,
    /// Bytes.
    pub memory: u64,
    pub memory_used: u64,
    pub swap: u64,
    pub swap_used: u64,
    pub disks: Vec<Disk>,
    /// Seconds since 1970.
    pub boot: u64,
    /// The load average of 1, 5 and 15 minutes. Windows has none: all zero.
    pub load: [f32; 3],
    /// Other facts with a name, for later versions. Old versions show them as text.
    pub more: BTreeMap<String, String>,
}

impl Facts {
    /// Signs the record. Long lists are cut so the record stays below [`MAX_FACTS`].
    pub fn sign(&self, secret: &Secret) -> Result<Vec<u8>> {
        let mut f = self.clone();
        loop {
            let mut bytes = postcard::to_stdvec(&f)?;
            if bytes.len() + 64 <= MAX_FACTS {
                let signature = secret.sign(&[SIGN, &bytes].concat());
                bytes.extend_from_slice(&signature);
                return Ok(bytes);
            }
            if f.more.pop_last().is_none() && f.disks.pop().is_none() {
                anyhow::bail!("the facts record is too large");
            }
        }
    }

    pub fn parse(bytes: &[u8], mesh: Id) -> Option<Facts> {
        let (body, signature) = bytes
            .split_last_chunk::<64>()
            .filter(|_| bytes.len() <= MAX_FACTS)?;
        let f: Facts = postcard::from_bytes(body).ok()?;
        (f.mesh == mesh && f.key.verify(&[SIGN, body].concat(), signature)).then_some(f)
    }
}

/// True if a machine of `version` reads facts messages.
pub fn reads_facts(version: &str) -> bool {
    mush_core::release::compare(version, FIRST_VERSION) != std::cmp::Ordering::Less
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(secret: &Secret, mesh: Id) -> Facts {
        Facts {
            mesh,
            key: secret.public(),
            number: 7,
            host: "dell-1".into(),
            system: "Ubuntu 24.04.1 LTS".into(),
            kernel: "6.8.0".into(),
            arch: "x86_64".into(),
            cpu: "Intel Core i7-8700".into(),
            cores: 6,
            threads: 12,
            memory: 16 << 30,
            memory_used: 3 << 30,
            swap: 0,
            swap_used: 0,
            disks: vec![Disk {
                mount: "/".into(),
                fs: "ext4".into(),
                total: 500 << 30,
                free: 200 << 30,
                removable: false,
            }],
            boot: 1_700_000_000,
            load: [0.5, 0.4, 0.3],
            more: BTreeMap::new(),
        }
    }

    #[test]
    fn signs_and_reads() {
        let secret = Secret::generate();
        let mesh = Id([3; 32]);
        let f = sample(&secret, mesh);
        let bytes = f.sign(&secret).unwrap();
        assert_eq!(Facts::parse(&bytes, mesh), Some(f.clone()));
        // A different mesh, or a changed byte, gives nothing.
        assert_eq!(Facts::parse(&bytes, Id([4; 32])), None);
        let mut bad = bytes.clone();
        bad[10] ^= 1;
        assert_eq!(Facts::parse(&bad, mesh), None);
    }

    #[test]
    fn a_large_record_is_cut() {
        let secret = Secret::generate();
        let mesh = Id([3; 32]);
        let mut f = sample(&secret, mesh);
        f.disks = (0..200)
            .map(|i| Disk {
                mount: format!("/mnt/disk-with-a-long-name-{i}"),
                fs: "ext4".into(),
                total: 1,
                free: 1,
                removable: true,
            })
            .collect();
        let bytes = f.sign(&secret).unwrap();
        assert!(bytes.len() <= MAX_FACTS);
        let back = Facts::parse(&bytes, mesh).unwrap();
        assert!(back.disks.len() < 200 && !back.disks.is_empty());
        assert_eq!(back.disks[0].mount, "/mnt/disk-with-a-long-name-0");
    }

    #[test]
    fn versions() {
        assert!(!reads_facts("0.1.2"));
        assert!(reads_facts("0.1.3"));
        assert!(reads_facts("0.2.0"));
        assert!(!reads_facts("bad"));
    }
}
