//! The commands that work on a machine: shell, exec, cp, forward, reboot.
use crate::{Place, owner::one_machine};
use anyhow::{Context, Result, bail};
use clap::Args;
use mush_core::Key;
use mush_net::{Dialer, Node, session::Link};
use mush_ops::{
    Op, What, Who,
    client::{Input, Session, Worker, worker},
    worker::Type,
};
use std::{
    io::{IsTerminal, Write},
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{net::TcpListener, task::JoinSet, time::timeout};

#[derive(Args, Clone)]
pub struct WhoArgs {
    /// Work as root (Linux, macOS) or SYSTEM (Windows)
    #[arg(long, conflicts_with = "user")]
    root: bool,
    /// Work as this account. The default is the person who installed mush
    #[arg(long)]
    user: Option<String>,
}

impl WhoArgs {
    fn who(&self) -> Who {
        match &self.user {
            Some(u) => Who::Named(u.clone()),
            None if self.root => Who::Root,
            None => Who::Default,
        }
    }
}

/// Gets the newest roster and addresses. `to` is a machine that must know this device.
async fn refresh(p: &Place, to: Option<Key>) -> Result<()> {
    let node: Node = p.node().await?;
    if let Some(k) = to {
        let _ = node.connect(&k).await;
    }
    node.reach(3).await;
    node.close().await;
    Ok(())
}

async fn dialer(p: &Place) -> Result<Dialer> {
    Dialer::open(&p.path(false)?, &p.net()).await
}

/// One machine with an open connection.
#[derive(Clone)]
struct Machine {
    dialer: Arc<Dialer>,
    key: Key,
    link: Link,
}

impl Machine {
    /// Connects, and does the first request. If the machine does not answer or does not know
    /// this device, it gets the news from the mesh and tries again one time.
    async fn start(p: &Place, name: &str, op: &Op) -> Result<(Machine, Session)> {
        match Self::attempt(p, name, op).await {
            Ok(r) => Ok(r),
            Err((e, false)) => Err(e),
            Err(_) => {
                let key = one_machine(dialer_roster(p)?.roster(), name).ok();
                refresh(p, key).await?;
                Self::attempt(p, name, op).await.map_err(|(e, _)| e)
            }
        }
    }

    /// The error has `true` if news from the mesh can help.
    async fn attempt(
        p: &Place,
        name: &str,
        op: &Op,
    ) -> Result<(Machine, Session), (anyhow::Error, bool)> {
        let d = dialer(p).await.map_err(|e| (e, false))?;
        match one_machine(d.roster(), name) {
            Ok(key) => Self::try_start(d, key, op).await,
            Err(e) => {
                d.close().await;
                Err((e, true))
            }
        }
    }

    async fn try_start(
        d: Dialer,
        key: Key,
        op: &Op,
    ) -> Result<(Machine, Session), (anyhow::Error, bool)> {
        let link = match d.connect(&key).await {
            Ok(l) => l,
            Err(e) => {
                d.close().await;
                return Err((e, true));
            }
        };
        let m = Machine {
            dialer: Arc::new(d),
            key,
            link,
        };
        match m.session(op).await {
            Ok(s) => Ok((m, s)),
            Err(e) => {
                let refused = m.link.refused();
                m.dialer.close().await;
                let e = if refused {
                    e.context("the machine does not accept this device")
                } else {
                    e
                };
                Err((e, refused))
            }
        }
    }

    async fn session(&self, op: &Op) -> Result<Session> {
        let start = async {
            let (rx, tx) = self.link.stream().await?;
            let d = &self.dialer;
            let mesh = d.roster().mesh;
            Session::open(Box::new(rx), Box::new(tx), d.secret(), mesh, &self.key, op).await
        };
        // A machine waits up to 8 s for its first sync. The start of a program is fast.
        timeout(Duration::from_secs(30), start)
            .await
            .context("the machine does not start the session")?
    }

    async fn close(self) {
        // The last messages must arrive, but a lost machine must not block the command.
        let _ = timeout(Duration::from_secs(2), self.dialer.close()).await;
    }
}

fn dialer_roster(p: &Place) -> Result<mush_core::Store> {
    mush_net::dir::read_roster_file(&p.path(false)?)
}

fn run(who: &WhoArgs, command: Vec<String>, dir: Option<String>, terminal: bool) -> Op {
    let window = terminal.then(|| mush_platform::window_size().unwrap_or((80, 24)));
    let term = std::env::var("TERM")
        .ok()
        .filter(|t| terminal && !t.is_empty());
    Op {
        who: who.who(),
        what: What::Run {
            command,
            dir,
            window,
            term,
        },
    }
}

pub async fn shell(p: &Place, machine: &str, who: &WhoArgs) -> Result<i32> {
    let terminal = mush_platform::is_terminal();
    let (m, s) = Machine::start(p, machine, &run(who, vec![], None, terminal)).await?;
    let code = s
        .attach(if terminal {
            Input::Terminal
        } else {
            Input::Pipe
        })
        .await;
    m.close().await;
    code
}

#[derive(Args)]
pub struct Exec {
    /// The machine
    machine: Option<String>,
    /// All machines with this tag
    #[arg(long, conflicts_with = "machine")]
    tag: Option<String>,
    /// All machines
    #[arg(long, conflicts_with_all = ["machine", "tag"])]
    all: bool,
    #[command(flatten)]
    who: WhoArgs,
    /// Start the program in this folder
    #[arg(long)]
    cd: Option<String>,
    /// Give the program a terminal
    #[arg(long, short = 't')]
    terminal: bool,
    /// The program and its arguments, after `--`
    #[arg(last = true, required = true)]
    command: Vec<String>,
}

pub async fn exec(p: &Place, e: Exec) -> Result<i32> {
    if let Some(name) = &e.machine {
        let terminal = e.terminal && mush_platform::is_terminal();
        let op = run(&e.who, e.command, e.cd, terminal);
        let (m, s) = Machine::start(p, name, &op).await?;
        let code = s
            .attach(if terminal {
                Input::Terminal
            } else {
                Input::Pipe
            })
            .await;
        m.close().await;
        return code;
    }
    if e.tag.is_none() && !e.all {
        bail!("give a machine, --tag or --all");
    }
    refresh(p, None).await?;
    let d = Arc::new(dialer(p).await?);
    let r = d.roster();
    let wanted: Vec<(String, Key)> = r
        .machines
        .iter()
        .filter(|(k, m)| r.is_machine(k) && e.tag.as_ref().is_none_or(|t| m.tags.contains(t)))
        .map(|(k, m)| (m.name.clone(), *k))
        .collect();
    if wanted.is_empty() {
        bail!("no machine matches");
    }
    let op = run(&e.who, e.command, e.cd, false);
    let width = wanted.iter().map(|w| w.0.len()).max().unwrap_or(0);
    let mut tasks = JoinSet::new();
    let limit = Arc::new(tokio::sync::Semaphore::new(20));
    for (name, key) in wanted {
        let (d, op, limit) = (d.clone(), op.clone(), limit.clone());
        tasks.spawn(async move {
            let work = async {
                let _place = limit.acquire().await?;
                let link = d.connect(&key).await?;
                Machine {
                    dialer: d,
                    key,
                    link,
                }
                .session(&op)
                .await?
                .collect()
                .await
            };
            (name, work.await)
        });
    }
    let mut worst = 0;
    while let Some(done) = tasks.join_next().await {
        let (name, result) = done?;
        let show = |mut to: Box<dyn Write>, bytes: &[u8]| {
            for line in String::from_utf8_lossy(bytes).lines() {
                let _ = writeln!(to, "{name:<width$}  {line}");
            }
        };
        match result {
            Ok((code, out, err)) => {
                show(Box::new(std::io::stdout()), &out);
                show(Box::new(std::io::stderr()), &err);
                if code != 0 {
                    eprintln!("{name:<width$}  exit code {code}");
                    worst = 1;
                }
            }
            Err(e) => {
                eprintln!("{name:<width$}  ERROR: {e:#}");
                worst = 1;
            }
        }
    }
    d.close().await;
    Ok(worst)
}

pub async fn power(p: &Place, machine: &str, what: What) -> Result<i32> {
    let text = if what == What::Reboot {
        "restarts"
    } else {
        "stops"
    };
    let (m, _) = Machine::start(
        p,
        machine,
        &Op {
            who: Who::Root,
            what,
        },
    )
    .await?;
    println!("The machine \"{machine}\" {text} in 3 s.");
    m.close().await;
    Ok(0)
}

// ---- files ----

/// A path on this computer or on a machine.
#[derive(Debug, PartialEq)]
enum End<'a> {
    Here(&'a str),
    There(&'a str, &'a str),
}

fn end(text: &str) -> End<'_> {
    match text.split_once(':') {
        // `C:\x` is a path on this computer.
        Some((m, path)) if m.len() > 1 && !m.contains(['/', '\\']) => End::There(m, path),
        _ => End::Here(text),
    }
}

