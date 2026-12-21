//! The signed request, and the encryption between a control device and a helper.
use anyhow::{Context, Result, bail};
use chacha20poly1305::{ChaCha20Poly1305, Key as CipherKey, KeyInit, Nonce, aead::Aead};
use mush_core::{Id, Key, Secret, passkey::SignedOrder};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::time::Duration;
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    time::timeout,
};
use x25519_dalek::{PublicKey, StaticSecret};

use crate::Op;

const MAX_FRAME: usize = 64 * 1024;
const VERSION: u8 = 1;
const WAIT: Duration = Duration::from_secs(20);

pub type Reader = Box<dyn AsyncRead + Send + Unpin>;
pub type Writer = Box<dyn AsyncWrite + Send + Unpin>;

#[derive(Debug, Serialize, Deserialize)]
pub struct Hello {
    pub version: u8,
    /// A new key for each session. It is also the random number of the session.
    pub key: [u8; 32],
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Ask {
    pub who: Key,
    pub key: [u8; 32],
    /// The signature of `who`, and then the request. Only the helper can read them.
    pub sealed: Vec<u8>,
}

/// The start of a request with an order from a browser (section 9.1 of the architecture). A
/// mushd forwards it. The order has its own time and random number, so it is not bound to the
/// `Hello` of the helper; the helper refuses a copy with its list of random numbers.
const BROWSER: &[u8; 16] = b"mush browser v1\0";

#[derive(Debug, Serialize, Deserialize)]
struct AskOrder {
    key: [u8; 32],
    /// The order, and then the operation.
    sealed: Vec<u8>,
}

/// Who asks for the session.
#[derive(Debug)]
pub enum Asker {
    /// A control device signed the request.
    Device(Key),
    /// A passkey or its session key signed the order. The helper must check the order.
    Browser(Box<SignedOrder>),
}

/// The hash of an operation in an order.
pub fn op_hash(op: &Op) -> Result<[u8; 32]> {
    Ok(*blake3::hash(&postcard::to_stdvec(op)?).as_bytes())
}

/// What the control device signs.
fn text(mesh: Id, machine: &Key, hello: &[u8; 32], ask: &[u8; 32], op: &[u8]) -> Vec<u8> {
    [
        b"mush op v1\0".as_slice(),
        &mesh.0,
        &machine.0,
        hello,
        ask,
        blake3::hash(op).as_bytes(),
    ]
    .concat()
}

async fn write_frame(to: &mut Writer, bytes: &[u8]) -> Result<()> {
    let mut all = Vec::with_capacity(4 + bytes.len());
    all.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
    all.extend_from_slice(bytes);
    to.write_all(&all).await?;
    to.flush().await?;
    Ok(())
}

async fn read_frame(from: &mut Reader) -> Result<Vec<u8>> {
    let size = from.read_u32().await? as usize;
    if size > MAX_FRAME {
        bail!("a message of {size} bytes is too large");
    }
    let mut bytes = vec![0; size];
    from.read_exact(&mut bytes).await?;
    Ok(bytes)
}

fn decode<T: DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    match postcard::take_from_bytes(bytes) {
        Ok((m, [])) => Ok(m),
        _ => bail!("the other side sent a wrong message"),
    }
}

struct Cipher {
    cipher: ChaCha20Poly1305,
    /// Each message has its own number, so nobody can repeat, remove or move one.
    number: u64,
}

impl Cipher {
    fn next(&mut self) -> Nonce {
        let mut n = [0; 12];
        n[..8].copy_from_slice(&self.number.to_le_bytes());
        self.number += 1;
        n.into()
    }

    fn seal(&mut self, plain: &[u8]) -> Result<Vec<u8>> {
        let n = self.next();
        self.cipher
            .encrypt(&n, plain)
            .ok()
            .context("cannot encrypt")
    }

    fn open(&mut self, sealed: &[u8]) -> Result<Vec<u8>> {
        let n = self.next();
        self.cipher
            .decrypt(&n, sealed)
            .ok()
            .context("a message has a wrong seal")
    }
}

/// The ciphers to the machine and from the machine.
fn ciphers(
    mine: &StaticSecret,
    theirs: [u8; 32],
    hello: &[u8; 32],
    ask: &[u8; 32],
) -> Result<(Cipher, Cipher)> {
    let shared = mine.diffie_hellman(&PublicKey::from(theirs));
    if !shared.was_contributory() {
        bail!("the other side sent a wrong key");
    }
    let input = [shared.as_bytes().as_slice(), hello, ask].concat();
    let make = |name| Cipher {
        cipher: ChaCha20Poly1305::new(&CipherKey::from(blake3::derive_key(name, &input))),
        number: 0,
    };
    Ok((
        make("mush v1 session to machine"),
        make("mush v1 session from machine"),
    ))
}

pub struct Sender {
    to: Writer,
    cipher: Cipher,
}

