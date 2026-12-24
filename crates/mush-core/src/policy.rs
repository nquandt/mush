//! Names and the service policy (level 1 of section 10.1 of the architecture).
//!
//! Both come from signed `setting` statements, so only a controller with `manage` can change them.
//!
//! - `names` = the name ending, for example `home.internal` or `mesh.example.com`.
//!   No value, or an empty value, means no names.
//! - `allow.<label>` = `<from> <to> <ports>`. Each part is `*`, `tag:<tag>` or a machine name.
//!   `<ports>` is `*`, or a list such as `22,80,8000-8100,svc:drover.agent`. An item `svc:<name>`
//!   is a service that a program offers on the local socket of `mushd` (section 10). `*` is all
//!   ports, but no service. An empty value removes the rule.
//! - `portal.name` = `<name> <who>`, for example `mush.example.com tag:desk`. On these machines,
//!   the name goes to the portal of the same machine and not to the public door.
//!
//! The default is no access. A rule permits each program on a `<from>` machine to open TCP
//! connections to the ports of the `<to>` machine. It does not permit the reverse.
use crate::{Key, Roster};
use std::{collections::BTreeMap, net::Ipv4Addr};

pub const NAMES: &str = "names";
pub const ALLOW: &str = "allow.";
pub const PORTAL_NAME: &str = "portal.name";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Who {
    All,
    Tag(String),
    Name(String),
}

impl Who {
    fn parse(text: &str) -> Option<Who> {
        let good = |s: &str| crate::statement::good_name(s);
        match text {
            "*" => Some(Who::All),
            t => match t.strip_prefix("tag:") {
                Some(tag) if good(tag) => Some(Who::Tag(tag.into())),
                Some(_) => None,
                None if good(t) => Some(Who::Name(t.into())),
                None => None,
            },
        }
    }

