//! Each rule of sections 4.4, 4.7 and 5.1 of the architecture, with an attacker where one is possible.
use mush_core::{
    statement::{Invalid, Place, join},
    *,
};

struct Mesh {
    store: Store,
    root: Secret,
    laptop: Secret,
    phone: Secret,
}

/// A mesh with two control devices that have all rights.
fn mesh() -> Mesh {
    let root = Root::generate().secret();
    let mut store = Store::new(Statement::genesis(&root, "home").unwrap()).unwrap();
    let [laptop, phone] = [Secret::generate(), Secret::generate()];
    add(&mut store, &root, &laptop, Caps::ALL);
    add(&mut store, &laptop, &phone, Caps::ALL);
    Mesh {
        store,
        root,
        laptop,
        phone,
    }
}

fn add(store: &mut Store, by: &Secret, device: &Secret, caps: Caps) {
    store
        .sign(
            by,
            Kind::ControllerAdd {
                key: device.public(),
                name: "device".into(),
                caps,
            },
        )
        .unwrap();
}

fn invite(store: &mut Store, by: &Secret, uses: u32) -> Secret {
    let key = Secret::generate();
    let kind = Kind::InviteOpen {
        key: key.public(),
        uses,
        not_after: u64::MAX,
        tags: vec!["lab".into()],
    };
    store.sign(by, kind).unwrap();
    key
}

fn enter(store: &mut Store, invite: &Secret, name: &str) -> Key {
    let machine = Secret::generate();
    let s = join(invite, &machine, store.mesh(), name).unwrap();
    assert_eq!(store.insert([s]).1, []);
    machine.public()
}

fn remove(store: &mut Store, by: &Secret, device: &Secret, last_good: Option<Id>) {
    store
        .sign(
            by,
            Kind::ControllerRemove {
                key: device.public(),
                last_good,
            },
        )
        .unwrap();
}

fn last(store: &Store, device: &Secret) -> Option<Id> {
    store.last_of(&device.public()).map(|s| s.id)
}

fn state(store: &Store, key: &Key) -> Option<MachineState> {
    store.roster().machines.get(key).map(|m| m.state)
}

#[test]
fn a_machine_joins_and_gets_a_name() {
    let Mesh {
        mut store, laptop, ..
    } = mesh();
    let i = invite(&mut store, &laptop, 1);
    let nas = enter(&mut store, &i, "nas");
    assert_eq!(state(&store, &nas), Some(MachineState::New));
    assert_eq!(store.roster().machines[&nas].tags, ["lab"]);
    store
        .sign(&laptop, Kind::MachineConfirm { keys: vec![nas] })
        .unwrap();
    store
        .sign(
            &laptop,
            Kind::MachineLabel {
                key: nas,
                name: Some("box".into()),
                tags: None,
            },
        )
        .unwrap();
    assert_eq!(state(&store, &nas), Some(MachineState::Confirmed));
    assert_eq!(store.roster().find_machine("box"), [nas]);
    // A machine controls nothing.
    assert_eq!(store.roster().caps(&nas), Caps::NONE);
}

#[test]
fn a_machine_key_cannot_sign_for_the_owner() {
    let Mesh {
        mut store, laptop, ..
    } = mesh();
    let i = invite(&mut store, &laptop, 1);
    let machine = Secret::generate();
    store.insert([join(&i, &machine, store.mesh(), "nas").unwrap()]);
    let before = store.roster().clone();
    let kind = Kind::ControllerAdd {
        key: Secret::generate().public(),
        name: "evil".into(),
        caps: Caps::ALL,
    };
    assert_eq!(store.sign(&machine, kind), Err(Refused::UnknownSigner));
    assert_eq!(*store.roster(), before);
}

#[test]
fn an_invite_key_cannot_control() {
    let Mesh {
        mut store, laptop, ..
    } = mesh();
    let i = invite(&mut store, &laptop, 1);
    let evil = Kind::Setting {
        name: "relay".into(),
        value: "evil".into(),
    };
    assert_eq!(store.sign(&i, evil), Err(Refused::UnknownSigner));
}

#[test]
fn too_many_machines_on_one_invite_go_on_hold() {
    let Mesh {
        mut store, laptop, ..
    } = mesh();
    let i = invite(&mut store, &laptop, 1);
    let a = enter(&mut store, &i, "a");
    let b = enter(&mut store, &i, "b");
    assert_eq!(
        (state(&store, &a), state(&store, &b)),
        (Some(MachineState::Hold), Some(MachineState::Hold))
    );
    assert!(!store.roster().is_member(&a));
    store.sign(&laptop, Kind::MachineRemove { key: b }).unwrap();
    assert_eq!(
        (state(&store, &a), state(&store, &b)),
        (Some(MachineState::New), Some(MachineState::Removed))
    );
}

#[test]
fn a_closed_invite_accepts_no_new_machine() {
    let Mesh {
        mut store, laptop, ..
    } = mesh();
    let i = invite(&mut store, &laptop, 5);
    let a = enter(&mut store, &i, "a");
    store
        .sign(
            &laptop,
            Kind::InviteClose {
                key: i.public(),
                joined: vec![a],
            },
        )
        .unwrap();
    let thief = enter(&mut store, &i, "thief");
    assert_eq!(state(&store, &a), Some(MachineState::New));
    assert_eq!(state(&store, &thief), None);
}

