//! Spike 1: can 24 words alone find a mesh, through n0 DNS and through the DHT?
//! Each command is a new process, so no cache helps a later command.
//! It uses random test keys only.
use anyhow::{Context, Result, anyhow, bail};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use bip39::Mnemonic;
use chacha20poly1305::{KeyInit, XChaCha20Poly1305, aead::Aead};
use pkarr::{
    Client, Keypair, ResolvePolicy, SignedPacket, Timestamp,
    dns::rdata::{RData, TXT},
};
use std::time::{Duration, Instant};

const N0: &str = "https://dns.iroh.link/pkarr";
const NAME: &str = "_mush";

struct Keys {
    meeting: Keypair,
    cipher: XChaCha20Poly1305,
}

/// The 24 words give the root secret. The root secret gives both meeting keys.
/// A member gets only the two derived keys, so it cannot calculate the root key.
fn keys(words: &str) -> Result<Keys> {
    let root = Mnemonic::parse(words)?.to_entropy();
    if root.len() != 32 {
        bail!("24 words are necessary");
    }
    let seed = blake3::derive_key("mush 2026-12 meeting record signing key", &root);
    let enc = blake3::derive_key("mush 2026-12 meeting record encryption key", &root);
    Ok(Keys {
        meeting: Keypair::from_secret_key(&seed),
        cipher: XChaCha20Poly1305::new(&enc.into()),
    })
}

fn random<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    getrandom::fill(&mut b).expect("random numbers");
    b
}

fn client(net: &str) -> Result<Client> {
    let mut b = Client::builder();
    match net {
        "dht" => b.no_relays(),
        "n0" => b.no_dht().relays(&[N0])?,
        _ => bail!("the network is dht or n0"),
    };
    b.relay_request_timeout(Duration::from_secs(20));
    Ok(b.build()?)
}

fn seal(k: &Keys, ids: &[[u8; 32]], at: Timestamp) -> Result<SignedPacket> {
    let nonce: [u8; 24] = random();
    let body = k
        .cipher
        .encrypt(&nonce.into(), ids.concat().as_slice())
        .map_err(|_| anyhow!("encrypt"))?;
    let text = B64.encode([nonce.as_slice(), &body].concat());
    let mut txt = TXT::new();
    for part in text.as_bytes().chunks(255) {
        txt.add_string(std::str::from_utf8(part)?)?;
    }
    Ok(SignedPacket::builder()
        .txt(NAME.try_into()?, txt, 300)
        .timestamp(at)
        .sign(&k.meeting)?)
}

fn open(k: &Keys, p: &SignedPacket) -> Result<Vec<[u8; 32]>> {
    let text = p
        .all_resource_records()
        .find_map(|r| match &r.rdata {
            RData::TXT(t) => String::try_from(t.clone()).ok(),
            _ => None,
        })
        .context("no TXT record")?;
    let raw = B64.decode(text)?;
    let (nonce, body) = raw.split_at_checked(24).context("short record")?;
    let nonce: [u8; 24] = nonce.try_into()?;
    let plain = k
        .cipher
        .decrypt(&nonce.into(), body)
        .map_err(|_| anyhow!("cannot decrypt"))?;
    Ok(plain.as_chunks::<32>().0.to_vec())
}

fn show(ids: &[[u8; 32]]) -> String {
    let h: String = ids[0][..4].iter().map(|b| format!("{b:02x}")).collect();
    format!("{} IDs, first {h}", ids.len())
}

async fn find(net: &str, k: &Keys) -> Result<(Vec<[u8; 32]>, SignedPacket)> {
    let p = client(net)?
        .resolve(&k.meeting.public_key(), ResolvePolicy::NetworkOnly)
        .await?;
    Ok((open(k, &p)?, p))
}