    fn matches(&self, roster: &Roster, key: &Key) -> bool {
        let Some(m) = roster.machines.get(key).filter(|_| roster.is_machine(key)) else {
            return false;
        };
        match self {
            Who::All => true,
            Who::Tag(t) => m.tags.iter().any(|x| x == t),
            Who::Name(n) => m.name == *n,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rule {
    pub from: Who,
    pub to: Who,
    /// Inclusive ranges.
    pub ports: Vec<(u16, u16)>,
    pub services: Vec<String>,
}

impl Rule {
    pub fn parse(text: &str) -> Result<Rule, String> {
        let parts: Vec<&str> = text.split_whitespace().collect();
        let [from, to, ports] = parts[..] else {
            return Err("write a rule as <from> <to> <ports>, for example tag:desk nas 443".into());
        };
        let who =
            |t: &str| Who::parse(t).ok_or(format!("\"{t}\" is not *, tag:<tag> or a machine name"));
        let (ports, services) = parse_ports(ports)?;
        Ok(Rule {
            from: who(from)?,
            to: who(to)?,
            ports,
            services,
        })
    }

    pub fn has_port(&self, port: u16) -> bool {
        self.ports.iter().any(|(a, b)| (*a..=*b).contains(&port))
    }

    pub fn has_service(&self, name: &str) -> bool {
        self.services.iter().any(|s| s == name)
    }
}

/// A service name: parts of a-z, 0-9 and `-`, with a dot between them, for example `drover.agent`.
pub fn good_service(name: &str) -> bool {
    name.len() <= 100 && name.split('.').all(crate::statement::good_name)
}

type PortsAndServices = (Vec<(u16, u16)>, Vec<String>);

fn parse_ports(text: &str) -> Result<PortsAndServices, String> {
    if text == "*" {
        return Ok((vec![(1, u16::MAX)], Vec::new()));
    }
    let bad = || format!("\"{text}\" is not a list of ports such as 22,80,8000-8100,svc:name");
    let (mut ports, mut services) = (Vec::new(), Vec::new());
    for p in text.split(',') {
        if let Some(s) = p.strip_prefix("svc:") {
            if !good_service(s) {
                return Err(bad());
            }
            services.push(s.to_string());
            continue;
        }
        let (a, b) = p.split_once('-').unwrap_or((p, p));
        let (a, b): (u16, u16) = (a.parse().map_err(|_| bad())?, b.parse().map_err(|_| bad())?);
        if a == 0 || a > b {
            return Err(bad());
        }
        ports.push((a, b));
    }
    Ok((ports, services))
}

/// The rules in the roster. A rule with a wrong value has no effect.
pub fn rules(roster: &Roster) -> Vec<Rule> {
    roster
        .settings
        .iter()
        .filter(|(k, v)| k.starts_with(ALLOW) && !v.is_empty())
        .filter_map(|(_, v)| Rule::parse(v).ok())
        .collect()
}

/// Can `from` open a TCP connection to `port` on `to`?
pub fn allows(roster: &Roster, from: &Key, to: &Key, port: u16) -> bool {
    from != to
        && rules(roster)
            .iter()
            .any(|r| r.has_port(port) && r.from.matches(roster, from) && r.to.matches(roster, to))
}

/// Can `from` open a stream to the service `name` on `to`?
pub fn allows_service(roster: &Roster, from: &Key, to: &Key, name: &str) -> bool {
    from != to
        && rules(roster).iter().any(|r| {
            r.has_service(name) && r.from.matches(roster, from) && r.to.matches(roster, to)
        })
}

/// The ports that `from` can open on each other machine.
pub fn reachable(roster: &Roster, from: &Key) -> BTreeMap<Key, Vec<(u16, u16)>> {
    let mine: Vec<Rule> = rules(roster)
        .into_iter()
        .filter(|r| r.from.matches(roster, from))
        .collect();
    let mut out = BTreeMap::new();
    for key in roster
        .machines
        .keys()
        .filter(|k| *k != from && roster.is_machine(k))
    {
        let ports: Vec<(u16, u16)> = mine
            .iter()
            .filter(|r| r.to.matches(roster, key))
            .flat_map(|r| r.ports.iter().copied())
            .collect();
        if !ports.is_empty() {
            out.insert(*key, ports);
        }
    }
    out
}

/// The name ending, in lower case, if the owner set it on.
pub fn suffix(roster: &Roster) -> Option<String> {
    let s = roster
        .settings
        .get(NAMES)?
        .trim()
        .trim_matches('.')
        .to_lowercase();
    good_suffix(&s).then_some(s)
}

pub fn good_suffix(s: &str) -> bool {
    s.split('.').count() >= 2 && s.split('.').all(crate::statement::good_name)
}

/// The value of `portal.name`: the name in lower case, and the machines that use it.
pub fn parse_portal_name(text: &str) -> Result<(String, Who), String> {
    let parts: Vec<&str> = text.split_whitespace().collect();
    let [name, who] = parts[..] else {
        return Err(
            "write a name and the machines that use it, for example \"mush.example.com tag:desk\""
                .into(),
        );
    };
    let name = name.to_lowercase();
    if name.len() > 253 || !good_suffix(&name) {
        return Err(format!("\"{name}\" is not a name such as mush.example.com"));
    }
    let who = Who::parse(who).ok_or(format!("\"{who}\" is not *, tag:<tag> or a machine name"))?;
    Ok((name, who))
}

/// The public name that goes to the portal of the machine `key` on that machine itself.
pub fn portal_name(roster: &Roster, key: &Key) -> Option<String> {
    let (name, who) = parse_portal_name(roster.settings.get(PORTAL_NAME)?).ok()?;
    who.matches(roster, key).then_some(name)
}

/// The full name of a machine, for example `nas.home.internal`.
pub fn full_name(roster: &Roster, key: &Key) -> Option<String> {
    let suffix = suffix(roster)?;
    let m = roster
        .machines
        .get(key)
        .filter(|_| roster.is_machine(key))?;
    Some(format!("{}.{suffix}", m.name))
}

/// The machine of a full name. Case and a last dot do not matter.
pub fn machine_of(roster: &Roster, name: &str) -> Option<Key> {
    let suffix = suffix(roster)?;
    let name = name.trim_end_matches('.').to_lowercase();
    let short = name.strip_suffix(&suffix)?.strip_suffix('.')?;
    roster
        .machines
        .iter()
        .find(|(k, m)| m.name == short && roster.is_machine(k))
        .map(|(k, _)| *k)
}

/// A local address for each other machine, in 127.64.0.0/10. All machines compute the same
/// addresses from the same roster: each key gets a place from its hash, and the next free
/// place if two keys get the same one.
pub fn local_addresses(roster: &Roster) -> BTreeMap<Key, Ipv4Addr> {
    const SIZE: u32 = 1 << 22;
    let mut keys: Vec<&Key> = roster
        .machines
        .keys()
        .filter(|k| roster.is_machine(k))
        .collect();
    keys.sort();
    let mut used = std::collections::HashSet::new();
    let mut out = BTreeMap::new();
    for k in keys {
        let h = blake3::hash(&k.0);
        let mut n = u32::from_le_bytes(h.as_bytes()[..4].try_into().unwrap_or_default()) % SIZE;
        // .0 and .255 confuse some programs.
        while !used.insert(n) || matches!(n & 0xff, 0 | 255) {
            n = (n + 1) % SIZE;
        }
        let ip = u32::from(Ipv4Addr::new(127, 64, 0, 0)) + n;
        out.insert(*k, Ipv4Addr::from(ip));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules_parse() {
        let r = Rule::parse("tag:desk nas 22,8000-8100").unwrap();
        assert_eq!(r.from, Who::Tag("desk".into()));
        assert_eq!(r.to, Who::Name("nas".into()));
        assert!(r.has_port(22) && r.has_port(8050) && !r.has_port(80));
        assert!(Rule::parse("* * *").unwrap().has_port(65535));
        assert!(!Rule::parse("* * *").unwrap().has_service("drover.agent"));
        let r = Rule::parse("tag:worker tag:worker 22,svc:drover.agent").unwrap();
        assert!(r.has_port(22) && r.has_service("drover.agent") && !r.has_service("drover"));
        assert!(Rule::parse("a b svc:x").unwrap().ports.is_empty());
        for bad in [
            "a b",
            "a b 0",
            "a b 9-3",
            "a b 70000",
            "Tag:x b 1",
            "a b x",
            "tag: b 1",
            "a b svc:",
            "a b svc:A",
            "a b svc:x..y",
            "a b svc:-x",
        ] {
            assert!(Rule::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn portal_names() {
        let ok = parse_portal_name("Mush.example.com  tag:desk").unwrap();
        assert_eq!(ok, ("mush.example.com".into(), Who::Tag("desk".into())));
        for bad in [
            "",
            "mush.example.com",
            "localhost *",
            "mush.example.com * x",
            "mush.example.com tag:",
            "a.b#c *",
            "1.2.3.4\n5.6.7.8 x.y *",
        ] {
            assert!(parse_portal_name(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn suffixes() {
        assert!(good_suffix("home.internal"));
        assert!(good_suffix("mesh.example.com"));
        assert!(!good_suffix("internal"));
        assert!(!good_suffix("a..b"));
        assert!(!good_suffix("A.internal"));
    }
}