/// Shows the progress on one line, if a person looks at it.
struct Progress {
    name: String,
    start: Option<(Instant, u64)>,
    shown: Instant,
    on: bool,
}

impl Progress {
    fn new(name: &str) -> Progress {
        let on = std::io::stderr().is_terminal();
        Progress {
            name: name.into(),
            start: None,
            shown: Instant::now(),
            on,
        }
    }

    fn at(&mut self, done: u64, size: u64) {
        let (start, first) = *self.start.get_or_insert((Instant::now(), done));
        if !self.on || done < size && self.shown.elapsed() < Duration::from_millis(200) {
            return;
        }
        self.shown = Instant::now();
        let rate = (done - first) as f64 / start.elapsed().as_secs_f64().max(0.001) / 1e6;
        let percent = (done * 100).checked_div(size).unwrap_or(100);
        eprint!(
            "\r\x1b[K{}  {percent}%  {:.1} MB  {rate:.1} MB/s",
            self.name,
            size as f64 / 1e6
        );
        if done >= size {
            eprintln!();
        }
    }
}

fn last_name(path: &str) -> &str {
    path.trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("")
}

fn below(dir: &str, name: &str) -> String {
    format!("{}/{name}", dir.trim_end_matches(['/', '\\']))
}

pub async fn cp(p: &Place, from: &str, to: &str, who: &WhoArgs, recursive: bool) -> Result<i32> {
    let op = worker(who.who());
    match (end(from), end(to)) {
        (End::Here(_), End::Here(_)) => {
            bail!("one side must be a machine, for example `nas:/srv/`")
        }
        (End::Here(from), End::There(m, to)) => {
            let (m, s) = Machine::start(p, m, &op).await?;
            let r = upload(&mut s.into(), Path::new(from), to, recursive).await;
            m.close().await;
            r?;
        }
        (End::There(m, from), End::Here(to)) => {
            let (m, s) = Machine::start(p, m, &op).await?;
            let r = download(&mut s.into(), from, Path::new(to), recursive).await;
            m.close().await;
            r?;
        }
        (End::There(a, from), End::There(b, to)) => {
            // Through this device. A direct copy between two machines is a later step.
            let dir = std::env::temp_dir().join(format!("mush-cp-{}", std::process::id()));
            std::fs::create_dir_all(&dir)?;
            let work = async {
                let (m, s) = Machine::start(p, a, &op).await?;
                download(&mut s.into(), from, &dir, recursive).await?;
                m.close().await;
                let (m, s) = Machine::start(p, b, &op).await?;
                upload(&mut s.into(), &dir.join(last_name(from)), to, recursive).await?;
                m.close().await;
                anyhow::Ok(())
            };
            let r = work.await;
            let _ = std::fs::remove_dir_all(&dir);
            r?;
        }
    }
    Ok(0)
}

