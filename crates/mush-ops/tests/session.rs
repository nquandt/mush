//! A control device and a helper in one process, with no network.
use mush_core::{Caps, Id, Key, Secret};
use mush_ops::{
    Op, What, Who,
    client::{Session, Worker, worker},
    helper::{Gate, serve},
    worker::Type,
};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt, DuplexStream, duplex, split},
    time::timeout,
};

struct Test {
    machine: Key,
    owner: Key,
    caps: Mutex<Caps>,
    record: Mutex<Vec<String>>,
}

const MESH: Id = Id([7; 32]);

impl Gate for Test {
    fn mesh(&self) -> Id {
        MESH
    }
    fn machine(&self) -> Key {
        self.machine
    }
    fn caps(&self, key: &Key) -> anyhow::Result<Caps> {
        Ok(if *key == self.owner {
            *self.caps.lock().unwrap()
        } else {
            Caps::NONE
        })
    }
    fn default_user(&self) -> Option<String> {
        None
    }
    fn can_change_user(&self) -> bool {
        false
    }
    fn record(&self, _: &Key, op: &Op, result: &str) {
        self.record
            .lock()
            .unwrap()
            .push(format!("{}: {result}", op.summary()));
    }
    fn worker(&self) -> Vec<String> {
        vec![env!("CARGO_BIN_EXE_mush-test-worker").into()]
    }
}

fn gate(owner: &Secret, caps: Caps) -> Arc<Test> {
    Arc::new(Test {
        machine: Secret::generate().public(),
        owner: owner.public(),
        caps: Mutex::new(caps),
        record: Mutex::default(),
    })
}

/// Starts the helper side, and returns the other end and the result.
fn helper(g: &Arc<Test>) -> (DuplexStream, tokio::task::JoinHandle<anyhow::Result<()>>) {
    let (near, far) = duplex(64 * 1024);
    let g = g.clone();
    let task = tokio::spawn(async move {
        let (r, w) = split(far);
        serve(&*g, Box::new(r), Box::new(w)).await
    });
    (near, task)
}

async fn connect(s: DuplexStream, me: &Secret, machine: &Key, op: &Op) -> anyhow::Result<Session> {
    let (r, w) = split(s);
    Session::open(Box::new(r), Box::new(w), me, MESH, machine, op).await
}

async fn open(g: &Arc<Test>, me: &Secret, op: Op) -> anyhow::Result<Session> {
    connect(helper(g).0, me, &g.machine, &op).await
}

