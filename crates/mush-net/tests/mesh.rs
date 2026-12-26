//! Real endpoints on this computer, with no internet.
use iroh::address_lookup::memory::MemoryLookup;
use mush_core::{Caps, Key, Kind, MachineState, Root, Secret, statement::join};
use mush_net::{
    Dir, InviteToken, Meeting, Net, Node, device,
    node::{Tasks, join_mesh},
    now_ms, recover,
};
use std::{path::PathBuf, time::Duration};
use tokio::time::{Instant, sleep};

struct World {
    path: PathBuf,
    lookup: MemoryLookup,
    meeting: Meeting,
    root: Root,
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

impl World {
    fn new(name: &str) -> World {
        let _ = tracing_subscriber::fmt()
            .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
            .try_init();
        let path = std::env::temp_dir().join(format!("mush-test-{name}-{}", std::process::id()));
        let w = World {
            path,
            lookup: MemoryLookup::new(),
            meeting: Meeting::memory(),
            root: Root::generate(),
        };
        recover::init(&w.root, &w.dir("laptop"), "home", "laptop").unwrap();
        w
    }

    fn net(&self) -> Net {
        Net::Test(self.lookup.clone())
    }

    fn dir(&self, name: &str) -> Dir {
        Dir::open(&self.path.join(name)).unwrap()
    }

    async fn open(&self, name: &str) -> Node {
        Node::open(self.dir(name), self.net(), self.meeting.clone())
            .await
            .unwrap()
    }

    async fn start(&self, name: &str) -> (Node, Tasks) {
        let n = self.open(name).await;
        let t = n.start();
        (n, t)
    }