async fn upload(w: &mut Worker, from: &Path, to: &str, recursive: bool) -> Result<()> {
    let info =
        std::fs::metadata(from).with_context(|| format!("cannot open {}", from.display()))?;
    if !info.is_dir() {
        let mut show = Progress::new(&from.display().to_string());
        w.upload(from, to, |a, b| show.at(a, b)).await?;
        return Ok(());
    }
    if !recursive {
        bail!("{} is a folder. Use -r", from.display());
    }
    let mut target = to.to_owned();
    if w.stat(if to.is_empty() { "." } else { to }).await.is_ok() {
        let name = std::fs::canonicalize(from)?;
        let name = name
            .file_name()
            .context("the folder has no name")?
            .to_string_lossy();
        target = if to.is_empty() {
            name.into_owned()
        } else {
            below(to, &name)
        };
    }
    let mut folders = vec![(from.to_owned(), target)];
    while let Some((here, there)) = folders.pop() {
        w.make_dir(&there).await?;
        for e in std::fs::read_dir(&here)? {
            let e = e?;
            let there = below(&there, &e.file_name().to_string_lossy());
            let t = e.file_type()?;
            if t.is_dir() {
                folders.push((e.path(), there));
            } else if t.is_file() {
                let mut show = Progress::new(&e.path().display().to_string());
                w.upload(&e.path(), &there, |a, b| show.at(a, b)).await?;
            } else {
                eprintln!("not copied, because it is a link: {}", e.path().display());
            }
        }
    }
    Ok(())
}

