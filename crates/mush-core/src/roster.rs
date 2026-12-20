//! The roster: a pure function of a set of statements.
//!
//! # Two control devices that remove each other
//!
//! A removal also cancels the later statements of the removed device, and one of these can be
//! a removal of the first device. Nothing shows which one was first, because a thief can sign
//! with any date. So the evaluation gives each statement one of three results:
//!
//! - **certain**: it has an effect with each possible answer;
//! - **possible**: it has an effect with at least one answer, for example in such a circle;
//! - **no effect**.
//!
//! A right needs a *certain* statement. A removal needs only a *possible* one. Thus both
//! devices lose their rights, and the root key decides: nothing can cancel a root statement.
//! (This is the "well-founded semantics" of logic programs, found by an alternating fixpoint.)
//!
//! Membership of a machine gives no control, so a *possible* statement is sufficient for it.
//! A thief thus cannot push out the machines that a different device added.
use crate::{
    keys::{Key, MEETING_BLOCK},
    statement::{Caps, Id, Kind, Statement},
};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Controller {
    pub name: String,
    pub caps: Caps,
    pub removed: bool,
    /// Two devices removed each other. Only the root key can decide.
    pub contested: bool,
}

/// A passkey of a browser, with the rights of a controller.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Passkey {
    pub name: String,
    pub public: Vec<u8>,
    pub rp: String,
    pub origins: Vec<String>,
    pub caps: Caps,
    pub removed: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Invite {
    pub by: Key,
    pub uses: u32,
    pub not_after: u64,
    pub tags: Vec<String>,
    pub closed: bool,
    pub joined: BTreeSet<Key>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MachineState {
    /// The owner did not confirm it yet. It is a member.
    New,
    Confirmed,
    /// More machines than the limit used the invite. The owner must decide.
    Hold,
    Removed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Machine {
    pub name: String,
    pub tags: Vec<String>,
    pub invite: Key,
    pub state: MachineState,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Roster {
    pub mesh: Id,
    pub name: String,
    pub root: Key,
    pub controllers: BTreeMap<Key, Controller>,
    /// By the credential ID of the passkey.
    pub passkeys: BTreeMap<Vec<u8>, Passkey>,
    pub invites: BTreeMap<Key, Invite>,
    pub machines: BTreeMap<Key, Machine>,
    pub settings: BTreeMap<String, String>,
    /// The approved versions. The last one is the newest approval.
    pub releases: Vec<(String, [u8; 32])>,
    /// The number and the check value of the meeting key in use.
    pub meeting: Option<(u32, [u8; 32])>,
    /// A critical statement of an unknown kind exists. Do not open sessions before an update.
    pub needs_update: bool,
    /// The highest clock of a statement with an effect.
    pub clock: u64,
}

impl Roster {
    /// The signer of a `PasskeyAdd` must have `manage` and the rights that it gives, now.
    fn add_passkeys(&mut self, adds: &[&Statement], root: Key, removed: &HashSet<Vec<u8>>) {
        for s in adds {
            let Kind::PasskeyAdd {
                id,
                public,
                rp,
                origins,
                name,
                caps,
            } = &s.kind
            else {
                continue;
            };
            if s.signer != root && !self.caps(&s.signer).has(Caps::MANAGE.with(*caps)) {
                continue;
            }
            // The first statement about a credential decides its key and domain.
            let p = self.passkeys.entry(id.clone()).or_insert_with(|| Passkey {
                name: name.clone(),
                public: public.clone(),
                rp: rp.clone(),
                origins: origins.clone(),
                caps: Caps::NONE,
                removed: false,
            });
            if p.public == *public && p.rp == *rp {
                p.name.clone_from(name);
                p.caps = p.caps.with(*caps);
            }
        }
        for (id, p) in &mut self.passkeys {
            p.removed = removed.contains(id);
        }
    }

    /// The rights of a passkey now.
    pub fn passkey_caps(&self, id: &[u8]) -> Caps {
        match self.passkeys.get(id) {
            Some(p) if !p.removed => p.caps,
            _ => Caps::NONE,
        }
    }

    /// The rights that a control device has now. Root has all rights, but it is not in this list.
    pub fn caps(&self, key: &Key) -> Caps {
        match self.controllers.get(key) {
            Some(c) if !c.removed => c.caps,
            _ => Caps::NONE,
        }
    }

    pub fn is_machine(&self, key: &Key) -> bool {
        self.machines
            .get(key)
            .is_some_and(|m| matches!(m.state, MachineState::New | MachineState::Confirmed))
    }

    /// Can this key sync the roster?
    pub fn is_member(&self, key: &Key) -> bool {
        self.is_machine(key) || self.caps(key) != Caps::NONE
    }

    /// Finds machines by name, or by the first 8 or more characters of the key.
    pub fn find_machine(&self, text: &str) -> Vec<Key> {
        self.machines
            .iter()
            .filter(|(k, m)| {
                m.state != MachineState::Removed
                    && (m.name == text || text.len() >= 8 && k.to_string().starts_with(text))
            })
            .map(|(k, _)| *k)
            .collect()
    }

    /// Evaluates a set that contains the genesis of this mesh.
    pub(crate) fn evaluate(genesis: &Statement, all: &BTreeMap<Id, Statement>) -> Roster {
        let set = Set::new(genesis, all);
        let (certain, possible) = set.solve();
        set.build(genesis, &certain, &possible)
    }
}

/// One removal of a control device.
struct Removal {
    id: Id,
    by_root: bool,
    /// The statements of the device that stay good.
    keeps: HashSet<Id>,
}

struct Set<'a> {
    root: Key,
    /// Statements with a complete chain, in a fixed order.
    list: Vec<&'a Statement>,
    removals: HashMap<Key, Vec<Removal>>,
}

impl<'a> Set<'a> {
    fn new(genesis: &Statement, all: &'a BTreeMap<Id, Statement>) -> Self {
        let root = genesis.signer;
        let mut list: Vec<&Statement> = all.values().collect();
        list.sort_by_key(|s| (s.seq, s.id));
        // A statement waits until all earlier statements of its signer are here.
        let mut complete: HashSet<Id> = HashSet::new();
        list.retain(|s| {
            let ok = if s.seq == 0 {
                s.prev == Id::ZERO && (s.signer != root || s.id == genesis.id)
            } else {
                complete.contains(&s.prev) && {
                    let before = &all[&s.prev];
                    before.signer == s.signer && before.seq + 1 == s.seq
                }
            };
            if ok {
                complete.insert(s.id);
            }
            ok
        });
        let mut removals: HashMap<Key, Vec<Removal>> = HashMap::new();
        for s in &list {
            if let Kind::ControllerRemove { key, last_good } = &s.kind {
                let mut keeps = HashSet::new();
                let mut at = last_good.filter(|id| complete.contains(id) && all[id].signer == *key);
                while let Some(id) = at {
                    keeps.insert(id);
                    at = (all[&id].seq > 0).then(|| all[&id].prev);
                }
                let removal = Removal {
                    id: s.id,
                    by_root: s.signer == root,
                    keeps,
                };
                removals.entry(*key).or_default().push(removal);
            }
        }
        // A removal by root replaces all other removals of the same key.
        for list in removals.values_mut() {
            if list.iter().any(|r| r.by_root) {
                list.retain(|r| r.by_root);
            }
        }
        Set {
            root,
            list,
            removals,
        }
    }

    /// The statements with an effect, if exactly the removals in `active` cancel statements.
    fn effective(&self, active: &HashSet<Id>) -> HashSet<Id> {
        let cancelled = |s: &Statement| {
            self.removals.get(&s.signer).is_some_and(|list| {
                list.iter()
                    .any(|r| (r.by_root || active.contains(&r.id)) && !r.keeps.contains(&s.id))
            })
        };
        let open: Vec<_> = self
            .list
            .iter()
            .filter(|s| s.signer == self.root || !cancelled(s))
            .collect();
        let mut caps: HashMap<Key, Caps> = HashMap::from([(self.root, Caps::ALL)]);
        let mut out = HashSet::new();
        // A device can give only rights that it has.
        loop {
            let before = out.len();
            for s in &open {
                if let Kind::ControllerAdd {
                    key, caps: given, ..
                } = &s.kind
                    && !out.contains(&s.id)
                    && *key != self.root
                    && caps
                        .get(&s.signer)
                        .is_some_and(|c| c.has(Caps::MANAGE.with(*given)))
                {
                    let c = caps.entry(*key).or_default();
                    *c = c.with(*given);
                    out.insert(s.id);
                }
            }
            if out.len() == before {
                break;
            }
        }
        for s in &open {
            let ok = match &s.kind {
                Kind::ControllerAdd { .. } => continue,
                Kind::Genesis { .. } => s.signer == self.root && s.seq == 0,
                Kind::MachineJoin { .. } => s.seq == 0,
                _ => caps.get(&s.signer).is_some_and(|c| c.has(Caps::MANAGE)),
            };
            if ok {
                out.insert(s.id);
            }
        }
        out
    }

    /// The certain statements, and the possible statements.
    fn solve(&self) -> (HashSet<Id>, HashSet<Id>) {
        let mut certain = HashSet::new();
        loop {
            let possible = self.effective(&certain);
            let next = self.effective(&possible);
            if next == certain {
                return (certain, possible);
            }
            certain = next;
        }
    }

    fn build(&self, genesis: &Statement, certain: &HashSet<Id>, possible: &HashSet<Id>) -> Roster {
        let name = match &genesis.kind {
            Kind::Genesis { name, .. } => name.clone(),
            _ => String::new(),
        };
        let mut r = Roster {
            mesh: genesis.id,
            name,
            root: self.root,
            controllers: BTreeMap::new(),
            passkeys: BTreeMap::new(),
            invites: BTreeMap::new(),
            machines: BTreeMap::new(),
            settings: BTreeMap::new(),
            releases: Vec::new(),
            meeting: None,
            needs_update: false,
            clock: 0,
        };
        // The last value wins: root, then the clock, then the signer, then the hash.
        let mut order: Vec<_> = self
            .list
            .iter()
            .filter(|s| possible.contains(&s.id))
            .collect();
        order.sort_by_key(|s| (s.signer == self.root, s.clock, s.signer, s.id));

        let mut confirmed = HashSet::new();
        let mut removed = HashSet::new();
        let mut closed: HashMap<Key, BTreeSet<Key>> = HashMap::new();
        let mut meeting = Vec::new();
        let mut passkeys_removed = HashSet::new();
        let mut passkey_adds = Vec::new();
        // Only root can start a new block of meeting keys.
        let mut block = 0;
        for s in &order {
            let sure = certain.contains(&s.id);
            r.clock = r.clock.max(s.clock);
            match &s.kind {
                Kind::ControllerAdd { key, name, caps } => {
                    let c = r.controllers.entry(*key).or_insert_with(|| Controller {
                        name: name.clone(),
                        caps: Caps::NONE,
                        removed: false,
                        contested: false,
                    });
                    c.name.clone_from(name);
                    if sure {
                        c.caps = c.caps.with(*caps);
                    }
                }
                Kind::InviteOpen {
                    key,
                    uses,
                    not_after,
                    tags,
                } => {
                    // The first statement about an invite key decides.
                    r.invites.entry(*key).or_insert_with(|| Invite {
                        by: s.signer,
                        uses: *uses,
                        not_after: *not_after,
                        tags: tags.clone(),
                        closed: false,
                        joined: BTreeSet::new(),
                    });
                }
                Kind::InviteClose { key, joined } => {
                    // Two closes: a machine stays only if both name it.
                    let joined: BTreeSet<Key> = joined.iter().copied().collect();
                    closed
                        .entry(*key)
                        .and_modify(|j| j.retain(|k| joined.contains(k)))
                        .or_insert(joined);
                }
                Kind::MachineConfirm { keys } => confirmed.extend(keys.iter().copied()),
                Kind::MachineRemove { key } => {
                    removed.insert(*key);
                }
                Kind::Setting { name, value } if sure => {
                    r.settings.insert(name.clone(), value.clone());
                }
                Kind::ReleaseApprove { version, hash } if sure => {
                    r.releases.retain(|(v, h)| (v, h) != (version, hash));
                    r.releases.push((version.clone(), *hash));
                }
                Kind::MeetingNext { number, check } if sure => {
                    if s.signer == self.root {
                        block = block.max(number / MEETING_BLOCK);
                    }
                    meeting.push((*number, *check));
                }
                // The signer must have `manage` and the rights that it gives, as for a controller.
                Kind::PasskeyAdd { .. } if sure => passkey_adds.push(**s),
                // A removal needs only a possible statement, as for a controller.
                Kind::PasskeyRemove { id } => {
                    passkeys_removed.insert(id.clone());
                }
                Kind::Unknown { .. } if sure && s.critical => r.needs_update = true,
                _ => {}
            }
        }
        r.add_passkeys(&passkey_adds, self.root, &passkeys_removed);
        // For equal numbers, `max_by_key` selects the last one: the same order as for other values.
        r.meeting = meeting
            .into_iter()
            .filter(|(n, _)| n / MEETING_BLOCK <= block)
            .max_by_key(|(n, _)| *n);

        for (key, list) in &self.removals {
            if let Some(c) = r.controllers.get_mut(key) {
                let hit = |set: &HashSet<Id>| list.iter().any(|r| set.contains(&r.id));
                c.removed = hit(possible);
                c.contested = c.removed && !hit(certain);
            }
        }

        for s in &order {
            if let Kind::MachineJoin { invite, name, .. } = &s.kind {
                let machine = s.signer;
                let invited = r.invites.contains_key(invite)
                    && closed.get(invite).is_none_or(|j| j.contains(&machine));
                if r.machines.contains_key(&machine) || !(invited || confirmed.contains(&machine)) {
                    continue;
                }
                let state = if removed.contains(&machine) {
                    MachineState::Removed
                } else if confirmed.contains(&machine) {
                    MachineState::Confirmed
                } else {
                    MachineState::New
                };
                let mut tags = Vec::new();
                if let Some(i) = r.invites.get_mut(invite) {
                    i.joined.insert(machine);
                    tags.clone_from(&i.tags);
                }
                r.machines.insert(
                    machine,
                    Machine {
                        name: name.clone(),
                        tags,
                        invite: *invite,
                        state,
                    },
                );
            }
        }
        for (key, invite) in &mut r.invites {
            invite.closed = closed.contains_key(key);
            let active = |k: &&Key| r.machines[*k].state != MachineState::Removed;
            if invite.joined.iter().filter(active).count() > invite.uses as usize {
                for k in &invite.joined {
                    if let Some(m) = r.machines.get_mut(k)
                        && m.state == MachineState::New
                    {
                        m.state = MachineState::Hold;
                    }
                }
            }
        }
        for s in &order {
            if let Kind::MachineLabel { key, name, tags } = &s.kind
                && let Some(m) = r.machines.get_mut(key)
            {
                if let Some(name) = name {
                    m.name.clone_from(name);
                }
                if let Some(tags) = tags {
                    m.tags.clone_from(tags);
                }
            }
        }
        r
    }
}