    async fn join(&self, token: &InviteToken, name: &str) -> anyhow::Result<()> {
        join_mesh(&self.dir(name), &self.net(), token, name).await
    }
}

fn invite(by: &Node, uses: u32, members: Vec<Key>) -> InviteToken {
    let key = Secret::generate();
    let kind = Kind::InviteOpen {
        key: key.public(),
        uses,
        not_after: now_ms() + 3_600_000,
        tags: vec![],
    };
    by.sign(kind).unwrap();
    InviteToken {
        mesh: by.roster().mesh,
        seed: *key.seed(),
        members,
    }
}

async fn until(what: &str, seconds: u64, f: impl Fn() -> bool) {
    let end = Instant::now() + Duration::from_secs(seconds);
    while !f() {
        assert!(Instant::now() < end, "not in {seconds} s: {what}");
        sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_life_of_a_mesh() {
    let w = World::new("life");
    let names = ["a", "b", "c", "d", "e"];
    let laptop = w.open("laptop").await;
    let t = laptop.start_accept();
    let token = invite(&laptop, 5, vec![laptop.key()]);

    // Five machines join through the laptop. Then the laptop goes away.
    let mut nodes = vec![];
    for n in names {
        w.join(&token, n).await.unwrap();
        nodes.push(w.start(n).await);
    }
    // A sixth machine is too much for the invite.
    let e = w.join(&token, "f").await.unwrap_err();
    assert!(format!("{e:#}").contains("refused"), "{e:#}");
    let all = |nodes: &[(Node, Tasks)], f: &dyn Fn(&Node) -> bool| nodes.iter().all(|(n, _)| f(n));
    until("all machines know all machines", 30, || {
        all(&nodes, &|n| n.roster().machines.len() == 5)
    })
    .await;
    until("all machines have the meeting key", 30, || {
        all(&nodes, &|n| n.meeting_key().is_some())
    })
    .await;
    until("all machines have news from all", 60, || {
        all(&nodes, &|n| n.heard().len() >= 5)
    })
    .await;
    drop(t);
    laptop.close().await;
    drop(laptop);

    // A short command on the laptop: it reaches some machines, and the statement reaches all.
    let laptop = w.open("laptop").await;
    assert!(laptop.reach(3).await >= 3);
    let a = nodes[0].0.key();
    laptop
        .sign(Kind::MachineLabel {
            key: a,
            name: Some("nas".into()),
            tags: None,
        })
        .unwrap();
    assert!(laptop.share().await >= 3);
    laptop.close().await;
    drop(laptop);
    until("all machines know the new name", 10, || {
        all(&nodes, &|n| n.roster().machines[&a].name == "nas")
    })
    .await;

    // All machines restart at the same time, and get new ports.
    for (n, t) in nodes.drain(..) {
        drop(t);
        n.close().await;
    }
    sleep(Duration::from_millis(300)).await;
    for n in names {
        nodes.push(w.start(n).await);
    }
    until("each machine has a neighbor again", 60, || {
        all(&nodes, &|n| !n.connected().is_empty())
    })
    .await;

    // The owner removes one machine. It cannot connect, and it does not get the new meeting key.
    let laptop = w.open("laptop").await;
    assert!(laptop.reach(3).await >= 1);
    let gone = nodes.pop().unwrap();
    let key = gone.0.key();
    laptop.sign(Kind::MachineRemove { key }).unwrap();
    let next = laptop
        .meeting_keys()
        .into_iter()
        .find(|k| k.number == 1)
        .unwrap();
    laptop
        .sign(Kind::MeetingNext {
            number: 1,
            check: next.check(),
        })
        .unwrap();
    laptop.share().await;
    until("all machines know the removal", 20, || {
        all(&nodes, &|n| {
            n.roster().machines[&key].state == MachineState::Removed
        })
    })
    .await;
    until("all others have meeting key 1", 70, || {
        all(&nodes, &|n| n.meeting_key().is_some_and(|k| k.number == 1))
    })
    .await;
    until("the removed machine is alone", 20, || {
        gone.0.connected().is_empty()
    })
    .await;
    assert_eq!(gone.0.reach(1).await, 0);
    assert!(gone.0.meeting_key().is_none_or(|k| k.number == 0));
    // The old invite does not help it.
    drop(gone.1);
    gone.0.close().await;
    drop(gone.0);
    std::fs::remove_file(w.path.join("e").join("roster")).unwrap();
    let old = InviteToken {
        members: vec![nodes[0].0.key(), nodes[1].0.key()],
        ..token
    };
    assert!(w.join(&old, "e").await.is_err());

    // A new laptop has only the 24 words.
    laptop.close().await;
    let lost = laptop.key();
    drop(laptop);
    until("a machine writes the meeting record", 60, || {
        let Meeting::Memory(m) = &w.meeting else {
            panic!()
        };
        m.lock().unwrap().contains_key(&next.sign)
    })
    .await;
    let root = Root::from_words(&w.root.words()).unwrap();
    let store = recover::find(&root, &w.net(), &w.meeting, &[])
        .await
        .unwrap();
    assert_eq!(store.roster().machines[&a].name, "nas");
    recover::take_control(&root, &w.dir("new"), store, "new", &[lost]).unwrap();
    let new = w.open("new").await;
    assert!(new.reach(3).await >= 3);
    assert!(new.share().await >= 3);
    until("the machines accept the new laptop only", 20, || {
        all(&nodes, &|n| {
            let r = n.roster();
            r.caps(&new.key()) == Caps::ALL
                && r.caps(&lost) == Caps::NONE
                && r.meeting.unwrap().0 == 32
        })
    })
    .await;
    until("the machines have the new meeting key", 70, || {
        all(&nodes, &|n| n.meeting_key().is_some_and(|k| k.number == 32))
    })
    .await;
    // The old laptop cannot connect now.
    let old = w.open("laptop").await;
    assert_eq!(old.reach(1).await, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_second_control_device() {
    let w = World::new("device");
    let laptop = w.open("laptop").await;
    let phone = w.dir("phone");
    let request = device::Request {
        key: phone.key().unwrap().public(),
        name: "phone".into(),
    };
    let request = device::Request::parse(&request.text()).unwrap();
    let codes = std::sync::Mutex::new(vec![]);
    let ask = async |c: &str| {
        codes.lock().unwrap().push(c.to_owned());
        true
    };
    let net = w.net();
    let wait = device::wait_for_owner(&phone, &net, ask);
    let approve = async {
        sleep(Duration::from_millis(500)).await;
        device::approve(&laptop, &request, Caps::VIEW.with(Caps::USER), ask).await
    };
    let (a, b) = tokio::join!(wait, approve);
    a.unwrap();
    b.unwrap();
    let codes = codes.into_inner().unwrap();
    assert_eq!(codes[0], codes[1]);
    let store = phone.roster().unwrap().unwrap();
    assert_eq!(
        store.roster().caps(&request.key),
        Caps::VIEW.with(Caps::USER)
    );
    // It has no `manage`, so it gets only the meeting key in use.
    assert_eq!(phone.meeting().unwrap().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stranger_with_a_copy_of_the_roster_gets_nothing() {
    let w = World::new("stranger");
    let laptop = w.open("laptop").await;
    let _t = laptop.start_accept();
    // The stranger knows the mesh and an old roster, but it has no invite.
    let mut store = laptop.store();
    let dir = w.dir("stranger");
    let me = dir.key().unwrap();
    let false_invite = join(&Secret::generate(), &me, store.mesh(), "stranger").unwrap();
    assert!(store.insert([false_invite]).0.is_empty());
    dir.create_roster(&store).unwrap();
    drop(dir);
    invite(&laptop, 1, vec![]);
    let before = laptop.store().top_hash();
    let stranger = w.open("stranger").await;
    // Its own statements do not help.
    stranger
        .sign(Kind::ControllerAdd {
            key: me.public(),
            name: "x".into(),
            caps: Caps::ALL,
        })
        .unwrap_err();
    assert!(stranger.connect(&laptop.key()).await.is_err());
    assert_eq!(laptop.store().top_hash(), before);
    assert_ne!(stranger.store().top_hash(), before);
}

#[test]
fn a_power_failure_during_a_write() {
    let w = World::new("power");
    let file = w.path.join("laptop").join("roster");
    let before = w.dir("laptop").roster().unwrap().unwrap();
    let bytes = std::fs::read(&file).unwrap();
    std::fs::write(&file, [&bytes[..], &[0, 0, 1, 0, 7, 7]].concat()).unwrap();
    let store = w.dir("laptop").roster().unwrap().unwrap();
    assert_eq!(store.roster(), before.roster());
    assert_eq!(std::fs::read(&file).unwrap(), bytes);
    // Only one process can use the folder.
    let _one = w.dir("laptop");
    assert!(Dir::open(&w.path.join("laptop")).is_err());
}

#[test]
fn the_invite_text_is_short() {
    let t = InviteToken {
        mesh: mush_core::Id([1; 32]),
        seed: [2; 32],
        members: vec![Key([3; 32]), Key([4; 32])],
    };
    assert!(InviteToken::parse(&format!(" {}\n", t.text())).unwrap() == t);
    assert!(t.text().len() < 200, "{}", t.text().len());
    assert!(InviteToken::parse("mush1_xx").is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn only_a_control_device_opens_a_session() {
    let w = World::new("sessions");
    let laptop = w.open("laptop").await;
    let t = laptop.start_accept();
    let token = invite(&laptop, 1, vec![laptop.key()]);
    w.join(&token, "a").await.unwrap();
    let (a, _ta) = w.start("a").await;
    a.set_handler(std::sync::Arc::new(|mut rx, mut tx| {
        Box::pin(async move {
            let mut b = [0; 5];
            rx.read_exact(&mut b).await.unwrap();
            tx.write_all(&b).await.unwrap();
            tx.finish().unwrap();
            let _ = tx.stopped().await;
        })
    }));
    // The dialer reads the folder while the node of the laptop is open.
    let d = mush_net::Dialer::open(&w.path.join("laptop"), &w.net())
        .await
        .unwrap();
    let link = d.connect(&a.key()).await.unwrap();
    let (mut rx, mut tx) = link.stream().await.unwrap();
    tx.write_all(b"hello").await.unwrap();
    let mut back = [0; 5];
    rx.read_exact(&mut back).await.unwrap();
    assert_eq!(&back, b"hello");
    d.close().await;
    // The portal of a machine opens a session to the same machine, for a browser order.
    let link = a.open_session(&a.key()).await.unwrap();
    let (mut rx, mut tx) = link.stream().await.unwrap();
    tx.write_all(b"local").await.unwrap();
    let mut back = [0; 5];
    rx.read_exact(&mut back).await.unwrap();
    assert_eq!(&back, b"local");
    // A machine has no rights for sessions.
    let e = mush_net::Dialer::open(&w.path.join("a"), &w.net())
        .await
        .err()
        .unwrap();
    assert!(e.to_string().contains("right"), "{e:#}");
    drop(t);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_service_by_the_policy() {
    let w = World::new("services");
    let laptop = w.open("laptop").await;
    let _tl = laptop.start_accept();
    let token = invite(&laptop, 2, vec![laptop.key()]);
    w.join(&token, "a").await.unwrap();
    w.join(&token, "b").await.unwrap();
    let (a, _ta) = w.start("a").await;
    let (b, _tb) = w.start("b").await;
    // A program on b: an echo server on a local TCP port.
    let echo = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = echo.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = echo.accept().await {
            tokio::spawn(async move {
                let (mut r, mut w) = s.split();
                let _ = tokio::io::copy(&mut r, &mut w).await;
            });
        }
    });
    assert!(b.offer_service("echo.test", port));
    assert!(
        !b.offer_service("echo.test", port + 1),
        "one program for one name"
    );
    until("b knows a", 20, || b.roster().is_machine(&a.key())).await;
    until("a knows b", 20, || a.roster().is_machine(&b.key())).await;
    // No rule: refused.
    let e = mush_net::fwd::open_service(&a, &b.key(), "echo.test")
        .await
        .err()
        .unwrap();
    assert!(e.to_string().contains("policy"), "{e:#}");
    laptop
        .sign(Kind::Setting {
            name: "allow.echo".into(),
            value: "* * svc:echo.test".into(),
        })
        .unwrap();
    laptop.reach(2).await;
    until("b has the rule", 20, || {
        b.roster().settings.contains_key("allow.echo")
    })
    .await;
    let (mut tx, mut rx) = mush_net::fwd::open_service(&a, &b.key(), "echo.test")
        .await
        .unwrap();
    tx.write_all(b"ping").await.unwrap();
    let mut back = [0; 4];
    rx.read_exact(&mut back).await.unwrap();
    assert_eq!(&back, b"ping");
    // The rule names one service, and a port rule does not open a service.
    let e = mush_net::fwd::open_service(&a, &b.key(), "other.test")
        .await
        .err()
        .unwrap();
    assert!(e.to_string().contains("policy"), "{e:#}");
    // After the program stops its offer, nothing answers.
    b.withdraw_service("echo.test");
    let e = mush_net::fwd::open_service(&a, &b.key(), "echo.test")
        .await
        .err()
        .unwrap();
    assert!(e.to_string().contains("no program"), "{e:#}");
}

/// A network drive keeps many streams open. A removal must stop them at once.
#[tokio::test(flavor = "multi_thread")]
async fn open_streams_stop_when_the_policy_or_the_machine_goes() {
    use mush_net::fwd;
    let w = World::new("streams");
    let laptop = w.open("laptop").await;
    let _tl = laptop.start_accept();
    let token = invite(&laptop, 2, vec![laptop.key()]);
    w.join(&token, "a").await.unwrap();
    w.join(&token, "b").await.unwrap();
    let (a, _ta) = w.start("a").await;
    let (b, _tb) = w.start("b").await;
    // The program on b gets the key of the caller, and sends all bytes back.
    let mut calls = b.offer_private("files.test").unwrap();
    assert!(b.offer_private("files.test").is_none(), "one program");
    let caller = a.key();
    tokio::spawn(async move {
        while let Some(c) = calls.recv().await {
            assert_eq!(c.from, caller);
            let (mine, theirs) = tokio::io::duplex(1024);
            let (r, w) = tokio::io::split(theirs);
            let _ = c.take.send((Box::new(r), Box::new(w)));
            tokio::spawn(async move {
                let (mut r, mut w) = tokio::io::split(mine);
                let _ = tokio::io::copy(&mut r, &mut w).await;
            });
        }
    });
    let rule = |value: &str| {
        laptop
            .sign(Kind::Setting {
                name: "allow.files".into(),
                value: value.into(),
            })
            .unwrap();
    };
    rule("* * svc:files.test");
    laptop.reach(2).await;
    until("both know the rule", 20, || {
        [&a, &b]
            .iter()
            .all(|n| n.roster().settings.contains_key("allow.files"))
    })
    .await;

    // More than the 100 streams that QUIC permits by default.
    let mut open = vec![];
    let to = b.key();
    for i in 0..150 {
        let s = tokio::time::timeout(
            Duration::from_secs(10),
            fwd::open_service(&a, &to, "files.test"),
        );
        let (mut tx, mut rx) = s
            .await
            .unwrap_or_else(|_| panic!("stream {i} waits"))
            .unwrap();
        tx.write_all(b"ping").await.unwrap();
        let mut back = [0; 4];
        rx.read_exact(&mut back).await.unwrap();
        assert_eq!(&back, b"ping");
        open.push((tx, rx));
    }
    // A different change of the roster stops nothing.
    laptop
        .sign(Kind::Setting {
            name: "other".into(),
            value: "1".into(),
        })
        .unwrap();
    laptop.reach(2).await;
    until("b has the change", 20, || {
        b.roster().settings.contains_key("other")
    })
    .await;
    let (tx, rx) = &mut open[0];
    tx.write_all(b"pong").await.unwrap();
    let mut back = [0; 4];
    rx.read_exact(&mut back).await.unwrap();

    let ends = |mut rx: iroh::endpoint::RecvStream| async move {
        let r = tokio::time::timeout(Duration::from_secs(20), rx.read_to_end(9)).await;
        r.expect("the stream stays open")
            .expect_err("a correct end, not a reset")
    };
    // The owner removes the rule: the streams stop, but the machine stays.
    rule("");
    laptop.reach(2).await;
    for (_tx, rx) in open {
        ends(rx).await;
    }
    rule("* * svc:files.test");
    laptop.reach(2).await;
    let end = Instant::now() + Duration::from_secs(20);
    let (_tx, rx) = loop {
        match fwd::open_service(&a, &b.key(), "files.test").await {
            Ok(s) => break s,
            Err(e) => assert!(Instant::now() < end, "{e:#}"),
        }
        sleep(Duration::from_millis(100)).await;
    };
    // The owner removes the machine that has the stream open.
    laptop.sign(Kind::MachineRemove { key: a.key() }).unwrap();
    laptop.reach(2).await;
    ends(rx).await;
    assert!(
        fwd::open_service(&a, &b.key(), "files.test").await.is_err(),
        "a removed machine opens no stream"
    );
}

#[derive(Default)]
struct MemoryBucket(std::sync::Mutex<std::collections::BTreeMap<String, Vec<u8>>>);

impl mush_net::mailbox::Bucket for MemoryBucket {
    async fn list(&self, prefix: &str) -> anyhow::Result<Vec<String>> {
        let m = self.0.lock().unwrap();
        Ok(m.keys()
            .filter(|k| k.starts_with(prefix))
            .cloned()
            .collect())
    }
    async fn get(&self, name: &str) -> anyhow::Result<Vec<u8>> {
        self.0
            .lock()
            .unwrap()
            .get(name)
            .cloned()
            .ok_or(anyhow::anyhow!("no object"))
    }
    async fn put(&self, name: &str, body: Vec<u8>) -> anyhow::Result<()> {
        self.0.lock().unwrap().insert(name.to_string(), body);
        Ok(())
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn two_machines_that_are_never_online_together() {
    use mush_net::mailbox::round;
    let w = World::new("mailbox");
    let bucket = MemoryBucket::default();
    let laptop = w.open("laptop").await;
    let tl = laptop.start_accept();
    let token = invite(&laptop, 2, vec![laptop.key()]);
    w.join(&token, "a").await.unwrap();
    w.join(&token, "b").await.unwrap();
    // b is off. a gets a new setting from the laptop and writes to the mailbox.
    let (a, ta) = w.start("a").await;
    assert!(a.meeting_key().is_some(), "a machine has the meeting key");
    laptop
        .sign(Kind::Setting {
            name: "note".into(),
            value: "from the laptop".into(),
        })
        .unwrap();
    assert!(laptop.reach(1).await >= 1);
    until("a has the setting", 20, || {
        a.roster().settings.contains_key("note")
    })
    .await;
    drop(tl);
    laptop.close().await;
    let r = round(&a, &bucket, false).await.unwrap();
    assert!(r.written > 0 && r.read == 0, "{r:?}");
    // A second round writes nothing new.
    assert_eq!(round(&a, &bucket, false).await.unwrap().written, 0);
    drop(ta);
    a.close().await;
    // The provider sees no statement and no key.
    let all = bucket.0.lock().unwrap().clone();
    for (name, body) in &all {
        assert!(name.starts_with(&mush_net::mailbox::prefix(&a.roster().mesh)));
        assert!(
            !body
                .windows(b"from the laptop".len())
                .any(|x| x == b"from the laptop")
        );
    }
    // Later b starts alone and reads the mailbox.
    let b = w.open("b").await;
    assert!(!b.roster().settings.contains_key("note"));
    let r = round(&b, &bucket, true).await.unwrap();
    assert!(r.new > 0, "{r:?}");
    assert_eq!(
        b.roster().settings.get("note").map(String::as_str),
        Some("from the laptop")
    );
    // A broken object does no harm.
    let name = all.keys().next().unwrap().replace("-", "-0");
    bucket.0.lock().unwrap().insert(name, vec![1, 2, 3]);
    assert_eq!(round(&b, &bucket, true).await.unwrap().new, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn each_machine_knows_the_facts_of_all() {
    use mush_net::facts::Facts;
    let w = World::new("facts");
    let laptop = w.open("laptop").await;
    let t = laptop.start_accept();
    let token = invite(&laptop, 3, vec![laptop.key()]);
    let mut nodes = vec![];
    for n in ["a", "b", "c"] {
        w.join(&token, n).await.unwrap();
        nodes.push(w.start(n).await);
    }
    until("all machines have news from all", 60, || {
        nodes.iter().all(|(n, _)| n.heard().len() >= 3)
    })
    .await;
    drop(t);
    laptop.close().await;
    let sample = |host: &str| Facts {
        mesh: mush_core::Id([0; 32]),
        key: Key([0; 32]),
        number: 0,
        host: host.into(),
        system: "Test OS".into(),
        kernel: "1".into(),
        arch: "x86_64".into(),
        cpu: "cpu".into(),
        cores: 2,
        threads: 4,
        memory: 1 << 30,
        memory_used: 1 << 29,
        swap: 0,
        swap_used: 0,
        disks: vec![],
        boot: 1,
        load: [0.0; 3],
        more: Default::default(),
    };
    for (n, _) in &nodes {
        n.publish_facts(sample(&n.key().short())).unwrap();
    }
    until("all machines have the facts of all", 30, || {
        nodes.iter().all(|(n, _)| n.facts().len() == 3)
    })
    .await;
    let a = nodes[0].0.key();
    assert_eq!(nodes[2].0.facts()[&a].facts.host, a.short());

    // A new record replaces the old one everywhere.
    nodes[0].0.publish_facts(sample("renamed")).unwrap();
    until("all machines have the new record", 30, || {
        nodes
            .iter()
            .all(|(n, _)| n.facts()[&a].facts.host == "renamed")
    })
    .await;

    // A machine that was off gets the records from a neighbor when it starts, and keeps them on disk.
    let (c, tc) = nodes.pop().unwrap();
    drop(tc);
    c.close().await;
    drop(c);
    std::fs::remove_file(w.path.join("c").join("facts")).unwrap();
    nodes[1].0.publish_facts(sample("while c was off")).unwrap();
    let c = w.start("c").await;
    let b = nodes[1].0.key();
    until("the machine that was off has the facts", 60, || {
        c.0.facts()
            .get(&b)
            .is_some_and(|h| h.facts.host == "while c was off")
    })
    .await;
    c.0.close().await;
}

/// `mush ui --lan` and `mushd --lan` stop when one background task ends.
#[tokio::test(flavor = "multi_thread")]
async fn the_work_does_not_end_with_no_relays() {
    let w = World::new("no-relays");
    let (_node, tasks) = w.start("laptop").await;
    let end = tokio::time::timeout(Duration::from_secs(1), tasks.run()).await;
    assert!(end.is_err(), "a background task ended: {end:?}");
}
