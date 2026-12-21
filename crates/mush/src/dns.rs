//! A small DNS responder for the names of the mesh, for example `nas.home.internal`.
//!
//! It listens only on [`ADDRESS`] of this machine. The helper tells the system to send only the
//! name ending of the mesh here. It answers A records from the roster, with the local address
//! of [`crate::names`]. A name outside the ending gets REFUSED: this is not a general resolver.
use mush_core::{Roster, policy};
use mush_net::Node;
use std::net::{Ipv4Addr, SocketAddr};
use tokio::net::UdpSocket;
use tracing::{debug, warn};

/// Outside 127.64.0.0/10, so it is never the address of a machine.
pub const ADDRESS: Ipv4Addr = Ipv4Addr::new(127, 63, 255, 53);
const TTL: u32 = 60;

const A: u16 = 1;
const NOERROR: u8 = 0;
const FORMERR: u8 = 1;
const NXDOMAIN: u8 = 3;
const REFUSED: u8 = 5;

pub async fn run(node: Node) {
    let mut told = false;
    let socket = loop {
        match UdpSocket::bind(SocketAddr::from((ADDRESS, 53))).await {
            Ok(s) => break s,
            // Only a problem when the owner set names on. Try again: the helper can fix it.
            Err(e) if policy::suffix(&node.roster()).is_some() && !told => {
                warn!("no DNS for the names of the mesh: cannot listen on {ADDRESS}:53: {e}");
                told = true;
            }
            Err(_) => {}
        }
        tokio::time::sleep(std::time::Duration::from_secs(60)).await;
    };
    let mut buf = [0u8; 512];
    loop {
        let Ok((n, from)) = socket.recv_from(&mut buf).await else {
            continue;
        };
        if let Some(reply) = answer(&node.roster(), &buf[..n])
            && let Err(e) = socket.send_to(&reply, from).await
        {
            debug!("dns to {from}: {e}");
        }
    }
}

/// The reply to one query, or `None` for a packet that is not a query.
pub fn answer(r: &Roster, q: &[u8]) -> Option<Vec<u8>> {
    if q.len() < 12 || q[2] & 0x80 != 0 {
        return None;
    }
    let reply = |code: u8, question: &[u8], records: &[[u8; 4]]| {
        let mut out = Vec::with_capacity(64);
        out.extend_from_slice(&q[..2]);
        // QR, the opcode and RD of the query, AA. RA = 0.
        out.push(0x80 | (q[2] & 0x79) | 0x04);
        out.push(code);
        let qd = u16::from(!question.is_empty());
        out.extend_from_slice(&qd.to_be_bytes());
        out.extend_from_slice(&(records.len() as u16).to_be_bytes());
        out.extend_from_slice(&[0, 0, 0, 0]);
        out.extend_from_slice(question);
        for ip in records {
            // A pointer to the name in the question, at offset 12.
            out.extend_from_slice(&[0xc0, 12]);
            out.extend_from_slice(&A.to_be_bytes());
            out.extend_from_slice(&1u16.to_be_bytes());
            out.extend_from_slice(&TTL.to_be_bytes());
            out.extend_from_slice(&4u16.to_be_bytes());
            out.extend_from_slice(ip);
        }
        out
    };
    let opcode = (q[2] >> 3) & 0x0f;
    let count = u16::from_be_bytes([q[4], q[5]]);
    if opcode != 0 || count != 1 {
        return Some(reply(FORMERR, &[], &[]));
    }
    // The name: labels up to a zero byte. No pointers in a question.
    let mut i = 12;
    let mut labels = Vec::new();
    loop {
        let len = *q.get(i)? as usize;
        i += 1;
        if len == 0 {
            break;
        }
        if len > 63 {
            return Some(reply(FORMERR, &[], &[]));
        }
        labels.push(String::from_utf8_lossy(q.get(i..i + len)?).to_lowercase());
        i += len;
    }
    let kind = u16::from_be_bytes([*q.get(i)?, *q.get(i + 1)?]);
    let class = u16::from_be_bytes([*q.get(i + 2)?, *q.get(i + 3)?]);
    let question = &q[12..i + 4];
    let name = labels.join(".");
    let Some(suffix) = policy::suffix(r) else {
        return Some(reply(REFUSED, question, &[]));
    };
    if class != 1 || !(name == suffix || name.ends_with(&format!(".{suffix}"))) {
        return Some(reply(REFUSED, question, &[]));
    }
    let Some(key) = policy::machine_of(r, &name) else {
        return Some(reply(NXDOMAIN, question, &[]));
    };
    let ip = policy::local_addresses(r).get(&key).copied();
    match (kind, ip) {
        (A, Some(ip)) => Some(reply(NOERROR, question, &[ip.octets()])),
        // The name exists, with no address of this kind (AAAA and all others).
        _ => Some(reply(NOERROR, question, &[])),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn query(name: &str, kind: u16) -> Vec<u8> {
        let mut q = vec![0x12, 0x34, 0x01, 0x00, 0, 1, 0, 0, 0, 0, 0, 0];
        for l in name.split('.') {
            q.push(l.len() as u8);
            q.extend_from_slice(l.as_bytes());
        }
        q.push(0);
        q.extend_from_slice(&kind.to_be_bytes());
        q.extend_from_slice(&1u16.to_be_bytes());
        q
    }

    #[test]
    fn without_names_all_is_refused() {
        let r = test_roster(None);
        let a = answer(&r, &query("nas.home.internal", A)).unwrap();
        assert_eq!(&a[..2], &[0x12, 0x34]);
        assert_eq!(a[3] & 0x0f, REFUSED);
    }

    #[test]
    fn names_get_their_local_address() {
        let r = test_roster(Some("home.internal"));
        let a = answer(&r, &query("NAS.home.internal", A)).unwrap();
        assert_eq!(a[3] & 0x0f, NOERROR);
        assert_eq!(u16::from_be_bytes([a[6], a[7]]), 1);
        let ip = Ipv4Addr::new(
            a[a.len() - 4],
            a[a.len() - 3],
            a[a.len() - 2],
            a[a.len() - 1],
        );
        assert_eq!(ip.octets()[0], 127);
        let six = answer(&r, &query("nas.home.internal", 28)).unwrap();
        assert_eq!((six[3] & 0x0f, six[7]), (NOERROR, 0));
        let none = answer(&r, &query("tv.home.internal", A)).unwrap();
        assert_eq!(none[3] & 0x0f, NXDOMAIN);
        let other = answer(&r, &query("example.com", A)).unwrap();
        assert_eq!(other[3] & 0x0f, REFUSED);
        // A reply is not a query.
        let mut not = query("nas.home.internal", A);
        not[2] |= 0x80;
        assert!(answer(&r, &not).is_none());
        assert!(answer(&r, &[1, 2, 3]).is_none());
    }

    fn test_roster(names: Option<&str>) -> Roster {
        use mush_core::{Kind, Root, Secret, Statement, Store, statement::join};
        let root = Root::generate().secret();
        let mut store = Store::new(Statement::genesis(&root, "home").unwrap()).unwrap();
        let invite = Secret::generate();
        store
            .sign(
                &root,
                Kind::InviteOpen {
                    key: invite.public(),
                    uses: 1,
                    not_after: u64::MAX,
                    tags: vec![],
                },
            )
            .unwrap();
        let s = join(&invite, &Secret::generate(), store.mesh(), "nas").unwrap();
        store.insert([s]);
        if let Some(n) = names {
            store
                .sign(
                    &root,
                    Kind::Setting {
                        name: "names".into(),
                        value: n.into(),
                    },
                )
                .unwrap();
        }
        store.roster().clone()
    }
}