#[tokio::main]
async fn main() -> Result<()> {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let cmd = a.first().map(String::as_str).unwrap_or("");
    if cmd == "new" {
        println!("{}", Mnemonic::from_entropy(&random::<32>())?);
        return Ok(());
    }
    let k = keys(&std::env::var("MUSH_TEST_WORDS").context("set MUSH_TEST_WORDS")?)?;
    let net = a.get(1).map(String::as_str).unwrap_or("");
    let t = Instant::now();
    match cmd {
        // The largest record that the format accepts
        "size" => {
            let mut n = 1;
            while seal(&k, &vec![random(); n + 1], Timestamp::now()).is_ok() {
                n += 1;
            }
            let p = seal(&k, &vec![random(); n], Timestamp::now())?;
            println!("maximum {n} IDs, {} bytes of DNS data", p.encoded_packet().len());
        }
        "publish" => {
            let n: usize = a.get(2).context("count")?.parse()?;
            let ids: Vec<[u8; 32]> = (0..n).map(|_| random()).collect();
            let r = client(net)?.publish(&seal(&k, &ids, Timestamp::now())?).await?;
            println!("{net}: wrote {} in {:.1?}, {r:?}", show(&ids), t.elapsed());
        }
        "find" => {
            let (ids, p) = find(net, &k).await?;
            println!("{net}: found {} in {:.1?}, age {} s", show(&ids), t.elapsed(), p.elapsed());
        }
        // An old record must not replace a new one
        "old" => {
            let at = Timestamp::now() - 3_600_000_000;
            let ids = [random::<32>()];
            let r = client(net)?.publish(&seal(&k, &ids, at)?).await;
            let (now, _) = find(net, &k).await?;
            println!("{net}: old write gave {r:?}; the record is now {}", show(&now));
            if now[0] == ids[0] {
                bail!("{net}: the old record replaced the new record");
            }
        }
        // A lost device writes a record with a date 10 years in the future
        "future" => {
            let bad = [random::<32>()];
            let at = Timestamp::now() + 10 * 365 * 86_400 * 1_000_000;
            let r = client(net)?.publish(&seal(&k, &bad, at)?).await;
            let good = [random::<32>(); 2];
            let s = client(net)?.publish(&seal(&k, &good, Timestamp::now())?).await;
            println!("{net}: future write {r:?}; correct write after it {s:?}");
            let (now, _) = find(net, &k).await?;
            println!("{net}: the record is now {}", if now[0] == bad[0] { "the FUTURE record: blocked" } else { "the correct record" });
        }
        // Numbered keys: key 4 is blocked by a lost device, key 5 is in use. Read all 32 at once.
        "scan" => {
            let w = std::env::var("MUSH_TEST_WORDS")?;
            let root = Mnemonic::parse(&w)?.to_entropy();
            let key = |n: u32| {
                let part = |use_for: &str| {
                    blake3::derive_key(use_for, &[root.as_slice(), &n.to_be_bytes()].concat())
                };
                Keys {
                    meeting: Keypair::from_secret_key(&part("mush 2026-12 numbered meeting signing key")),
                    cipher: XChaCha20Poly1305::new(&part("mush 2026-12 numbered meeting encryption key").into()),
                }
            };
            let c = client(net)?;
            let far = Timestamp::now() + 10 * 365 * 86_400 * 1_000_000;
            c.publish(&seal(&key(4), &[random()], far)?).await?;
            let good = vec![random::<32>(); 3];
            c.publish(&seal(&key(5), &good, Timestamp::now())?).await?;
            let t = Instant::now();
            let reader = client(net)?;
            let mut all = tokio::task::JoinSet::new();
            for n in 0..32 {
                let (r, k) = (reader.clone(), key(n));
                all.spawn(async move {
                    let p = r.resolve(&k.meeting.public_key(), ResolvePolicy::NetworkOnly).await;
                    (n, p.map_err(|e| e.to_string()).and_then(|p| open(&k, &p).map_err(|e| e.to_string())))
                });
            }
            let (mut found, mut errors) = (vec![], std::collections::BTreeMap::new());
            while let Some(x) = all.join_next().await {
                match x? { (n, Ok(ids)) => found.push((n, ids)), (_, Err(e)) => *errors.entry(e).or_insert(0) += 1 }
            }
            found.sort();
            println!("{net}: 32 keys read in {:.1?}; records at {:?}; others {errors:?}", t.elapsed(), found.iter().map(|x| x.0).collect::<Vec<_>>());
            if found.last().map(|x| (x.0, &x.1)) != Some((5, &good)) { bail!("{net}: the highest number is not the correct record"); }
            println!("{net}: the highest number gives the correct record");
        }
        // Two machines write at the same time
        "race" => {
            let (x, y) = (vec![random::<32>(); 2], vec![random::<32>(); 3]);
            let (c, d) = (client(net)?, client(net)?);
            let at = Timestamp::now();
            let (p, q) = (seal(&k, &x, at)?, seal(&k, &y, at)?);
            let (r, s) = tokio::join!(c.publish(&p), d.publish(&q));
            println!("{net}: A {} {r:?}\n{net}: B {} {s:?}", show(&x), show(&y));
            let mut bad = 0;
            for i in 1..=6 {
                match find(net, &k).await {
                    Ok((got, _)) if got == x || got == y => println!("{net}: read {i}: {}", show(&got)),
                    Ok((got, _)) => { bad += 1; println!("{net}: read {i}: OTHER {}", show(&got)) }
                    Err(e) => { bad += 1; println!("{net}: read {i}: {e:#}") }
                }
            }
            if bad > 0 { bail!("{net}: {bad} of 6 reads were wrong"); }
        }
        // A normal, small number of writes, one after the other
        "repeat" => {
            let c = client(net)?;
            for i in 1..=20 {
                if let Err(e) = c.publish(&seal(&k, &[random()], Timestamp::now())?).await {
                    bail!("{net}: write {i} of 20: {e}");
                }
            }
            println!("{net}: 20 writes in {:.1?}, no refusal", t.elapsed());
        }
        _ => bail!("commands: new, size, publish, find, old, future, race, repeat"),
    }
    Ok(())
}
