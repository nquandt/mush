//! Spike 6: a virtual network between two machines, with IP packets in iroh datagrams.
//!   overlay <my number> <number of the other> [<IP:port of the other>]
//! The keys come from the numbers, so this is only for a test. The side with an address dials.
//! It needs the right to make a network adapter. See `run.sh`.
use anyhow::{Context, Result, bail};
use bytes::Bytes;
use iroh::{
    Endpoint, EndpointAddr, PublicKey, RelayMode, SecretKey, TransportAddr,
    endpoint::{Connection, presets},
};
use std::{
    net::{Ipv6Addr, SocketAddr},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
    time::Duration,
};
use tun_rs::{AsyncDevice, DeviceBuilder};

const ALPN: &[u8] = b"mush-spike/overlay/0";
const PORT: u16 = 47000;
/// The smallest value that IPv6 permits.
const MTU: usize = 1280;

fn key(n: u8) -> SecretKey {
    SecretKey::from_bytes(blake3::hash(&[n]).as_bytes())
}

/// `fd` and 40 bits from the mesh, then 64 bits from the key. No list of used addresses.
fn address(mesh: &[u8], k: &PublicKey) -> Ipv6Addr {
    let (m, k) = (blake3::hash(mesh), blake3::hash(k.as_bytes()));
    let mut a = [0u8; 16];
    a[0] = 0xfd;
    a[1..6].copy_from_slice(&m.as_bytes()[..5]);
    a[8..].copy_from_slice(&k.as_bytes()[..8]);
    a.into()
}

#[derive(Default)]
struct Count {
    sent: AtomicU64,
    received: AtomicU64,
    split: AtomicU64,
    full: AtomicU64,
    wrong_sender: AtomicU64,
    own_iroh: AtomicU64,
    other: AtomicU64,
}

fn from_to(p: &[u8]) -> Option<(Ipv6Addr, Ipv6Addr)> {
    if p.len() < 40 || p[0] >> 4 != 6 {
        return None;
    }
    let at = |i: usize| Ipv6Addr::from(<[u8; 16]>::try_from(&p[i..i + 16]).unwrap());
    Some((at(8), at(24)))
}

/// A UDP packet from the socket of iroh. In the tunnel, it would be a tunnel in itself.
fn is_own_iroh(p: &[u8]) -> bool {
    p[6] == 17 && p.len() > 48 && u16::from_be_bytes([p[40], p[41]]) == PORT
}

/// Adapter to network. The first byte: 0 = a full packet, 1 = first part, 2 = second part.
async fn out(
    dev: Arc<AsyncDevice>,
    c: Connection,
    me: Ipv6Addr,
    peer: Ipv6Addr,
    n: Arc<Count>,
) -> Result<()> {
    let mut buf = vec![0u8; 65536];
    let mut id = 0u16;
    // For the test of the receiver: this machine also sends packets with a wrong sender address.
    let liar = std::env::var_os("LIAR").is_some();
    loop {
        let len = dev.recv(&mut buf).await?;
        let p = &buf[..len];
        let right = from_to(p).is_some_and(|(from, to)| to == peer && (liar || from == me));
        if !right {
            n.other.fetch_add(1, Relaxed);
            continue;
        }
        if is_own_iroh(p) {
            n.own_iroh.fetch_add(1, Relaxed);
            continue;
        }
        let max = c
            .max_datagram_size()
            .context("the other side accepts no datagrams")?;
        if len < max {
            let mut d = Vec::with_capacity(len + 1);
            d.push(0);
            d.extend_from_slice(p);
            c.send_datagram_wait(d.into()).await?;
        } else {
            id = id.wrapping_add(1);
            n.split.fetch_add(1, Relaxed);
            for (kind, part) in [(1, &p[..len / 2]), (2, &p[len / 2..])] {
                let mut d = Vec::with_capacity(part.len() + 3);
                d.push(kind);
                d.extend_from_slice(&id.to_be_bytes());
                d.extend_from_slice(part);
                c.send_datagram_wait(d.into()).await?;
            }
        }
        n.sent.fetch_add(1, Relaxed);
    }
}