#[test]
fn a_removed_machine_never_returns() {
    let Mesh {
        mut store, laptop, ..
    } = mesh();
    let i = invite(&mut store, &laptop, 1);
    let nas = enter(&mut store, &i, "nas");
    store
        .sign(&laptop, Kind::MachineRemove { key: nas })
        .unwrap();
    store
        .sign(&laptop, Kind::MachineConfirm { keys: vec![nas] })
        .unwrap();
    assert_eq!(state(&store, &nas), Some(MachineState::Removed));
}

#[test]
fn a_device_gives_only_rights_that_it_has() {
    let Mesh {
        mut store, root, ..
    } = mesh();
    let [helper, user, evil] = [Secret::generate(), Secret::generate(), Secret::generate()];
    add(&mut store, &root, &helper, Caps::MANAGE.with(Caps::VIEW));
    add(&mut store, &helper, &user, Caps::VIEW);
    add(&mut store, &helper, &evil, Caps::ROOT);
    assert_eq!(store.roster().caps(&user.public()), Caps::VIEW);
    assert_eq!(store.roster().caps(&evil.public()), Caps::NONE);
    // A device with no `manage` gives nothing.
    add(&mut store, &user, &evil, Caps::VIEW);
    assert_eq!(store.roster().caps(&evil.public()), Caps::NONE);
}

#[test]
fn a_removal_keeps_good_work_and_cancels_later_work() {
    let Mesh {
        mut store,
        laptop,
        phone,
        ..
    } = mesh();
    let i = invite(&mut store, &laptop, 2);
    let good = enter(&mut store, &i, "good");
    let last_good = last(&store, &laptop);
    let evil = Secret::generate();
    add(&mut store, &laptop, &evil, Caps::ALL);
    assert_eq!(store.roster().caps(&evil.public()), Caps::ALL);

    remove(&mut store, &phone, &laptop, last_good);
    let r = store.roster();
    assert!(r.controllers[&laptop.public()].removed);
    assert_eq!(r.caps(&laptop.public()), Caps::NONE);
    assert_eq!(r.caps(&evil.public()), Caps::NONE);
    // The phone got its rights from the laptop before that, so it keeps them.
    assert_eq!(r.caps(&phone.public()), Caps::ALL);
    assert!(r.is_member(&good));
}

#[test]
fn a_thief_with_an_old_date_gets_nothing() {
    let Mesh {
        mut store,
        root,
        laptop,
        phone,
        ..
    } = mesh();
    let last_good = last(&store, &laptop);
    remove(&mut store, &root, &laptop, last_good);
    let before = store.roster().clone();
    // The thief continues the real chain, or starts a second one, with a clock of 0 or the maximum.
    let first = store
        .statements()
        .find(|s| s.signer == laptop.public() && s.seq == 0)
        .unwrap()
        .id;
    for (seq, prev, clock) in [
        (1, last_good.unwrap(), 0),
        (1, last_good.unwrap(), u64::MAX),
        (1, first, 1),
        (0, Id::ZERO, 0),
    ] {
        let at = Place {
            mesh: store.mesh(),
            seq,
            prev,
            clock,
        };
        for kind in [
            Kind::ControllerRemove {
                key: phone.public(),
                last_good: None,
            },
            Kind::ControllerAdd {
                key: Secret::generate().public(),
                name: "evil".into(),
                caps: Caps::ALL,
            },
            Kind::ReleaseApprove {
                version: "9.9.9".into(),
                hash: [6; 32],
            },
            Kind::MeetingNext {
                number: u32::MAX,
                check: [6; 32],
            },
        ] {
            store.insert([Statement::sign(&laptop, at, kind).unwrap()]);
        }
    }
    assert_eq!(*store.roster(), before);
}

#[test]
fn two_devices_that_remove_each_other_both_stop_and_root_decides() {
    let Mesh {
        mut store,
        root,
        laptop,
        phone,
    } = mesh();
    let i = invite(&mut store, &phone, 1);
    let nas = enter(&mut store, &i, "nas");
    let good = last(&store, &laptop);
    // The owner removes the stolen laptop with the phone. The thief did not hear it yet.
    let mut thief = store.clone();
    remove(&mut store, &phone, &laptop, good);
    remove(&mut thief, &laptop, &phone, None);
    let evil = Secret::generate();
    add(&mut thief, &laptop, &evil, Caps::ALL);
    store.insert(thief.statements().cloned().collect::<Vec<_>>());

    let r = store.roster();
    for d in [&laptop, &phone, &evil] {
        assert_eq!(r.caps(&d.public()), Caps::NONE);
    }
    assert!(r.controllers[&phone.public()].contested && r.controllers[&laptop.public()].contested);
    // The machine that joined through the phone stays, so the answer of root can reach it.
    assert!(r.is_member(&nas));

    remove(&mut store, &root, &laptop, good);
    let r = store.roster();
    assert_eq!(r.caps(&phone.public()), Caps::ALL);
    assert!(!r.controllers[&phone.public()].removed);
    assert_eq!(
        (r.caps(&laptop.public()), r.caps(&evil.public())),
        (Caps::NONE, Caps::NONE)
    );
}

