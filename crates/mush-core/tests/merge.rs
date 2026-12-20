//! Random meshes: the order of the statements must not matter, and an outsider must not matter.
use mush_core::{
    statement::{Place, join},
    sync::{Message, unpack},
    *,
};
use proptest::prelude::*;
use std::collections::BTreeMap;

const DEVICES: usize = 4;

/// Sends one full sync from `a` to `b` through encoded messages. Returns the bytes.
fn sync(a: &mut Store, b: &mut Store) -> usize {
    let mut bytes = 0;
    let mut send = |m: Message| {
        let e = m.encode();
        bytes += e.len();
        Message::decode(&e).unwrap()
    };
    let Message::Top(top) = send(Message::Top(a.top_hash())) else {
        panic!()
    };
    let Message::Parts(parts) = send(b.answer_top(top)) else {
        return bytes;
    };
    let (parts, ids) = a.have(&parts).unwrap();
    let Message::Have { parts, ids } = send(Message::Have { parts, ids }) else {
        panic!()
    };
    let (give, want) = b.compare(&parts, &ids);
    for m in b.pack(&give) {
        let Message::Statements { list, .. } = send(m) else {
            panic!()
        };
        a.insert(unpack(&list));
    }
    let Message::Want(want) = send(Message::Want(want)) else {
        panic!()
    };
    for m in a.pack(&want) {
        let Message::Statements { list, .. } = send(m) else {
            panic!()
        };
        b.insert(unpack(&list));
    }
    bytes
}

#[derive(Clone, Debug)]
struct Step {
    /// The replica on which the signer works. Replicas do not know all statements.
    replica: usize,
    signer: usize,
    action: u8,
    target: usize,
    pick: usize,
    /// Sync this replica with the next one after the step.
    sync: bool,
}

fn step() -> impl Strategy<Value = Step> {
    (
        0..3usize,
        0..=DEVICES,
        0..10u8,
        0..DEVICES,
        0..8usize,
        proptest::bool::weighted(0.3),
    )
        .prop_map(|(replica, signer, action, target, pick, sync)| Step {
            replica,
            signer,
            action,
            target,
            pick,
            sync,
        })
}

struct World {
    root: Secret,
    devices: Vec<Secret>,
    replicas: Vec<Store>,
}

fn seed(n: u8) -> Secret {
    Secret::from_seed(&[n; 32])
}

fn run(steps: &[Step]) -> World {
    let root = seed(255);
    let mut first = Store::new(Statement::genesis(&root, "test").unwrap()).unwrap();
    let devices: Vec<Secret> = (1..=DEVICES as u8).map(seed).collect();
    let add = |d: &Secret| Kind::ControllerAdd {
        key: d.public(),
        name: "d".into(),
        caps: Caps::ALL,
    };
    first.sign(&root, add(&devices[0])).unwrap();
    first.sign(&devices[0], add(&devices[1])).unwrap();
    let mut replicas = vec![first; 3];
    for s in steps {
        let store = &mut replicas[s.replica];
        let by = devices.get(s.signer).unwrap_or(&root);
        let target = devices[s.target].public();
        let invites: Vec<Key> = store.roster().invites.keys().copied().collect();
        let machines: Vec<Key> = store.roster().machines.keys().copied().collect();
        let kind = match s.action {
            0 => Kind::ControllerAdd {
                key: target,
                name: "d".into(),
                caps: Caps::ALL,
            },
            1 => Kind::ControllerAdd {
                key: target,
                name: "d".into(),
                caps: Caps::VIEW.with(Caps::MANAGE),
            },
            2 | 3 => {
                let chain: Vec<Id> = store
                    .statements()
                    .filter(|x| x.signer == target)
                    .map(|x| x.id)
                    .collect();
                Kind::ControllerRemove {
                    key: target,
                    last_good: chain.get(s.pick).copied(),
                }
            }
            4 => Kind::InviteOpen {
                key: seed(100 + s.pick as u8).public(),
                uses: 1 + s.target as u32,
                not_after: 0,
                tags: vec![],
            },
            5 => {
                let (i, m) = (
                    seed(100 + s.pick as u8),
                    seed(200 + s.target as u8 * 8 + s.signer as u8),
                );
                store.insert([join(&i, &m, store.mesh(), "m").unwrap()]);
                continue;
            }
            6 if !invites.is_empty() => Kind::InviteClose {
                key: invites[s.pick % invites.len()],
                joined: machines.iter().take(s.target).copied().collect(),
            },
            7 if !machines.is_empty() => Kind::MachineRemove {
                key: machines[s.pick % machines.len()],
            },
            8 if !machines.is_empty() => Kind::MachineConfirm {
                keys: vec![machines[s.pick % machines.len()]],
            },
            9 => Kind::MeetingNext {
                number: s.pick as u32 * 9,
                check: [s.signer as u8; 32],
            },
            _ => Kind::Setting {
                name: "x".into(),
                value: s.pick.to_string(),
            },
        };
        // A device that this replica does not know is refused. That is correct.
        let _ = store.sign(by, kind);
        if s.sync {
            let other = (s.replica + 1) % 3;
            let mut a = replicas[s.replica].clone();
            sync(&mut a, &mut replicas[other]);
            replicas[s.replica] = a;
        }
    }
    World {
        root,
        devices,
        replicas,
    }
}

