//! The service socket of `mushd` (section 10 of the architecture). Other programs on this
//! machine, for example a future Drover agent, use it to:
//!
//! - read the roster, and wait for changes;
//! - offer a service by name;
//! - open a stream to a service, or to a port, on a different machine.
//!
//! The socket is a Unix socket for root and the group of `mushd`, or a named pipe on Windows for
//! SYSTEM, administrators and services. Each request is one line of JSON, and each answer is one
//! line of JSON with `ok`. Requests:
//!
//! - `{"op":"roster"}`: the mesh and its machines.
//! - `{"op":"watch"}`: the roster now, then again after each change. The connection stays open.
//! - `{"op":"offer","service":"drover.agent","port":9000}`: streams to the service go to the
//!   local TCP port. The offer ends when the connection closes.
//! - The same without `port` is a private offer. For each stream, `mushd` writes a line with
//!   `call`, and the key and the name of the calling machine. The program then makes a new
//!   connection and sends `{"op":"accept","call":"..."}`. After the answer, that connection
//!   carries the bytes. No other program can connect to the service.
//! - `{"op":"open","machine":"lin1","service":"drover.agent"}`, or with `"port":22` in place of
//!   `service`: after the answer, the connection carries the bytes of the stream. When the other
//!   side closes the stream, `mushd` closes the connection.
//!
//! The signed policy of the mesh decides which machine can open which service:
//! `mush set allow.agents "tag:worker tag:worker svc:drover.agent"`.
use crate::{Place, sessions::ipc};
use anyhow::{Context, Result, bail};
use mush_core::{Key, MachineState, policy};
use mush_net::{Node, fwd::Call};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::Path,
    sync::{Arc, Mutex},
};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tracing::{debug, warn};

/// The path of the socket of the `mushd` that uses the folder `dir`.
pub fn path(dir: &Path, key: &Key) -> String {
    let installed = crate::install::layout().machine == dir;
    #[cfg(unix)]
    {
        let _ = key;
        if installed {
            // The helper makes this folder for `mushd` (`sessions::svc_folder`).
            let helper = crate::install::layout().socket;
            return Path::new(&helper)
                .with_file_name("svc")
                .join("svc.sock")
                .display()
                .to_string();
        }
        dir.join("svc.sock").display().to_string()
    }
    #[cfg(windows)]
    {
        let _ = dir;
        if installed {
            return r"\\.\pipe\mush-svc".into();
        }
        format!(r"\\.\pipe\mush-svc-{}", &key.to_string()[..12])
    }
}

#[derive(Deserialize)]
struct Request {
    op: String,
    #[serde(default)]
    service: Option<String>,
    #[serde(default)]
    port: Option<u16>,
    #[serde(default)]
    machine: Option<String>,
    #[serde(default)]
    call: Option<String>,
}

/// The streams that wait for an `accept`, by a random ID that only the offering program gets.
type Calls = Arc<Mutex<HashMap<String, (String, Call)>>>;

#[derive(Serialize)]
struct MachineInfo {
    key: String,
    name: String,
    tags: Vec<String>,
    state: &'static str,
    this: bool,
}

/// Serves the socket until `mushd` stops.
pub async fn serve(node: Node, dir: std::path::PathBuf) {
    let path = path(&dir, &node.key());
    debug!("service socket: {path}");
    // The helper makes the folder of the socket. After a start or an update, mushd can be
    // first: then it tries again.
    let mut tries = 0u32;
    let calls = Calls::default();
    loop {
        let (n, calls) = (node.clone(), calls.clone());
        let r = ipc::listen(&path, &dir, move |r, w| {
            let (node, calls) = (n.clone(), calls.clone());
            tokio::spawn(async move {
                if let Err(e) = client(node, calls, r, w).await {
                    debug!("service socket: {e:#}");
                }
            });
        })
        .await;
        let Err(e) = r else { return };
        if tries == 0 {
            warn!("no service socket yet: {e:#}. mushd tries again");
        } else {
            debug!("no service socket: {e:#}");
        }
        tries += 1;
        let wait = if tries < 12 { 5 } else { 60 };
        tokio::time::sleep(std::time::Duration::from_secs(wait)).await;
    }
}

type Reader = Box<dyn AsyncRead + Send + Unpin>;
type Writer = Box<dyn AsyncWrite + Send + Unpin>;

async fn send(w: &mut Writer, v: &Value) -> Result<()> {
    let mut line = serde_json::to_vec(v)?;
    line.push(b'\n');
    w.write_all(&line).await?;
    w.flush().await?;
    Ok(())
}

fn fail(e: impl std::fmt::Display) -> Value {
    json!({"ok": false, "error": e.to_string()})
}

