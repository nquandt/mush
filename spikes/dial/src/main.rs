//! Spike 2: dial a machine by its ID only, in three ways.
//!   dial listen <n0|relay|lan>        prints its ID, then waits
//!   dial to <n0|relay|lan> <id> [MiB] dials, measures, exits
//! It prints the kind of each path, not the IP addresses.
use anyhow::{Context, Result, bail};
use iroh::{Endpoint, EndpointId, RelayMode, SecretKey, TransportAddr, endpoint::{Connection, presets}};
use iroh_mdns_address_lookup::MdnsAddressLookup;
use std::{net::IpAddr, time::{Duration, Instant}};
use tokio::time::{sleep, timeout};

const ALPN: &[u8] = b"mush-spike/dial/0";

async fn endpoint(mode: &str) -> Result<Endpoint> {
    let key = SecretKey::generate();
    let b = match mode {
        // iroh defaults: n0 DNS for the lookup, n0 relays, direct paths
        "n0" => Endpoint::builder(presets::N0),
        // the same, but with no IP path, as behind a strict firewall
        "relay" => Endpoint::builder(presets::N0).clear_ip_transports(),
        // no relay and no n0 service: only mDNS
        "lan" => Endpoint::builder(presets::Minimal).relay_mode(RelayMode::Disabled),
        _ => bail!("the mode is n0, relay or lan"),
    };
    let ep = b.secret_key(key).alpns(vec![ALPN.to_vec()]).bind().await?;
    if mode == "lan" {
        ep.address_lookup()?.add(MdnsAddressLookup::builder().build(ep.id())?);
    }
    Ok(ep)
}

fn kind(a: &TransportAddr) -> String {
    match a {
        TransportAddr::Relay(u) => format!("relay {}", u.host_str().unwrap_or("?")),
        TransportAddr::Ip(s) => match s.ip() {
            IpAddr::V4(i) if i.is_loopback() => "direct IPv4 loopback".into(),
            IpAddr::V4(i) if i.is_private() => "direct IPv4 private".into(),
            IpAddr::V4(_) => "direct IPv4 public".into(),
            IpAddr::V6(_) => "direct IPv6".into(),
        },
        _ => "other".into(),
    }
}

fn selected(c: &Connection) -> Option<(String, bool, Duration)> {
    c.paths().iter().find(|p| p.is_selected()).map(|p| (kind(p.remote_addr()), p.is_ip(), p.rtt()))
}

async fn serve(c: Connection) -> Result<()> {
    while let Ok((mut tx, mut rx)) = c.accept_bi().await {
        let want = u32::from_be_bytes(rx.read_to_end(4).await?.as_slice().try_into()?);
        let block = vec![7u8; 64 * 1024];
        let mut left = want as usize;
        while left > 0 {
            let n = left.min(block.len());
            tx.write_all(&block[..n]).await?;
            left -= n;
        }
        tx.finish()?;
    }
    Ok(())
}

async fn fetch(c: &Connection, bytes: u32) -> Result<Duration> {
    let t = Instant::now();
    let (mut tx, mut rx) = c.open_bi().await?;
    tx.write_all(&bytes.to_be_bytes()).await?;
    tx.finish()?;
    let got = rx.read_to_end(bytes as usize).await?;
    if got.len() != bytes as usize {
        bail!("short answer");
    }
    Ok(t.elapsed())
}

#[tokio::main]
async fn main() -> Result<()> {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let mode = a.get(1).context("mode")?.clone();
    let t = Instant::now();
    let ep = endpoint(&mode).await?;
    if mode != "lan" {
        timeout(Duration::from_secs(20), ep.online()).await.context("no relay in 20 s")?;
    }
    match a[0].as_str() {
        "listen" => {
            println!("ID {}", ep.id());
            eprintln!("ready after {:.1?}", t.elapsed());
            while let Some(i) = ep.accept().await {
                tokio::spawn(async move {
                    if let Ok(c) = i.await {
                        let _ = serve(c).await;
                    }
                });
            }
        }
        "to" => {
            println!("{mode}: ready after {:.1?}", t.elapsed());
            let id: EndpointId = a.get(2).context("id")?.parse()?;
            let t = Instant::now();
            let c = timeout(Duration::from_secs(30), ep.connect(id, ALPN)).await.context("no connection in 30 s")??;
            println!("{mode}: connected after {:.0?}", t.elapsed());
            let mut last = String::new();
            while t.elapsed() < Duration::from_secs(10) {
                if let Some((k, ip, rtt)) = selected(&c) {
                    if k != last {
                        println!("{mode}: path at {:.0?}: {k}, round trip {rtt:.1?}", t.elapsed());
                        last = k;
                    }
                    if ip { break }
                }
                sleep(Duration::from_millis(20)).await;
            }
            let mut s = vec![];
            for _ in 0..10 { s.push(fetch(&c, 1).await?); }
            s.sort();
            println!("{mode}: small request, middle of 10: {:.1?}", s[5]);
            let mib: u32 = a.get(3).map_or(Ok(2), |x| x.parse())?;
            let d = fetch(&c, mib << 20).await?;
            let k = selected(&c).map_or("?".into(), |x| x.0);
            println!("{mode}: {mib} MiB in {d:.1?} = {:.1} MB/s on {k}", (mib << 20) as f64 / d.as_secs_f64() / 1e6);
            c.close(0u32.into(), b"done");
        }
        // How fast is a relay for different sizes, and is a shell usable during a copy?
        "load" => {
            let id: EndpointId = a.get(2).context("id")?.parse()?;
            let c = timeout(Duration::from_secs(30), ep.connect(id, ALPN)).await.context("no connection in 30 s")??;
            for kib in [64u32, 256, 1024] {
                let d = fetch(&c, kib << 10).await?;
                println!("{mode}: {kib} KiB in {d:.2?} = {:.0} kB/s", (kib << 10) as f64 / d.as_secs_f64() / 1e3);
            }
            let c2 = c.clone();
            let copy = tokio::spawn(async move { fetch(&c2, 3 << 20).await });
            sleep(Duration::from_secs(2)).await;
            let mut s = vec![];
            while !copy.is_finished() && s.len() < 20 { s.push(fetch(&c, 1).await?); sleep(Duration::from_millis(200)).await; }
            s.sort();
            println!("{mode}: during a copy, {} small requests: middle {:.0?}, slowest {:.0?}", s.len(), s[s.len() / 2], s[s.len() - 1]);
            println!("{mode}: 3072 KiB copy took {:.1?}", copy.await??);
            // The same copy in pieces of 16 KiB, one piece at a time
            let c2 = c.clone();
            let copy = tokio::spawn(async move {
                let t = Instant::now();
                for _ in 0..96 { fetch(&c2, 16 << 10).await?; }
                anyhow::Ok(t.elapsed())
            });
            let mut s = vec![];
            while !copy.is_finished() { s.push(fetch(&c, 1).await?); sleep(Duration::from_millis(100)).await; }
            s.sort();
            let d = copy.await??;
            println!("{mode}: copy in pieces: {:.0} kB/s; {} small requests: middle {:.0?}, slowest {:.0?}", (96 << 14) as f64 / d.as_secs_f64() / 1e3, s.len(), s[s.len() / 2], s[s.len() - 1]);
            c.close(0u32.into(), b"done");
        }
        _ => bail!("commands: listen, to, load"),
    }
    ep.close().await;
    Ok(())
}