fn all(w: &World) -> Vec<Statement> {
    let set: BTreeMap<Id, Statement> = w
        .replicas
        .iter()
        .flat_map(|r| r.statements())
        .map(|s| (s.id, s.clone()))
        .collect();
    set.into_values().collect()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(400))]

    #[test]
    fn each_order_gives_the_same_roster(steps in prop::collection::vec(step(), 0..40), mix in any::<u64>()) {
        let w = run(&steps);
        let mut list = all(&w);
        let mut sorted = Store::new(w.replicas[0].genesis().clone()).unwrap();
        prop_assert_eq!(sorted.insert(list.clone()).1.len(), 0);
        // One statement at a time, in a random order, with more tries for an unknown signer.
        list.sort_by_key(|s| blake3::hash(&[&mix.to_be_bytes()[..], &s.id.0].concat()).as_bytes().to_owned());
        let mut mixed = Store::new(w.replicas[0].genesis().clone()).unwrap();
        for _ in 0..list.len() {
            for s in &list { mixed.insert([s.clone()]); }
            if mixed.top_hash() == sorted.top_hash() { break }
        }
        prop_assert_eq!(mixed.roster(), sorted.roster());
    }

    #[test]
    fn sync_makes_all_replicas_equal(steps in prop::collection::vec(step(), 0..40)) {
        let mut w = run(&steps);
        for _ in 0..4 {
            for i in 0..3 {
                let mut a = w.replicas[i].clone();
                sync(&mut a, &mut w.replicas[(i + 1) % 3]);
                w.replicas[i] = a;
            }
        }
        prop_assert_eq!(w.replicas[0].roster(), w.replicas[1].roster());
        prop_assert_eq!(w.replicas[1].roster(), w.replicas[2].roster());
        prop_assert_eq!(w.replicas[0].top_hash(), w.replicas[2].top_hash());
    }

    /// After a removal by root, new statements of the removed device change nothing at all.
    #[test]
    fn a_removed_device_changes_nothing(
        steps in prop::collection::vec(step(), 0..30),
        victim in 0..DEVICES,
        evil in prop::collection::vec((0..7u8, any::<u64>(), any::<bool>()), 1..8),
    ) {
        let w = run(&steps);
        let mut store = Store::new(w.replicas[0].genesis().clone()).unwrap();
        store.insert(all(&w));
        let thief = &w.devices[victim];
        let last = store.last_of(&thief.public()).cloned();
        store.sign(&w.root, Kind::ControllerRemove { key: thief.public(), last_good: last.as_ref().map(|s| s.id) }).unwrap();
        let before = store.roster().clone();
        prop_assert_eq!(before.caps(&thief.public()), Caps::NONE);
        let (mut seq, mut prev) = last.map_or((0, Id::ZERO), |s| (s.seq + 1, s.id));
        let someone = w.devices[(victim + 1) % DEVICES].public();
        for (action, clock, fork) in evil {
            if fork { (seq, prev) = (0, Id::ZERO) }
            let kind = match action {
                0 => Kind::ControllerAdd { key: seed(77).public(), name: "evil".into(), caps: Caps::ALL },
                1 => Kind::ControllerRemove { key: someone, last_good: None },
                2 => Kind::InviteOpen { key: seed(78).public(), uses: 9, not_after: 0, tags: vec![] },
                3 => Kind::MachineRemove { key: seed(200).public() },
                4 => Kind::ControllerRemove { key: w.root.public(), last_good: None },
                5 => Kind::MeetingNext { number: 31, check: [6; 32] },
                _ => Kind::Setting { name: "x".into(), value: "evil".into() },
            };
            let s = Statement::sign(thief, Place { mesh: store.mesh(), seq, prev, clock }, kind).unwrap();
            (seq, prev) = (seq + 1, s.id);
            store.insert([s]);
        }
        prop_assert_eq!(store.roster(), &before);
    }

    /// Random bytes never cause a panic.
    #[test]
    fn random_bytes_are_safe(b in prop::collection::vec(any::<u8>(), 0..400)) {
        let _ = Statement::parse(&b);
        let _ = Message::decode(&b);
    }
}