async fn download(w: &mut Worker, from: &str, to: &Path, recursive: bool) -> Result<()> {
    let info = w.stat(if from.is_empty() { "." } else { from }).await?;
    if info.kind != Type::Folder {
        let mut show = Progress::new(last_name(from));
        w.download(from, to, |a, b| show.at(a, b)).await?;
        return Ok(());
    }
    if !recursive {
        bail!("{from} is a folder. Use -r");
    }
    let target = if to.is_dir() {
        to.join(safe(&info.name)?)
    } else {
        to.to_owned()
    };
    let mut folders: Vec<(String, PathBuf)> = vec![(from.into(), target)];
    while let Some((there, here)) = folders.pop() {
        std::fs::create_dir_all(&here)?;
        for e in w.list(&there).await? {
            let (there, here) = (below(&there, &e.name), here.join(safe(&e.name)?));
            match e.kind {
                Type::Folder => folders.push((there, here)),
                Type::File => {
                    let mut show = Progress::new(&there);
                    w.download(&there, &here, |a, b| show.at(a, b)).await?;
                }
                _ => eprintln!("not copied, because it is not a file: {there}"),
            }
        }
    }
    Ok(())
}

/// A machine with a fault must not write outside the target folder.
fn safe(name: &str) -> Result<&str> {
    let bad = name.is_empty() || name == "." || name == ".." || name.contains(['/', '\\', ':']);
    if bad {
        bail!("the machine sent the bad file name {name:?}");
    }
    Ok(name)
}

// ---- ports ----

