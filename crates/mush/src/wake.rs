//! Wake-on-LAN. Each machine gives its network cards in its presence record. `mush wake nas`
//! asks an awake machine on the same network to send the magic packet.
use anyhow::{Result, bail};
use mush_net::{Node, wire::Lan};
use std::time::Duration;

/// The network cards of this computer with a private IPv4 address. At most 8.
pub fn cards() -> Vec<Lan> {
    let mut out = Vec::new();
    for i in netdev::get_interfaces() {
        if !i.is_up() || i.is_loopback() {
            continue;
        }
        let Some(mac) = i.mac_addr.map(|m| m.octets()) else {
            continue;
        };
        if mac == [0; 6] || mac == [0xff; 6] {
            continue;
        }
        for net in &i.ipv4 {
            let ip = net.addr();
            if ip.is_private() && net.prefix_len() >= 8 {
                out.push(Lan {
                    mac,
                    ip: ip.octets(),
                    prefix: net.prefix_len(),
                });
            }
        }
    }
    out.sort_by_key(|l| (l.ip, l.mac));
    out.dedup();
    out.truncate(8);
    out
}

/// The task of `mushd`: the cards can change, for example on a laptop.
pub async fn run(node: Node) {
    loop {
        let list = tokio::task::spawn_blocking(cards).await.unwrap_or_default();
        node.set_lan(list);
        tokio::time::sleep(Duration::from_secs(600)).await;
    }
}

/// A machine that is awake now, and that shares a network with `target`: the helper of that
/// machine sends the packet. The second value is the card of the target.
pub fn helpers<'a>(
    target: &[Lan],
    others: impl Iterator<Item = (&'a str, &'a [Lan], bool)>,
) -> Vec<(String, Lan)> {
    let mut out = Vec::new();
    for (name, cards, awake) in others {
        if !awake {
            continue;
        }
        if let Some(t) = target.iter().find(|t| cards.iter().any(|c| c.same_net(t))) {
            out.push((name.to_string(), t.clone()));
        }
    }
    out
}

pub fn check_target(name: &str, cards: &[Lan]) -> Result<()> {
    if cards.is_empty() {
        bail!(
            "mush does not know a network card of \"{name}\". The machine must run mush 0.2 or later once, while it is awake"
        );
    }
    Ok(())
}

pub fn mac_text(mac: &[u8; 6]) -> String {
    mac.iter()
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .join(":")
}

pub fn none_near(name: &str) -> anyhow::Error {
    anyhow::anyhow!(
        "no awake machine is on the same network as \"{name}\". A machine on that network must run mush"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lan(ip: [u8; 4], prefix: u8) -> Lan {
        Lan {
            mac: [2, 0, 0, 0, 0, ip[3]],
            ip,
            prefix,
        }
    }

    #[test]
    fn finds_a_helper_on_the_same_network() {
        let nas = vec![lan([192, 168, 1, 20], 24), lan([10, 9, 0, 5], 16)];
        let desk = [lan([192, 168, 1, 30], 24)];
        let far = [lan([192, 168, 2, 30], 24)];
        let office = [lan([10, 9, 200, 7], 16)];
        let list = helpers(
            &nas,
            [
                ("desk", &desk[..], false),
                ("far", &far[..], true),
                ("office", &office[..], true),
            ]
            .into_iter(),
        );
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].0, "office");
        assert_eq!(list[0].1.broadcast(), [10, 9, 255, 255]);
        assert_eq!(nas[0].broadcast(), [192, 168, 1, 255]);
        assert_eq!(mac_text(&nas[0].mac), "02:00:00:00:00:14");
    }
}
