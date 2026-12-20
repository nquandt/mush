//! Keys. A public key is also the iroh dial ID of a device.
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use serde::{Deserialize, Serialize};
use std::{fmt, str::FromStr};
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

/// The number of meeting keys in one block. A control device with `manage` holds one block.
pub const MEETING_BLOCK: u32 = 32;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum KeyError {
    #[error("this is not a key of 64 hexadecimal characters")]
    Format,
    #[error("the recovery words are not correct: {0}")]
    Words(String),
}

/// A public key.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Key(pub [u8; 32]);

impl Key {
    pub fn verify(&self, message: &[u8], signature: &[u8; 64]) -> bool {
        VerifyingKey::from_bytes(&self.0)
            .and_then(|k| k.verify_strict(message, &Signature::from_bytes(signature)))
            .is_ok()
    }

    /// The first characters, for a person. Never use this to identify a key.
    pub fn short(&self) -> String {
        self.to_string()[..10].to_owned()
    }
}

impl fmt::Display for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.iter().try_for_each(|b| write!(f, "{b:02x}"))
    }
}

impl fmt::Debug for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.short())
    }
}

impl FromStr for Key {
    type Err = KeyError;

    fn from_str(s: &str) -> Result<Self, KeyError> {
        let s = s.as_bytes();
        if s.len() != 64 {
            return Err(KeyError::Format);
        }
        let digit = |c: u8| (c as char).to_digit(16).ok_or(KeyError::Format);
        let mut out = [0; 32];
        for (o, pair) in out.iter_mut().zip(s.as_chunks::<2>().0) {
            *o = (digit(pair[0])? * 16 + digit(pair[1])?) as u8;
        }
        Ok(Key(out))
    }
}

/// A private key. The memory is cleared when the value goes away.
#[derive(Clone)]
pub struct Secret(SigningKey);

impl Secret {
    pub fn generate() -> Self {
        Self::from_seed(&Zeroizing::new(random()))
    }

    pub fn from_seed(seed: &[u8; 32]) -> Self {
        Secret(SigningKey::from_bytes(seed))
    }

    pub fn seed(&self) -> Zeroizing<[u8; 32]> {
        Zeroizing::new(self.0.to_bytes())
    }

    pub fn public(&self) -> Key {
        Key(self.0.verifying_key().to_bytes())
    }

    pub fn sign(&self, message: &[u8]) -> [u8; 64] {
        self.0.sign(message).to_bytes()
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Secret({})", self.public().short())
    }
}

/// The root of a mesh, from the 24 words. Keep it in memory for a short time only.
pub struct Root {
    entropy: Zeroizing<[u8; 32]>,
}

impl Root {
    pub fn generate() -> Self {
        Root {
            entropy: Zeroizing::new(random()),
        }
    }

    pub fn from_words(words: &str) -> Result<Self, KeyError> {
        let words = Zeroizing::new(
            words
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .to_lowercase(),
        );
        let parsed =
            bip39::Mnemonic::parse(words.as_str()).map_err(|e| KeyError::Words(e.to_string()))?;
        let entropy = Zeroizing::new(parsed.to_entropy());
        let entropy = <[u8; 32]>::try_from(entropy.as_slice())
            .map_err(|_| KeyError::Words("24 words are necessary".into()))?;
        Ok(Root {
            entropy: Zeroizing::new(entropy),
        })
    }

    pub fn words(&self) -> Zeroizing<String> {
        let m = bip39::Mnemonic::from_entropy(self.entropy.as_slice())
            .expect("32 bytes are always 24 words");
        Zeroizing::new(m.to_string())
    }

    pub fn secret(&self) -> Secret {
        let seed = Zeroizing::new(blake3::derive_key(
            "mush v1 root signing key",
            self.entropy.as_slice(),
        ));
        Secret::from_seed(&seed)
    }

    /// Meeting key `number`. Block `b` has the numbers `b * 32` to `b * 32 + 31`.
    pub fn meeting_key(&self, number: u32) -> MeetingKey {
        let mut input = Zeroizing::new([0u8; 36]);
        input[..32].copy_from_slice(self.entropy.as_slice());
        input[32..].copy_from_slice(&number.to_be_bytes());
        MeetingKey {
            number,
            sign: blake3::derive_key("mush v1 meeting signing key", input.as_slice()),
            encrypt: blake3::derive_key("mush v1 meeting encryption key", input.as_slice()),
        }
    }
}

/// The two secrets of one meeting record. Each member holds the pair that is in use.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Zeroize, ZeroizeOnDrop)]
pub struct MeetingKey {
    pub number: u32,
    pub sign: [u8; 32],
    pub encrypt: [u8; 32],
}

impl MeetingKey {
    /// A public value that shows if a key is the correct one. It does not show the key.
    pub fn check(&self) -> [u8; 32] {
        let both = Zeroizing::new([self.sign, self.encrypt].concat());
        blake3::derive_key("mush v1 meeting key check", &both)
    }
}

impl fmt::Debug for MeetingKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "MeetingKey({})", self.number)
    }
}

/// Two words and a number that a person can compare on two screens.
pub fn check_code(parts: &[&[u8]]) -> String {
    let mut h = blake3::Hasher::new_derive_key("mush v1 check code");
    for p in parts {
        h.update(&(p.len() as u64).to_be_bytes()).update(p);
    }
    let hash = h.finalize();
    let n = |i: usize| u16::from_be_bytes([hash.as_bytes()[i], hash.as_bytes()[i + 1]]) as usize;
    let words = bip39::Language::English.word_list();
    format!(
        "{}-{}-{:02}",
        words[n(0) % 2048],
        words[n(2) % 2048],
        n(4) % 100
    )
}

pub fn random<const N: usize>() -> [u8; N] {
    let mut out = [0; N];
    getrandom::fill(&mut out).expect("the system gives random numbers");
    out
}

pub fn hash(bytes: &[u8]) -> [u8; 32] {
    *blake3::hash(bytes).as_bytes()
}