pub async fn forward(
    p: &Place,
    machine: &str,
    port: u16,
    host: &str,
    local: Option<u16>,
    who: &WhoArgs,
) -> Result<i32> {
    let op = worker(who.who());
    let l = match TcpListener::bind(("127.0.0.1", local.unwrap_or(port))).await {
        Ok(l) => l,
        // The same port is often in use, for example 3389 on Windows.
        Err(_) if local.is_none() => TcpListener::bind(("127.0.0.1", 0)).await?,
        Err(e) => return Err(e).context("cannot open the local port"),
    };
    // This shows a fault now, and not at the first connection.
    let (mut m, _) = Machine::start(p, machine, &op).await?;
    println!(
        "127.0.0.1:{} is {host}:{port} on \"{machine}\".",
        l.local_addr()?.port()
    );
    println!("Press Ctrl+C to stop.");
    loop {
        let (s, _) = tokio::select! {
            r = l.accept() => r?,
            _ = tokio::signal::ctrl_c() => break,
        };
        let session = match m.session(&op).await {
            Ok(s) => s,
            Err(_) => {
                // The computer slept, or the machine restarted.
                match Machine::start(p, machine, &op).await {
                    Ok((new, s)) => {
                        std::mem::replace(&mut m, new).close().await;
                        s
                    }
                    Err(e) => {
                        eprintln!("{e:#}");
                        continue;
                    }
                }
            }
        };
        let host = host.to_owned();
        tokio::spawn(async move {
            let _ = s.set_nodelay(true);
            if let Err(e) = Worker::from(session).forward(&host, port, s).await {
                eprintln!("{e:#}");
            }
        });
    }
    m.close().await;
    Ok(0)
}

// ---- wake ----

/// `mush wake`: an awake machine on the same network sends a Wake-on-LAN packet.
pub async fn wake(p: &Place, machine: &str) -> Result<i32> {
    use crate::wake;
    // Get the newest presence records first.
    refresh(p, None).await?;
    let d = dialer(p).await?;
    let r = d.roster().clone();
    let heard = d.heard().clone();
    d.close().await;
    let key = one_machine(&r, machine)?;
    let target = heard.get(&key).map(|h| h.lan.clone()).unwrap_or_default();
    wake::check_target(machine, &target)?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64);
    // The newest news first. A record older than 30 minutes is from a machine that can be asleep.
    let mut others: Vec<_> = r
        .machines
        .iter()
        .filter(|(k, _)| **k != key && r.is_machine(k))
        .filter_map(|(k, m)| {
            let h = heard.get(k)?;
            let awake = now.saturating_sub(h.number) < 30 * 60 * 1000;
            Some((m.name.clone(), h.lan.clone(), awake, h.number))
        })
        .collect();
    others.sort_by_key(|o| std::cmp::Reverse(o.3));
    let list = wake::helpers(
        &target,
        others.iter().map(|(n, l, a, _)| (n.as_str(), &l[..], *a)),
    );
    if list.is_empty() {
        return Err(wake::none_near(machine));
    }
    for (name, card) in list {
        let op = Op {
            who: Who::Default,
            what: What::Wake {
                mac: card.mac,
                broadcast: card.broadcast(),
            },
        };
        match Machine::start(p, &name, &op).await {
            Ok((m, _)) => {
                println!(
                    "\"{name}\" sent a Wake-on-LAN packet for \"{machine}\" ({}). The machine needs Wake-on-LAN on in its firmware.",
                    wake::mac_text(&card.mac)
                );
                m.close().await;
                return Ok(0);
            }
            Err(e) => eprintln!("{name}: {e:#}"),
        }
    }
    bail!("no machine could send the packet")
}

#[cfg(test)]
mod tests {
    use super::{End::*, end, safe};

    #[test]
    fn a_machine_has_more_than_one_letter() {
        assert_eq!(end("nas:/srv/x"), There("nas", "/srv/x"));
        assert_eq!(end("win-1:C:\\x"), There("win-1", "C:\\x"));
        assert_eq!(end("nas:"), There("nas", ""));
        for here in ["C:\\x", "./a:b", "a", "/tmp/a:b"] {
            assert_eq!(end(here), Here(here));
        }
    }

    #[test]
    fn a_bad_name_is_an_error() {
        assert!(safe("a.txt").is_ok());
        for bad in ["", "..", "a/b", "a\\b", "C:x"] {
            assert!(safe(bad).is_err());
        }
    }
}
