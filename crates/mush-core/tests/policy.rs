//! The service policy and the names of level 1, with a roster from real statements.
use mush_core::{policy, statement::join, *};

fn setting(store: &mut Store, by: &Secret, name: &str, value: &str) {
    store
        .sign(
            by,
            Kind::Setting {
                name: name.into(),
                value: value.into(),
            },
        )
        .unwrap();
}

#[test]
fn the_policy_permits_only_what_the_rules_say() {
    let root = Root::generate().secret();
    let mut store = Store::new(Statement::genesis(&root, "home").unwrap()).unwrap();
    let invite = Secret::generate();
    store
        .sign(
            &root,
            Kind::InviteOpen {
                key: invite.public(),
                uses: 10,
                not_after: u64::MAX,
                tags: vec!["desk".into()],
            },
        )
        .unwrap();
    let mut enter = |name: &str| {
        let m = Secret::generate();
        let s = join(&invite, &m, store.mesh(), name).unwrap();
        assert_eq!(store.insert([s]).1, []);
        m.public()
    };
    let (laptop, desk2, nas) = (enter("laptop"), enter("desk2"), enter("nas"));
    // A machine joins with the tags of the invite. Give nas other tags.
    store
        .sign(
            &root,
            Kind::MachineLabel {
                key: nas,
                name: None,
                tags: Some(vec!["store".into()]),
            },
        )
        .unwrap();

    let r = store.roster();
    assert!(
        !policy::allows(r, &laptop, &nas, 443),
        "the default is no access"
    );
    assert_eq!(policy::suffix(r), None);

    setting(&mut store, &root, "allow.web", "tag:desk nas 443,8000-8010");
    setting(&mut store, &root, "allow.bad", "this is wrong");
    setting(&mut store, &root, "names", "Home.Internal.");
    let r = store.roster();
    assert!(policy::allows(r, &laptop, &nas, 443));
    assert!(policy::allows(r, &desk2, &nas, 8005));
    assert!(!policy::allows(r, &laptop, &nas, 22));
    assert!(
        !policy::allows(r, &nas, &laptop, 443),
        "a rule does not permit the reverse"
    );
    assert!(!policy::allows(r, &laptop, &desk2, 443));
    let reach = policy::reachable(r, &laptop);
    assert_eq!(reach.keys().collect::<Vec<_>>(), [&nas]);

    assert_eq!(policy::suffix(r).as_deref(), Some("home.internal"));
    assert_eq!(
        policy::full_name(r, &nas).as_deref(),
        Some("nas.home.internal")
    );
    assert_eq!(policy::machine_of(r, "NAS.home.internal."), Some(nas));
    assert_eq!(policy::machine_of(r, "nas.other.internal"), None);
    assert_eq!(policy::machine_of(r, "xnas.home.internal"), None);

    assert_eq!(policy::portal_name(r, &laptop), None);
    setting(
        &mut store,
        &root,
        "portal.name",
        "mush.example.com tag:desk",
    );
    let r = store.roster();
    let name = Some("mush.example.com".to_string());
    assert_eq!(policy::portal_name(r, &laptop), name);
    assert_eq!(policy::portal_name(r, &desk2), name);
    assert_eq!(
        policy::portal_name(r, &nas),
        None,
        "nas has a different tag"
    );
    assert_eq!(policy::portal_name(r, &root.public()), None);

    let a = policy::local_addresses(r);
    assert_eq!(a.len(), 3);
    let mut ips: Vec<_> = a.values().collect();
    ips.dedup();
    assert_eq!(ips.len(), 3);
    assert!(
        a.values()
            .all(|ip| ip.octets()[0] == 127 && (64..128).contains(&ip.octets()[1]))
    );

    // A removed rule has no effect.
    setting(&mut store, &root, "allow.web", "");
    assert!(!policy::allows(store.roster(), &laptop, &nas, 443));
}