#[test]
fn root_wins_against_a_later_clock() {
    let Mesh {
        mut store,
        root,
        laptop,
        ..
    } = mesh();
    let set = |value: &str| Kind::Setting {
        name: "relay".into(),
        value: value.into(),
    };
    store.sign(&root, set("by-root")).unwrap();
    store.sign(&laptop, set("by-laptop")).unwrap();
    assert_eq!(store.roster().settings["relay"], "by-root");
}

#[test]
fn only_root_starts_a_new_block_of_meeting_keys() {
    let Mesh {
        mut store,
        root,
        laptop,
        ..
    } = mesh();
    let next = |number| Kind::MeetingNext {
        number,
        check: [number as u8; 32],
    };
    store.sign(&laptop, next(1)).unwrap();
    store.sign(&laptop, next(32)).unwrap();
    assert_eq!(store.roster().meeting, Some((1, [1; 32])));
    store.sign(&root, next(32)).unwrap();
    assert_eq!(store.roster().meeting, Some((32, [32; 32])));
}

#[test]
fn an_unknown_statement_stays_and_can_stop_sessions() {
    let Mesh {
        mut store, laptop, ..
    } = mesh();
    let kind = || Kind::Unknown {
        code: 900,
        data: vec![1, 2, 3],
    };
    let s = store.sign(&laptop, kind()).unwrap();
    assert!(!store.roster().needs_update);
    assert_eq!(Statement::parse(s.bytes()).unwrap().kind, kind());
    let at = Place {
        mesh: store.mesh(),
        seq: s.seq + 1,
        prev: s.id,
        clock: s.clock + 1,
    };
    store.insert([Statement::sign_with(&laptop, at, kind(), true).unwrap()]);
    assert!(store.roster().needs_update);
}

#[test]
fn a_gap_in_a_chain_has_no_effect_until_it_is_full() {
    let Mesh {
        mut store, laptop, ..
    } = mesh();
    let mut full = store.clone();
    let i = invite(&mut full, &laptop, 1);
    let second = full
        .sign(
            &laptop,
            Kind::Setting {
                name: "a".into(),
                value: "b".into(),
            },
        )
        .unwrap();
    store.insert([second]);
    assert!(store.roster().settings.is_empty());
    store.insert(full.statements().cloned().collect::<Vec<_>>());
    assert_eq!(store.roster(), full.roster());
    assert!(store.roster().invites.contains_key(&i.public()));
}

#[test]
fn a_changed_byte_is_refused() {
    let Mesh { store, .. } = mesh();
    let bytes = store.genesis().bytes().to_vec();
    for i in 0..bytes.len() {
        let mut b = bytes.clone();
        b[i] ^= 1;
        assert!(Statement::parse(&b).is_err(), "byte {i}");
    }
    assert_eq!(Statement::parse(&[0; 9000]), Err(Invalid::Size));
    assert!(Statement::parse(&[]).is_err());
    let root = Secret::generate();
    assert_eq!(Statement::genesis(&root, "Not A Name"), Err(Invalid::Name));
}

#[test]
fn a_statement_of_a_different_mesh_is_refused() {
    let [mut a, b] = [mesh(), mesh()];
    let other = b
        .store
        .statements()
        .find(|s| s.signer == b.laptop.public())
        .unwrap()
        .clone();
    assert_eq!(
        a.store.insert([other.clone()]).1,
        [(other.id, Refused::OtherMesh)]
    );
    // An invite proof of one mesh is not good in a different one, also with the same keys.
    let (i, m) = (Secret::generate(), Secret::generate());
    let good = join(&i, &m, a.store.mesh(), "nas").unwrap();
    let Kind::MachineJoin { proof, .. } = good.kind else {
        panic!()
    };
    let at = Place {
        mesh: b.store.mesh(),
        seq: 0,
        prev: Id::ZERO,
        clock: 0,
    };
    let moved = Kind::MachineJoin {
        invite: i.public(),
        proof,
        name: "nas".into(),
    };
    assert_eq!(Statement::sign(&m, at, moved), Err(Invalid::Signature));
}

#[test]
fn the_24_words_give_the_same_keys() {
    let root = Root::generate();
    let words = root.words();
    assert_eq!(words.split(' ').count(), 24);
    let again =
        Root::from_words(&format!("  {}\n", words.to_uppercase().replace(' ', "  "))).unwrap();
    assert_eq!(again.secret().public(), root.secret().public());
    assert_eq!(again.meeting_key(7), root.meeting_key(7));
    assert_ne!(root.meeting_key(7).sign, root.meeting_key(8).sign);
    assert!(Root::from_words("abandon abandon").is_err());
    let key = root.secret().public();
    assert_eq!(key.to_string().parse(), Ok(key));
}
