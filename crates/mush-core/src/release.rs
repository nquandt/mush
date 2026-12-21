//! Releases. The mush project signs a manifest. The owner of a mesh approves its hash.
//! A machine installs a file only if both are true (section 8.1).
use crate::{Key, Secret};
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;

const SIGN: &[u8] = b"mush release v1\0";

/// The public key of the mush project. Its private key never goes on a machine of a mesh.
pub const PROJECT_KEY: Key = Key(hex32(
    "c385b5d3f611656de5f8c2979dd732fcebfd5d3f62f30f12e8530737b4b6605e",
));

const fn hex32(s: &str) -> [u8; 32] {
    const fn digit(c: u8) -> u8 {
        match c {
            b'0'..=b'9' => c - b'0',
            b'a'..=b'f' => c - b'a' + 10,
            _ => panic!("not a hex digit"),
        }
    }
    let b = s.as_bytes();
    assert!(b.len() == 64);
    let mut out = [0u8; 32];
    let mut i = 0;
    while i < 32 {
        out[i] = digit(b[2 * i]) << 4 | digit(b[2 * i + 1]);
        i += 1;
    }
    out
}

/// One program file of a release.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct File {
    /// For example `linux-x86_64`. See [`target`].
    pub target: String,
    pub size: u64,
    pub hash: [u8; 32],
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub version: String,
    /// Seconds since 1970.
    pub time: u64,
    pub files: Vec<File>,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ReleaseError {
    #[error("the release file is damaged")]
    Format,
    #[error("the mush project did not sign this release")]
    Signature,
}

impl Manifest {
    /// The bytes of the manifest file: the manifest, then the signature.
    pub fn sign(&self, secret: &Secret) -> Vec<u8> {
        let mut bytes = postcard::to_stdvec(self).expect("a manifest always encodes");
        let signature = secret.sign(&[SIGN, &bytes].concat());
        bytes.extend_from_slice(&signature);
        bytes
    }

    /// Checks the signature with `key`, normally [`PROJECT_KEY`].
    pub fn open(bytes: &[u8], key: &Key) -> Result<Manifest, ReleaseError> {
        let at = bytes.len().checked_sub(64).ok_or(ReleaseError::Format)?;
        let (body, signature) = bytes.split_at(at);
        let signature: [u8; 64] = signature.try_into().map_err(|_| ReleaseError::Format)?;
        if !key.verify(&[SIGN, body].concat(), &signature) {
            return Err(ReleaseError::Signature);
        }
        let m: Manifest = postcard::from_bytes(body).map_err(|_| ReleaseError::Format)?;
        if parse_version(&m.version).is_none() {
            return Err(ReleaseError::Format);
        }
        Ok(m)
    }

    pub fn file(&self, target: &str) -> Option<&File> {
        self.files.iter().find(|f| f.target == target)
    }
}

/// The hash that the owner approves: of the full manifest file, with the signature.
pub fn manifest_hash(bytes: &[u8]) -> [u8; 32] {
    *blake3::hash(bytes).as_bytes()
}

pub fn file_hash(bytes: &[u8]) -> [u8; 32] {
    *blake3::hash(bytes).as_bytes()
}

/// The system and the CPU of this program, for example `linux-x86_64` or `windows-x86_64`.
pub fn target() -> String {
    format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH)
}

/// `1.2.3` gives `[1, 2, 3]`. Other text gives `None`.
pub fn parse_version(v: &str) -> Option<[u64; 3]> {
    let mut parts = v.split('.').map(|p| p.parse::<u64>().ok());
    let out = [parts.next()??, parts.next()??, parts.next()??];
    parts.next().is_none().then_some(out)
}

/// Compares two versions. A bad version is lower than all good versions.
pub fn compare(a: &str, b: &str) -> Ordering {
    parse_version(a).cmp(&parse_version(b))
}

/// The newest approved release that is newer than `current`.
pub fn newest<'a>(
    releases: &'a [(String, [u8; 32])],
    current: &str,
) -> Option<&'a (String, [u8; 32])> {
    releases
        .iter()
        .filter(|(v, _)| compare(v, current) == Ordering::Greater)
        .max_by(|a, b| compare(&a.0, &b.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest() -> Manifest {
        Manifest {
            version: "0.2.0".into(),
            time: 1,
            files: vec![File {
                target: "linux-x86_64".into(),
                size: 3,
                hash: file_hash(b"abc"),
            }],
        }
    }

    #[test]
    fn a_signed_manifest_opens() {
        let s = Secret::generate();
        let bytes = manifest().sign(&s);
        assert_eq!(Manifest::open(&bytes, &s.public()), Ok(manifest()));
    }

    #[test]
    fn a_different_key_or_a_changed_byte_is_refused() {
        let s = Secret::generate();
        let mut bytes = manifest().sign(&s);
        assert_eq!(
            Manifest::open(&bytes, &Secret::generate().public()),
            Err(ReleaseError::Signature)
        );
        bytes[2] ^= 1;
        assert_eq!(
            Manifest::open(&bytes, &s.public()),
            Err(ReleaseError::Signature)
        );
        assert_eq!(
            Manifest::open(&[1, 2], &s.public()),
            Err(ReleaseError::Format)
        );
    }

    #[test]
    fn versions_sort_as_numbers() {
        assert_eq!(compare("0.10.0", "0.9.9"), Ordering::Greater);
        assert_eq!(compare("1.0", "0.0.1"), Ordering::Less);
        let list = vec![
            ("0.2.0".to_string(), [1; 32]),
            ("0.3.0".to_string(), [2; 32]),
            ("0.1.0".to_string(), [3; 32]),
        ];
        assert_eq!(newest(&list, "0.1.0").map(|r| r.1), Some([2; 32]));
        assert_eq!(newest(&list, "0.3.0"), None);
    }
}