impl Sender {
    pub async fn send(&mut self, m: &impl Serialize) -> Result<()> {
        let sealed = self.cipher.seal(&postcard::to_stdvec(m)?)?;
        write_frame(&mut self.to, &sealed).await
    }

    pub async fn finish(mut self) {
        let _ = self.to.shutdown().await;
    }
}

pub struct Receiver {
    from: Reader,
    cipher: Cipher,
}

impl Receiver {
    /// Do not stop this function before its end: a part of a message is then lost.
    pub async fn receive<T: DeserializeOwned>(&mut self) -> Result<T> {
        decode(&self.cipher.open(&read_frame(&mut self.from).await?)?)
    }
}

/// The side of the control device.
pub async fn ask(
    mut from: Reader,
    mut to: Writer,
    me: &Secret,
    mesh: Id,
    machine: &Key,
    op: &Op,
) -> Result<(Sender, Receiver)> {
    let hello: Hello = decode(
        &timeout(WAIT, read_frame(&mut from))
            .await
            .context("the machine does not answer")??,
    )?;
    if hello.version != VERSION {
        bail!(
            "the machine uses a different session version ({})",
            hello.version
        );
    }
    let secret = StaticSecret::from(mush_core::keys::random::<32>());
    let key = PublicKey::from(&secret).to_bytes();
    let (mut up, down) = ciphers(&secret, hello.key, &hello.key, &key)?;
    let op = postcard::to_stdvec(op)?;
    let mut plain = me
        .sign(&text(mesh, machine, &hello.key, &key, &op))
        .to_vec();
    plain.extend_from_slice(&op);
    if plain.len() > MAX_FRAME / 2 {
        bail!("the command is too long");
    }
    let ask = Ask {
        who: me.public(),
        key,
        sealed: up.seal(&plain)?,
    };
    write_frame(&mut to, &postcard::to_stdvec(&ask)?).await?;
    Ok((Sender { to, cipher: up }, Receiver { from, cipher: down }))
}

/// The side of a mushd that forwards an order from a browser.
pub async fn ask_order(
    mut from: Reader,
    mut to: Writer,
    order: &SignedOrder,
    op: &Op,
) -> Result<(Sender, Receiver)> {
    let hello: Hello = decode(
        &timeout(WAIT, read_frame(&mut from))
            .await
            .context("the machine does not answer")??,
    )?;
    if hello.version != VERSION {
        bail!(
            "the machine uses a different session version ({})",
            hello.version
        );
    }
    let secret = StaticSecret::from(mush_core::keys::random::<32>());
    let key = PublicKey::from(&secret).to_bytes();
    let (mut up, down) = ciphers(&secret, hello.key, &hello.key, &key)?;
    let plain = postcard::to_stdvec(&(order, postcard::to_stdvec(op)?))?;
    if plain.len() > MAX_FRAME / 2 {
        bail!("the command is too long");
    }
    let mut frame = BROWSER.to_vec();
    frame.extend(postcard::to_stdvec(&AskOrder {
        key,
        sealed: up.seal(&plain)?,
    })?);
    write_frame(&mut to, &frame).await?;
    Ok((Sender { to, cipher: up }, Receiver { from, cipher: down }))
}

/// The side of the helper. It returns who asks. The caller must check the rights, and for a
/// browser the order.
pub async fn answer(
    mut from: Reader,
    mut to: Writer,
    mesh: Id,
    machine: &Key,
) -> Result<(Asker, Op, Sender, Receiver)> {
    let secret = StaticSecret::from(mush_core::keys::random::<32>());
    let hello = PublicKey::from(&secret).to_bytes();
    write_frame(
        &mut to,
        &postcard::to_stdvec(&Hello {
            version: VERSION,
            key: hello,
        })?,
    )
    .await?;
    let frame = timeout(WAIT, read_frame(&mut from))
        .await
        .context("no request")??;
    if let Some(rest) = frame.strip_prefix(BROWSER.as_slice()) {
        let ask: AskOrder = decode(rest)?;
        let (mut up, down) = ciphers(&secret, ask.key, &hello, &ask.key)?;
        let (order, op): (SignedOrder, Vec<u8>) = decode(&up.open(&ask.sealed)?)?;
        let op: Op = decode(&op)?;
        return Ok((
            Asker::Browser(Box::new(order)),
            op,
            Sender { to, cipher: down },
            Receiver { from, cipher: up },
        ));
    }
    let ask: Ask = decode(&frame)?;
    let (mut up, down) = ciphers(&secret, ask.key, &hello, &ask.key)?;
    let plain = up.open(&ask.sealed)?;
    let (signature, op) = plain.split_first_chunk::<64>().context("a wrong request")?;
    if !ask
        .who
        .verify(&text(mesh, machine, &hello, &ask.key, op), signature)
    {
        bail!("the signature of the request is wrong");
    }
    Ok((
        Asker::Device(ask.who),
        decode(op)?,
        Sender { to, cipher: down },
        Receiver { from, cipher: up },
    ))
}
