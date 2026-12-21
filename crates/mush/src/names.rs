//! Level 1 of the names (section 10.1 of the architecture), in `mushd`.
//!
//! Each other machine gets a local address in 127.64.0.0/10. For each port that the policy
//! permits, `mushd` listens on that address and sends each TCP connection through `mush/fwd/1`.
//! The DNS part gives the names of these addresses.
use anyhow::Result;
use mush_core::{Key, Roster, policy};
use mush_net::{Node, fwd};
use std::{
    collections::{BTreeMap, HashMap},
    net::{Ipv4Addr, SocketAddr, SocketAddrV4},
    time::Duration,
};
use tokio::{net::TcpListener, task::JoinHandle, time::sleep};
use tracing::{debug, info, warn};

/// Do not listen on more ports than this for one machine. A wider rule works with `mush forward`.
const MAX_PORTS: usize = 256;

/// What this machine listens on: address → the machine and its port.
pub fn plan(r: &Roster, me: &Key) -> BTreeMap<SocketAddrV4, (Key, u16)> {
    let addresses = policy::local_addresses(r);
    let mut out = BTreeMap::new();
    for (key, ranges) in policy::reachable(r, me) {
        let Some(ip) = addresses.get(&key) else {
            continue;
        };
        let mut ports: Vec<u16> = ranges.iter().flat_map(|(a, b)| *a..=*b).collect();
        ports.sort_unstable();
        ports.dedup();
        if ports.len() > MAX_PORTS {
            debug!(
                "{}: {} ports is too many to listen on",
                key.short(),
                ports.len()
            );
            continue;
        }
        for port in ports {
            out.insert(SocketAddrV4::new(*ip, port), (key, port));
        }
    }
    out
}

/// Keeps the listeners the same as the policy. It runs until `mushd` stops.
pub async fn run(node: Node) -> Result<()> {
    let mut open: HashMap<SocketAddrV4, ((Key, u16), JoinHandle<()>)> = HashMap::new();
    // Tell each failure once, not each minute.
    let mut told: HashMap<SocketAddrV4, String> = HashMap::new();
    loop {
        let wanted = plan(&node.roster(), &node.key());
        open.retain(|addr, (what, task)| {
            let keep = wanted.get(addr) == Some(what) && !task.is_finished();
            if !keep {
                task.abort();
            }
            keep
        });
        for (addr, what) in &wanted {
            if open.contains_key(addr) {
                continue;
            }
            match TcpListener::bind(SocketAddr::V4(*addr)).await {
                Ok(l) => {
                    info!("{addr} goes to port {} of {}", what.1, what.0.short());
                    told.remove(addr);
                    open.insert(*addr, (*what, tokio::spawn(listen(node.clone(), l, *what))));
                }
                Err(e) => {
                    let text = e.to_string();
                    if told.get(addr) != Some(&text) {
                        warn!("cannot listen on {addr}: {text}{}", hint(&e, addr.ip()));
                        told.insert(*addr, text);
                    }
                }
            }
        }
        tokio::select! {
            _ = node.changed() => {}
            _ = sleep(Duration::from_secs(60)) => {}
        }
    }
}

fn hint(e: &std::io::Error, ip: &Ipv4Addr) -> String {
    match e.kind() {
        std::io::ErrorKind::AddrNotAvailable if cfg!(target_os = "macos") => {
            format!(". macOS needs `ifconfig lo0 alias {ip}` from the helper")
        }
        std::io::ErrorKind::PermissionDenied => ". A port below 1024 needs more rights".into(),
        _ => String::new(),
    }
}

async fn listen(node: Node, l: TcpListener, (key, port): (Key, u16)) {
    while let Ok((tcp, from)) = l.accept().await {
        let node = node.clone();
        tokio::spawn(async move {
            let result = async {
                let (send, recv) = fwd::open(&node, &key, port).await?;
                fwd::join(tcp, send, recv).await
            };
            if let Err(e) = result.await {
                debug!("{from} to port {port} of {}: {e:#}", key.short());
            }
        });
    }
}