async fn client(node: Node, calls: Calls, r: Reader, mut w: Writer) -> Result<()> {
    let mut r = BufReader::new(r);
    let mut line = String::new();
    loop {
        line.clear();
        if r.read_line(&mut line).await? == 0 {
            return Ok(());
        }
        let req: Request = match serde_json::from_str(&line) {
            Ok(q) => q,
            Err(e) => {
                send(&mut w, &fail(format!("bad request: {e}"))).await?;
                continue;
            }
        };
        match req.op.as_str() {
            "roster" => send(&mut w, &roster(&node)).await?,
            "watch" => loop {
                let changed = node.changed();
                send(&mut w, &roster(&node)).await?;
                changed.await;
            },
            "offer" if req.port.is_none() => {
                return offer_private(&node, &calls, req, r, w).await;
            }
            "offer" => return offer(&node, req, r, w).await,
            "accept" => return accept(&node, &calls, req, r, w).await,
            "open" => return open(&node, req, r, w).await,
            op => send(&mut w, &fail(format!("unknown op {op:?}"))).await?,
        }
    }
}

fn roster(node: &Node) -> Value {
    let r = node.roster();
    let me = node.key();
    let machines: Vec<MachineInfo> = r
        .machines
        .iter()
        .filter(|(k, _)| r.is_machine(k))
        .map(|(k, m)| MachineInfo {
            key: k.to_string(),
            name: m.name.clone(),
            tags: m.tags.clone(),
            state: match m.state {
                MachineState::New => "new",
                MachineState::Confirmed => "ok",
                MachineState::Hold => "hold",
                MachineState::Removed => "removed",
            },
            this: *k == me,
        })
        .collect();
    json!({
        "ok": true,
        "mesh": r.name,
        "this": me.to_string(),
        "machines": machines,
        "services": node.services(),
    })
}

async fn offer(node: &Node, req: Request, mut r: BufReader<Reader>, mut w: Writer) -> Result<()> {
    let (Some(name), Some(port)) = (req.service, req.port) else {
        return send(&mut w, &fail("an offer needs service and port")).await;
    };
    if !policy::good_service(&name) {
        return send(
            &mut w,
            &fail(format!("{name:?} is not a name such as drover.agent")),
        )
        .await;
    }
    if port == 0 || !node.offer_service(&name, port) {
        return send(&mut w, &fail(format!("a different program offers {name}"))).await;
    }
    debug!("a program offers {name} on port {port}");
    let result = async {
        send(&mut w, &json!({"ok": true})).await?;
        // The offer stays until the program closes the connection.
        let mut rest = Vec::new();
        tokio::io::AsyncReadExt::read_to_end(&mut r, &mut rest).await?;
        anyhow::Ok(())
    }
    .await;
    node.withdraw_service(&name);
    debug!("{name} is not offered now");
    result
}

/// Tells the program about each stream to its service, until the program closes the connection.
async fn offer_private(
    node: &Node,
    calls: &Calls,
    req: Request,
    mut r: BufReader<Reader>,
    mut w: Writer,
) -> Result<()> {
    let Some(name) = req.service else {
        return send(&mut w, &fail("an offer needs service")).await;
    };
    if !policy::good_service(&name) {
        let e = format!("{name:?} is not a name such as drover.agent");
        return send(&mut w, &fail(e)).await;
    }
    let Some(mut new) = node.offer_private(&name) else {
        return send(&mut w, &fail(format!("a different program offers {name}"))).await;
    };
    debug!("a program offers {name} and takes each stream itself");
    let tell = async {
        send(&mut w, &json!({"ok": true})).await?;
        while let Some(c) = new.recv().await {
            let id: String = mush_core::keys::random::<16>()
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            let line = json!({
                "ok": true,
                "call": id,
                "service": name,
                "machine": c.from.to_string(),
                "name": machine_name(node, &c.from),
            });
            {
                let mut all = calls.lock().unwrap_or_else(|e| e.into_inner());
                // `mushd` does not wait for these streams any more.
                all.retain(|_, (_, c)| !c.take.is_closed());
                all.insert(id, (name.clone(), c));
            }
            send(&mut w, &line).await?;
        }
        anyhow::Ok(())
    };
    let mut rest = Vec::new();
    let result = tokio::select! {
        r = tell => r,
        r = tokio::io::AsyncReadExt::read_to_end(&mut r, &mut rest) => {
            r.map(|_| ()).map_err(Into::into)
        }
    };
    node.withdraw_service(&name);
    calls
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .retain(|_, (n, _)| *n != name);
    debug!("{name} is not offered now");
    result
}

fn machine_name(node: &Node, key: &Key) -> Option<String> {
    node.roster().machines.get(key).map(|m| m.name.clone())
}