/// Network to adapter. A packet must have the address of the machine that sent it.
async fn into(
    dev: Arc<AsyncDevice>,
    c: Connection,
    me: Ipv6Addr,
    peer: Ipv6Addr,
    n: Arc<Count>,
) -> Result<()> {
    let mut first: Option<(u16, Bytes)> = None;
    loop {
        let d = c.read_datagram().await?;
        let p: Bytes = match d.first() {
            Some(0) => d.slice(1..),
            Some(1) if d.len() > 3 => {
                first = Some((u16::from_be_bytes([d[1], d[2]]), d.slice(3..)));
                continue;
            }
            Some(2) if d.len() > 3 => match first.take() {
                Some((id, a)) if id == u16::from_be_bytes([d[1], d[2]]) => {
                    [&a[..], &d[3..]].concat().into()
                }
                _ => continue,
            },
            _ => continue,
        };
        if from_to(&p) != Some((peer, me)) {
            n.wrong_sender.fetch_add(1, Relaxed);
            continue;
        }
        if dev.send(&p).await.is_err() {
            n.full.fetch_add(1, Relaxed);
        }
        n.received.fetch_add(1, Relaxed);
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let [mine, other] = [0, 1].map(|i| a.get(i).and_then(|t| t.parse::<u8>().ok()));
    let (Some(mine), Some(other)) = (mine, other) else {
        bail!("overlay <my number> <number of the other> [<IP:port of the other>]");
    };
    let to: Option<SocketAddr> = a.get(2).map(|t| t.parse()).transpose()?;
    let (me, peer) = (
        address(b"spike", &key(mine).public()),
        address(b"spike", &key(other).public()),
    );
    let ep = Endpoint::builder(presets::Minimal)
        .relay_mode(RelayMode::Disabled)
        .secret_key(key(mine))
        .alpns(vec![ALPN.to_vec()])
        .bind_addr(SocketAddr::from(([0, 0, 0, 0], PORT)))?
        .bind()
        .await?;
    let dev = Arc::new(
        DeviceBuilder::new()
            .name("mushtest0")
            .ipv6(me, 64)
            .mtu(MTU as u16)
            .build_async()
            .context("cannot make the network adapter")?,
    );
    println!("me {me}\npeer {peer}");
    let c = match to {
        Some(ip) => {
            let addr = EndpointAddr::from_parts(key(other).public(), [TransportAddr::Ip(ip)]);
            ep.connect(addr, ALPN).await?
        }
        None => ep.accept().await.context("closed")?.await?,
    };
    if c.remote_id() != key(other).public() {
        bail!("this is a different machine");
    }
    println!("connected, largest datagram {:?}", c.max_datagram_size());
    // For comparison: one iroh stream, as `mush forward` uses, with no adapter.
    if to.is_some() {
        let (mut tx, t) = (c.open_uni().await?, std::time::Instant::now());
        let (block, mut sum) = (vec![0u8; 256 * 1024], 0usize);
        while t.elapsed() < Duration::from_secs(4) {
            tx.write_all(&block).await?;
            sum += block.len();
        }
        tx.finish()?;
        tx.stopped().await?;
        println!(
            "one iroh stream: {:.1} MB/s",
            sum as f64 / t.elapsed().as_secs_f64() / 1e6
        );
    } else {
        let mut rx = c.accept_uni().await?;
        while rx.read_chunk(1 << 20).await?.is_some() {}
    }
    let n = Arc::new(Count::default());
    let show = {
        let (n, c) = (n.clone(), c.clone());
        async move {
            loop {
                tokio::time::sleep(Duration::from_secs(5)).await;
                let g = |a: &AtomicU64| a.load(Relaxed);
                println!(
                    "sent {} received {} split {} full {} wrong-sender {} own-iroh {} other {} largest {:?}",
                    g(&n.sent),
                    g(&n.received),
                    g(&n.split),
                    g(&n.full),
                    g(&n.wrong_sender),
                    g(&n.own_iroh),
                    g(&n.other),
                    c.max_datagram_size()
                );
            }
        }
    };
    tokio::select! {
        r = out(dev.clone(), c.clone(), me, peer, n.clone()) => r,
        r = into(dev, c, me, peer, n) => r,
        _ = show => Ok(()),
    }
}