/// Section 5.2: the numbers for 100 and 1,000 machines.
#[test]
#[ignore = "slow: run it in release mode"]
fn simulate_large_meshes() {
    for n in [100usize, 1000] {
        let root = Secret::generate();
        let mut owner = Store::new(Statement::genesis(&root, "big").unwrap()).unwrap();
        let laptop = Secret::generate();
        owner
            .sign(
                &root,
                Kind::ControllerAdd {
                    key: laptop.public(),
                    name: "l".into(),
                    caps: Caps::ALL,
                },
            )
            .unwrap();
        let invite = Secret::generate();
        owner
            .sign(
                &laptop,
                Kind::InviteOpen {
                    key: invite.public(),
                    uses: n as u32,
                    not_after: 0,
                    tags: vec![],
                },
            )
            .unwrap();
        let machines: Vec<Secret> = (0..n).map(|_| Secret::generate()).collect();
        let mesh = owner.mesh();
        owner.insert(
            machines
                .iter()
                .map(|m| join(&invite, m, mesh, "machine").unwrap()),
        );
        let labels: Vec<Kind> = machines
            .iter()
            .enumerate()
            .flat_map(|(i, m)| {
                let key = m.public();
                [
                    Kind::MachineConfirm { keys: vec![key] },
                    Kind::MachineLabel {
                        key,
                        name: Some(format!("m{i}")),
                        tags: None,
                    },
                ]
            })
            .collect();
        // Sign the chain directly: one evaluation at the end and not one for each statement.
        let mut place = owner
            .last_of(&laptop.public())
            .map(|s| (s.seq + 1, s.id))
            .unwrap();
        let mut list = vec![];
        for kind in labels {
            let at = Place {
                mesh: owner.mesh(),
                seq: place.0,
                prev: place.1,
                clock: place.0 + 10,
            };
            let s = Statement::sign(&laptop, at, kind).unwrap();
            place = (place.0 + 1, s.id);
            list.push(s);
        }
        let t = std::time::Instant::now();
        owner.insert(list);
        let evaluate = t.elapsed();
        let size: usize = owner.statements().map(|s| s.bytes().len()).sum();
        let mut empty = Store::new(owner.genesis().clone()).unwrap();
        let full = sync(&mut empty, &mut owner);
        assert_eq!(empty.roster(), owner.roster());

        // One machine hears a removal. Each machine has 3 or 4 neighbors, in a random graph.
        let base = owner.clone();
        owner
            .sign(
                &laptop,
                Kind::MachineRemove {
                    key: machines[0].public(),
                },
            )
            .unwrap();
        let one = sync(&mut base.clone(), &mut owner.clone());
        let same = sync(&mut owner.clone(), &mut owner.clone());
        let degree = if n > 100 { 4 } else { 3 };
        let mut links = vec![vec![]; n];
        let pick = |i: usize, j: usize, n: usize| {
            let h = blake3::hash(&[i.to_be_bytes(), j.to_be_bytes()].concat());
            u64::from_be_bytes(*h.as_bytes().first_chunk().unwrap()) as usize % n
        };
        for i in 0..n {
            for j in 0..degree {
                let k = pick(i, j, n);
                if k != i {
                    links[i].push(k);
                    links[k].push(i);
                }
            }
        }
        // Push: each step, each machine that heard it tells its neighbors.
        let mut heard = vec![false; n];
        heard[0] = true;
        let (mut edge, mut steps) = (vec![0], 0);
        while !edge.is_empty() {
            let mut next = vec![];
            for i in edge {
                for &k in &links[i] {
                    if !std::mem::replace(&mut heard[k], true) {
                        next.push(k);
                    }
                }
            }
            steps += usize::from(!next.is_empty());
            edge = next;
        }
        assert!(heard.iter().all(|h| *h), "a group of machines is separate");
        // The same with only the check each minute: one random neighbor, both directions.
        let mut heard = vec![false; n];
        heard[0] = true;
        let mut minutes = 0;
        while heard.contains(&false) {
            minutes += 1;
            for i in 0..n {
                let k = links[i][pick(i, 1000 + minutes, links[i].len())];
                let h = heard[i] || heard[k];
                (heard[i], heard[k]) = (h, h);
            }
        }
        let most = links.iter().map(Vec::len).max().unwrap();
        let average = links.iter().map(Vec::len).sum::<usize>() as f64 / n as f64;
        println!(
            "{n} machines: {} statements, {} KB; evaluation {evaluate:.1?}; first sync {} KB; sync of one change {one} B; \
             check with no change {same} B; connections: average {average:.1}, most {most}; \
             a push reaches all in {steps} steps; the minute check alone needs {minutes} minutes",
            owner.statements().count(),
            size / 1000,
            full / 1000,
        );
    }
}