/// The program takes one stream of its private offer. The stream then uses this connection.
async fn accept(
    node: &Node,
    calls: &Calls,
    req: Request,
    r: BufReader<Reader>,
    mut w: Writer,
) -> Result<()> {
    let found = req.call.and_then(|id| {
        let mut all = calls.lock().unwrap_or_else(|e| e.into_inner());
        all.remove(&id)
    });
    let Some((service, call)) = found.filter(|(_, c)| !c.take.is_closed()) else {
        return send(&mut w, &fail("no stream waits with this call")).await;
    };
    let caller = json!({
        "ok": true,
        "service": service,
        "machine": call.from.to_string(),
        "name": machine_name(node, &call.from),
    });
    send(&mut w, &caller).await?;
    // The reader can have bytes after the request line already.
    let _ = call.take.send((Box::new(r), w));
    Ok(())
}

/// The machine with this name or this full key.
fn machine(node: &Node, text: &str) -> Result<Key> {
    let r = node.roster();
    if let Ok(k) = text.parse::<Key>()
        && r.is_machine(&k)
    {
        return Ok(k);
    }
    r.machines
        .iter()
        .find(|(k, m)| m.name == text && r.is_machine(k))
        .map(|(k, _)| *k)
        .with_context(|| format!("no machine has the name {text}"))
}

async fn open(node: &Node, req: Request, r: BufReader<Reader>, mut w: Writer) -> Result<()> {
    let to = match req.machine.as_deref().map(|m| machine(node, m)) {
        Some(Ok(k)) => k,
        Some(Err(e)) => return send(&mut w, &fail(format!("{e:#}"))).await,
        None => return send(&mut w, &fail("open needs machine")).await,
    };
    let stream = match (&req.service, req.port) {
        (Some(s), None) => mush_net::fwd::open_service(node, &to, s).await,
        (None, Some(p)) if p > 0 => mush_net::fwd::open(node, &to, p).await,
        _ => return send(&mut w, &fail("open needs service or port")).await,
    };
    let (mut send_q, mut recv_q) = match stream {
        Ok(s) => s,
        Err(e) => return send(&mut w, &fail(format!("{e:#}"))).await,
    };
    send(&mut w, &json!({"ok": true})).await?;
    // The reader can have bytes after the request line already: copy from it, not from its inner part.
    let mut r = r;
    let up = async {
        tokio::io::copy(&mut r, &mut send_q).await?;
        send_q.finish()?;
        anyhow::Ok(())
    };
    let down = async {
        tokio::io::copy(&mut recv_q, &mut w).await?;
        w.shutdown().await?;
        anyhow::Ok(())
    };
    // A named pipe cannot close one direction. So the stream ends when the other side ends:
    // the return closes the connection, and the program reads the end.
    tokio::pin!(up);
    tokio::select! {
        r = down => r,
        r = &mut up => match r {
            Ok(()) => std::future::pending().await,
            Err(e) => Err(e),
        },
    }
}

// ---- the commands, for tests and scripts ----

async fn connect(p: &Place) -> Result<(Reader, Writer)> {
    // Without --dir, a program on an installed machine uses the mushd of the machine.
    let installed = crate::install::layout().machine;
    let dir = match &p.dir {
        Some(d) => d.clone(),
        None if installed.exists() => installed.clone(),
        None => p.path(true)?,
    };
    let path = if installed == dir {
        // The key of an installed machine is only for mushd. The path does not need it.
        path(&dir, &Key([0; 32]))
    } else {
        path(&dir, &read_key(&dir)?)
    };
    let s = ipc::connect(&path).await.with_context(|| {
        format!("mushd does not answer on {path}. Does it run, and do you have the rights?")
    })?;
    let (r, w) = tokio::io::split(s);
    Ok((Box::new(r), Box::new(w)))
}

fn read_key(dir: &Path) -> Result<Key> {
    mush_net::dir::read_key_file(dir).context("this is not the folder of a machine")
}

async fn ask(p: &Place, req: Value) -> Result<(BufReader<Reader>, Writer)> {
    let (r, mut w) = connect(p).await?;
    send(&mut w, &req).await?;
    let mut r = BufReader::new(r);
    let mut line = String::new();
    r.read_line(&mut line).await?;
    let v: Value = serde_json::from_str(&line).context("mushd gave a bad answer")?;
    if v["ok"] != true {
        bail!("{}", v["error"].as_str().unwrap_or("mushd refused"));
    }
    Ok((r, w))
}

/// `mush service offer <name> <port>`: offers the service until Ctrl+C.
pub async fn cmd_offer(p: &Place, name: &str, port: u16) -> Result<()> {
    let (mut r, _w) = ask(p, json!({"op": "offer", "service": name, "port": port})).await?;
    eprintln!("This machine offers {name} on port {port}. Press Ctrl+C to stop.");
    let mut rest = Vec::new();
    tokio::io::AsyncReadExt::read_to_end(&mut r, &mut rest).await?;
    Ok(())
}