fn run(who: Who, script: &str) -> Op {
    let shell: &[&str] = if cfg!(windows) {
        &["cmd.exe", "/d", "/c"]
    } else {
        &["sh", "-c"]
    };
    let command = shell
        .iter()
        .copied()
        .chain([script])
        .map(String::from)
        .collect();
    Op {
        who,
        what: What::Run {
            command,
            dir: None,
            window: None,
            term: None,
        },
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_command_gives_its_output_and_its_code() {
    let me = Secret::generate();
    let g = gate(&me, Caps::USER);
    let script = if cfg!(windows) {
        "echo out& echo err 1>&2& exit 5"
    } else {
        "echo out; echo err >&2; exit 5"
    };
    let s = open(&g, &me, run(Who::Default, script)).await.unwrap();
    let (code, out, err) = s.collect().await.unwrap();
    let text = |b: Vec<u8>| String::from_utf8(b).unwrap().trim().to_owned();
    assert_eq!(
        (code, text(out), text(err)),
        (5, "out".into(), "err".into())
    );
    assert_eq!(g.record.lock().unwrap().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_rights_decide() {
    let me = Secret::generate();
    let other = Secret::generate();
    let g = gate(&me, Caps::NONE);
    let exit = |who| run(who, "exit 0");
    for (key, caps, op) in [
        (&me, Caps::VIEW.with(Caps::MANAGE), exit(Who::Default)),
        (&me, Caps::USER, exit(Who::Root)),
        (&me, Caps::USER, exit(Who::Named("root".into()))),
        (
            &me,
            Caps::USER,
            Op {
                who: Who::Default,
                what: What::Reboot,
            },
        ),
        (&other, Caps::USER, exit(Who::Default)),
    ] {
        *g.caps.lock().unwrap() = caps;
        let e = open(&g, key, op).await.err().unwrap();
        assert!(e.to_string().contains("does not have the right"), "{e:#}");
    }
}

/// `mushd` is between the two ends. It can change each byte, but this must only stop the session.
#[tokio::test(flavor = "multi_thread")]
async fn a_changed_byte_stops_the_session() {
    let me = Secret::generate();
    for position in [10usize, 40, 80, 120, 150] {
        let g = gate(&me, Caps::USER);
        let (far, task) = helper(&g);
        let (near, middle) = duplex(64 * 1024);
        tokio::spawn(async move {
            let ((mut nr, mut nw), (mut fr, mut fw)) = (split(middle), split(far));
            let down = async {
                let _ = tokio::io::copy(&mut fr, &mut nw).await;
                let _ = nw.shutdown().await;
            };
            let up = async {
                let mut at = 0;
                while let Ok(mut b) = nr.read_u8().await {
                    if at == position {
                        b ^= 1;
                    }
                    at += 1;
                    if fw.write_u8(b).await.is_err() {
                        break;
                    }
                }
                let _ = fw.shutdown().await;
            };
            tokio::join!(down, up)
        });
        let op = run(Who::Default, "exit 0");
        let s = timeout(Duration::from_secs(5), connect(near, &me, &g.machine, &op)).await;
        assert!(!matches!(s, Ok(Ok(_))), "byte {position}");
        assert!(g.record.lock().unwrap().is_empty(), "byte {position}");
        task.abort();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_for_a_different_machine_has_no_effect() {
    let me = Secret::generate();
    let g = gate(&me, Caps::USER);
    let (near, task) = helper(&g);
    let wrong = Secret::generate().public();
    assert!(
        connect(near, &me, &wrong, &run(Who::Default, "exit 0"))
            .await
            .is_err()
    );
    assert!(
        task.await
            .unwrap()
            .unwrap_err()
            .to_string()
            .contains("signature")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn files() {
    let me = Secret::generate();
    let g = gate(&me, Caps::USER);
    let dir = std::env::temp_dir().join(format!("mush-session-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let at = |n: &str| dir.join(n).to_string_lossy().into_owned();
    let data: Vec<u8> = (0..700_000u32).flat_map(|i| i.to_le_bytes()).collect();
    std::fs::write(dir.join("a"), &data).unwrap();

    let mut w: Worker = open(&g, &me, worker(Who::Default)).await.unwrap().into();
    w.make_dir(&at("in/side")).await.unwrap();
    let mut seen = 0;
    w.upload(&dir.join("a"), &at("in/side"), |n, _| seen = n)
        .await
        .unwrap();
    assert_eq!(seen, data.len() as u64);
    assert_eq!(std::fs::read(dir.join("in/side/a")).unwrap(), data);
    let list = w.list(&at("in")).await.unwrap();
    assert_eq!(
        (list.len(), list[0].name.as_str(), list[0].kind),
        (1, "side", Type::Folder)
    );
    let to: PathBuf = w
        .download(&at("in/side/a"), &dir.join("b"), |_, _| {})
        .await
        .unwrap();
    assert_eq!(std::fs::read(to).unwrap(), data);
    // An error does not stop the worker.
    assert!(w.stat(&at("nothing")).await.is_err());
    assert!(
        w.upload(&dir.join("a"), &at("nothing/x"), |_, _| {})
            .await
            .is_err()
    );
    w.rename(&at("b"), &at("c")).await.unwrap();
    assert_eq!(w.stat(&at("c")).await.unwrap().size, data.len() as u64);
    assert!(w.remove(&at("in"), false).await.is_err());
    w.remove(&at("in"), true).await.unwrap();
    assert!(!dir.join("in").exists());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_port() {
    let me = Secret::generate();
    let g = gate(&me, Caps::USER);
    let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = server.local_addr().unwrap().port();
    tokio::spawn(async move {
        let (mut s, _) = server.accept().await.unwrap();
        let (mut r, mut w) = s.split();
        tokio::io::copy(&mut r, &mut w).await.unwrap();
        w.shutdown().await.unwrap();
    });
    let w: Worker = open(&g, &me, worker(Who::Default)).await.unwrap().into();
    let (mut near, far) = duplex(1024);
    let f = tokio::spawn(async move { w.forward("127.0.0.1", port, far).await });
    near.write_all(b"hello").await.unwrap();
    near.shutdown().await.unwrap();
    let mut back = String::new();
    near.read_to_string(&mut back).await.unwrap();
    assert_eq!(back, "hello");
    f.await.unwrap().unwrap();
}