/// `mush service open <machine> <name>`: connects the stream to stdin and stdout.
pub async fn cmd_open(p: &Place, machine: &str, name: &str) -> Result<()> {
    let (mut r, mut w) = ask(
        p,
        json!({"op": "open", "machine": machine, "service": name}),
    )
    .await?;
    let up = async {
        tokio::io::copy(&mut tokio::io::stdin(), &mut w).await?;
        w.shutdown().await?;
        anyhow::Ok(())
    };
    let down = async {
        let mut out = tokio::io::stdout();
        tokio::io::copy(&mut r, &mut out).await?;
        out.flush().await?;
        anyhow::Ok(())
    };
    // The command ends when the other side closes.
    tokio::select! {
        r = down => r,
        r = async { up.await?; std::future::pending::<Result<()>>().await } => r,
    }
}

/// `mush service ls`: the machines, as the socket gives them.
pub async fn cmd_roster(p: &Place) -> Result<()> {
    let (r, mut w) = connect(p).await?;
    send(&mut w, &json!({"op": "roster"})).await?;
    let mut line = String::new();
    BufReader::new(r).read_line(&mut line).await?;
    print!("{line}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use mush_net::{Dir, Meeting, Net, fwd::Offer, recover};
    use tokio::io::{AsyncReadExt, DuplexStream, ReadHalf, WriteHalf, duplex, split};

    type End = (BufReader<ReadHalf<DuplexStream>>, WriteHalf<DuplexStream>);

    fn program(node: &Node, calls: &Calls) -> End {
        let (mine, theirs) = duplex(4096);
        let (r, w) = split(theirs);
        tokio::spawn(client(
            node.clone(),
            calls.clone(),
            Box::new(r),
            Box::new(w),
        ));
        let (r, w) = split(mine);
        (BufReader::new(r), w)
    }

    async fn say(p: &mut End, v: Value) {
        p.1.write_all(format!("{v}\n").as_bytes()).await.unwrap();
    }

    async fn hear(p: &mut End) -> Value {
        let mut line = String::new();
        p.0.read_line(&mut line).await.unwrap();
        serde_json::from_str(&line).unwrap()
    }

    #[tokio::test]
    async fn a_private_offer_gives_the_caller_and_the_bytes() {
        let path = std::env::temp_dir().join(format!("mush-svc-test-{}", std::process::id()));
        let dir = Dir::open(&path).unwrap();
        recover::init(&mush_core::Root::generate(), &dir, "home", "me").unwrap();
        let net = Net::Test(Default::default());
        let node = Node::open(dir, net, Meeting::memory()).await.unwrap();
        let calls = Calls::default();

        let mut offer = program(&node, &calls);
        say(&mut offer, json!({"op": "offer", "service": "files.test"})).await;
        assert_eq!(hear(&mut offer).await, json!({"ok": true}));
        let mut second = program(&node, &calls);
        say(&mut second, json!({"op": "offer", "service": "files.test"})).await;
        assert_eq!(hear(&mut second).await["ok"], false);

        // A stream from a different machine arrives.
        let from = mush_core::Secret::generate().public();
        let (take, taken) = tokio::sync::oneshot::channel();
        let Some(Offer::Private(tx)) = node.service("files.test") else {
            panic!("no private offer");
        };
        assert!(tx.send(Call { from, take }).await.is_ok());
        let call = hear(&mut offer).await;
        assert_eq!(call["machine"], from.to_string());

        let mut wrong = program(&node, &calls);
        say(&mut wrong, json!({"op": "accept", "call": "00"})).await;
        assert_eq!(hear(&mut wrong).await["ok"], false);

        let mut stream = program(&node, &calls);
        // The first bytes can arrive together with the request.
        let first = format!("{}\nhello", json!({"op": "accept", "call": call["call"]}));
        stream.1.write_all(first.as_bytes()).await.unwrap();
        let answer = hear(&mut stream).await;
        assert_eq!(
            (&answer["ok"], &answer["machine"]),
            (&json!(true), &call["machine"])
        );
        let (mut r, mut w) = taken.await.unwrap();
        let mut got = [0; 5];
        r.read_exact(&mut got).await.unwrap();
        assert_eq!(&got, b"hello");
        w.write_all(b"back").await.unwrap();
        let mut got = [0; 4];
        stream.0.read_exact(&mut got).await.unwrap();
        assert_eq!(&got, b"back");

        // One call is for one connection.
        let mut again = program(&node, &calls);
        say(&mut again, json!({"op": "accept", "call": call["call"]})).await;
        assert_eq!(hear(&mut again).await["ok"], false);

        // The offer ends with its connection.
        drop(offer);
        for _ in 0..100 {
            if node.services().is_empty() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        assert!(node.services().is_empty());
        node.close().await;
        let _ = std::fs::remove_dir_all(&path);
    }
}
