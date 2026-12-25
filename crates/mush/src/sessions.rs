//! The side of the machine: the helper process, and the pipe from `mushd` to it.
use anyhow::{Context, Result, bail};
use mush_core::{
    Caps, Id, Key, Store,
    passkey::{ORDER_WINDOW_MS, SignedOrder},
};
use mush_net::{Dir, Handler, Node, dir::read_roster_file, now_ms};
use mush_ops::{
    Op,
    helper::{self, Gate},
};
use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

/// The record of sessions gets a new file at this size. One old file stays.
const MAX_RECORD: u64 = 1024 * 1024;

fn worker_command() -> Vec<String> {
    let me = std::env::current_exe().unwrap_or_else(|_| "mush".into());
    vec![me.to_string_lossy().into_owned(), "worker".into()]
}

/// One line for each session: time, key, request, result.
fn record(dir: &Path, key: &str, op: &Op, result: &str) {
    let path = dir.join("activity");
    if fs::metadata(&path).is_ok_and(|m| m.len() > MAX_RECORD) {
        let _ = fs::rename(&path, dir.join("activity.old"));
    }
    let line = format!(
        "{}\t{key}\t{}\t{}\n",
        now_ms() / 1000,
        op.summary(),
        result.escape_debug()
    );
    let mut o = OpenOptions::new();
    o.append(true).create(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    if let Err(e) = o.open(&path).and_then(|mut f| f.write_all(line.as_bytes())) {
        tracing::warn!("cannot write the record of sessions: {e}");
    }
}

/// The random numbers of the orders of the last minutes, with their times.
static SEEN: std::sync::LazyLock<Mutex<std::collections::HashMap<[u8; 16], u64>>> =
    std::sync::LazyLock::new(Mutex::default);

fn order(store: &Store, machine: &Key, o: &SignedOrder, op: &[u8; 32]) -> Result<(Vec<u8>, Caps)> {
    if store.roster().needs_update {
        bail!("this machine needs a newer mush before it can accept a session");
    }
    let now = now_ms();
    let found = o.check(store.roster(), machine, op, now)?;
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    seen.retain(|_, at| at.abs_diff(now) <= 2 * ORDER_WINDOW_MS);
    if seen.insert(o.order.nonce, o.order.at).is_some() {
        bail!("this order came before");
    }
    Ok(found)
}

fn caps(store: &Store, key: &Key) -> Result<Caps> {
    if store.roster().needs_update {
        bail!("this machine needs a newer mush before it can accept a session");
    }
    Ok(store.roster().caps(key))
}

/// For a machine with no helper: `mushd` does the sessions itself, as its own account.
struct Alone {
    node: Node,
    dir: PathBuf,
}

impl Gate for Alone {
    fn mesh(&self) -> Id {
        self.node.roster().mesh
    }
    fn machine(&self) -> Key {
        self.node.key()
    }
    fn caps(&self, key: &Key) -> Result<Caps> {
        caps(&self.node.store(), key)
    }
    fn default_user(&self) -> Option<String> {
        None
    }
    fn can_change_user(&self) -> bool {
        mush_platform::can_change_user()
    }
    fn record(&self, who: &str, op: &Op, result: &str) {
        record(&self.dir, who, op, result);
    }
    fn order(&self, o: &SignedOrder, op: &[u8; 32]) -> Result<(Vec<u8>, Caps)> {
        order(&self.node.store(), &self.node.key(), o, op)
    }
    fn passkey_caps(&self, id: &[u8]) -> Result<Caps> {
        Ok(self.node.roster().passkey_caps(id))
    }
    fn worker(&self) -> Vec<String> {
        worker_command()
    }
}

pub fn alone(node: &Node, dir: &Path) -> Handler {
    let gate = Arc::new(Alone {
        node: node.clone(),
        dir: dir.to_owned(),
    });
    Arc::new(move |rx, tx| {
        let gate = gate.clone();
        Box::pin(async move {
            if let Err(e) = helper::serve(&*gate, Box::new(rx), Box::new(tx)).await {
                tracing::debug!("session: {e:#}");
            }
        })
    })
}

/// `mushd` moves the bytes of each session to the helper.
pub fn through(socket: String) -> Handler {
    Arc::new(move |rx, tx| {
        let socket = socket.clone();
        Box::pin(async move {
            match ipc::connect(&socket).await {
                Ok(mut s) => {
                    if s.write_u8(crate::update::SESSION).await.is_ok() {
                        pipe(rx, tx, s).await
                    }
                }
                Err(e) => tracing::error!("the helper does not answer at {socket}: {e}"),
            }
        })
    })
}

async fn pipe(
    mut rx: impl AsyncRead + Unpin,
    mut tx: impl AsyncWrite + Unpin,
    local: impl AsyncRead + AsyncWrite,
) {
    let (mut from_helper, mut to_helper) = tokio::io::split(local);
    // The end of one direction is the end of the session: each side says `Bye` or an exit code first.
    tokio::select! {
        _ = tokio::io::copy(&mut rx, &mut to_helper) => {}
        _ = tokio::io::copy(&mut from_helper, &mut tx) => {
            let _ = tx.shutdown().await;
        }
    }
}

/// What the installer tells the helper. Only an administrator can write this file.
pub struct Config {
    pub machine: Key,
    /// The folder of `mushd`.
    pub daemon: PathBuf,
    /// The account of the person who installed mush.
    pub user: Option<String>,
}

impl Config {
    pub fn write(&self, dir: &Path) -> Result<()> {
        let user = self.user.as_deref().unwrap_or("");
        let text = format!(
            "machine={}\ndaemon={}\nuser={user}\n",
            self.machine,
            self.daemon.display()
        );
        fs::write(dir.join("config"), text).context("cannot write the settings of the helper")
    }

    pub fn read(dir: &Path) -> Result<Config> {
        let path = dir.join("config");
        let text =
            fs::read_to_string(&path).with_context(|| format!("cannot read {}", path.display()))?;
        let get = |name: &str| {
            text.lines()
                .filter_map(|l| l.split_once('='))
                .find(|(n, _)| n.trim() == name)
                .map(|(_, v)| v.trim())
                .filter(|v| !v.is_empty())
        };
        Ok(Config {
            machine: get("machine").context("`machine` is missing")?.parse()?,
            daemon: get("daemon").context("`daemon` is missing")?.into(),
            user: get("user").map(String::from),
        })
    }
}

/// The helper: a process with administrator rights and its own copy of the roster.
struct Helper {
    dir: Dir,
    config: Config,
    store: Mutex<Store>,
}

impl Helper {
    /// Gets new statements from `mushd`. It can hide a statement, but it cannot make one,
    /// and it cannot take back one that the helper has.
    fn update(&self) -> Result<()> {
        let theirs = read_roster_file(&self.config.daemon)?;
        let mut mine = self.store.lock().unwrap_or_else(|e| e.into_inner());
        let mut copy = mine.clone();
        let (new, _) = copy.insert(theirs.statements().cloned());
        if !new.is_empty() {
            self.dir.append(new.iter().filter_map(|id| copy.get(id)))?;
            *mine = copy;
        }
        Ok(())
    }
}

impl Gate for Helper {
    fn mesh(&self) -> Id {
        self.store.lock().unwrap_or_else(|e| e.into_inner()).mesh()
    }
    fn machine(&self) -> Key {
        self.config.machine
    }
    fn caps(&self, key: &Key) -> Result<Caps> {
        if let Err(e) = self.update() {
            tracing::warn!("the helper uses its last roster: {e:#}");
        }
        caps(&self.store.lock().unwrap_or_else(|e| e.into_inner()), key)
    }
    fn default_user(&self) -> Option<String> {
        self.config.user.clone()
    }
    fn can_change_user(&self) -> bool {
        mush_platform::can_change_user()
    }
    fn record(&self, who: &str, op: &Op, result: &str) {
        record(self.dir.path(), who, op, result);
    }
    fn order(&self, o: &SignedOrder, op: &[u8; 32]) -> Result<(Vec<u8>, Caps)> {
        if let Err(e) = self.update() {
            tracing::warn!("the helper uses its last roster: {e:#}");
        }
        order(
            &self.store.lock().unwrap_or_else(|e| e.into_inner()),
            &self.config.machine,
            o,
            op,
        )
    }
    fn passkey_caps(&self, id: &[u8]) -> Result<Caps> {
        if let Err(e) = self.update() {
            tracing::warn!("the helper uses its last roster: {e:#}");
        }
        Ok(self
            .store
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .roster()
            .passkey_caps(id))
    }
    fn worker(&self) -> Vec<String> {
        worker_command()
    }
}

/// `mush helper --setup`: the installer runs it as an administrator after `mush join`.
pub fn setup(dir: Dir, daemon: &Path, user: Option<String>) -> Result<()> {
    let daemon = fs::canonicalize(daemon).context("the folder of mushd is missing")?;
    let machine = mush_net::dir::read_key_file(&daemon)?;
    let store = read_roster_file(&daemon)?;
    match dir.roster()? {
        Some(mine) if mine.mesh() != store.mesh() => {
            bail!(
                "the helper is already in a different mesh. Remove {}",
                dir.path().display()
            )
        }
        Some(_) => {}
        None => dir.create_roster(&store)?,
    }
    Config {
        machine,
        daemon,
        user,
    }
    .write(dir.path())?;
    println!("The helper is ready for the machine {}.", machine.short());
    Ok(())
}

/// `mush helper`: answers `mushd` on a local socket.
pub async fn run_helper(dir: Dir, socket: &str) -> Result<()> {
    let config = Config::read(dir.path())?;
    let store = dir
        .roster()?
        .context("the helper has no roster. Install mush again")?;
    eprintln!("mush helper {}: {socket}", env!("CARGO_PKG_VERSION"));
    let daemon = config.daemon.clone();
    let files = Arc::new(crate::update::HelperFiles {
        dir: dir.path().to_owned(),
        daemon: daemon.clone(),
    });
    let gate = Arc::new(Helper {
        dir,
        config,
        store: Mutex::new(store),
    });
    tokio::spawn(crate::update::watch(files.clone()));
    #[cfg(unix)]
    if let Err(e) = svc_folder(socket, &daemon) {
        tracing::warn!("no folder for the service socket: {e:#}");
    }
    #[cfg(feature = "names")]
    {
        let gate = gate.clone();
        tokio::spawn(crate::resolver::keep(move || {
            let _ = gate.update();
            let store = gate.store.lock().unwrap_or_else(|e| e.into_inner());
            Some(store.roster().clone())
        }));
    }
    #[cfg(all(feature = "portal", feature = "names"))]
    {
        let gate = gate.clone();
        tokio::spawn(crate::door::keep(gate.config.machine, move || {
            let _ = gate.update();
            let store = gate.store.lock().unwrap_or_else(|e| e.into_inner());
            Some(store.roster().clone())
        }));
    }
    ipc::listen(socket, &daemon, move |mut r, w| {
        let gate = gate.clone();
        let files = files.clone();
        tokio::spawn(async move {
            let result = match r.read_u8().await {
                Ok(crate::update::SESSION) => helper::serve(&*gate, r, w).await,
                Ok(kind) => {
                    let approved = || {
                        if let Err(e) = gate.update() {
                            tracing::warn!("the helper uses its last roster: {e:#}");
                        }
                        let store = gate.store.lock().unwrap_or_else(|e| e.into_inner());
                        store.roster().releases.clone()
                    };
                    crate::update::serve_helper(&files, approved, kind, r, w).await
                }
                Err(e) => Err(e.into()),
            };
            if let Err(e) = result {
                tracing::warn!("request of mushd: {e:#}");
            }
        });
    })
    .await
}

#[cfg(unix)]
pub mod ipc {
    use super::*;
    use std::os::unix::fs::{MetadataExt, PermissionsExt, chown};
    use tokio::net::{UnixListener, UnixStream};

    pub async fn connect(path: &str) -> std::io::Result<UnixStream> {
        UnixStream::connect(path).await
    }

    pub async fn listen(
        path: &str,
        daemon: &Path,
        new: impl Fn(Box<dyn AsyncRead + Send + Unpin>, Box<dyn AsyncWrite + Send + Unpin>),
    ) -> Result<()> {
        if let Some(parent) = Path::new(path).parent() {
            // Other accounts must reach the socket, so the folder is 0755.
            use std::os::unix::fs::DirBuilderExt;
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o755)
                .create(parent)?;
        }
        let _ = fs::remove_file(path);
        let l = UnixListener::bind(path).with_context(|| format!("cannot open {path}"))?;
        // Only root and the group of `mushd` can connect.
        let group = fs::metadata(daemon)
            .context("the folder of mushd is missing")?
            .gid();
        chown(path, None, Some(group))?;
        fs::set_permissions(path, fs::Permissions::from_mode(0o660))?;
        loop {
            let (r, w) = l.accept().await?.0.into_split();
            new(Box::new(r), Box::new(w));
        }
    }
}

#[cfg(windows)]
pub mod ipc {
    use super::*;
    use std::time::Duration;
    use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeClient, NamedPipeServer};

    const BUSY: i32 = 231;

    pub async fn connect(path: &str) -> std::io::Result<NamedPipeClient> {
        let mut tries = 0;
        loop {
            match ClientOptions::new().open(path) {
                // The helper makes the next instance in some milliseconds.
                Err(e) if e.raw_os_error() == Some(BUSY) && tries < 100 => {
                    tries += 1;
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                r => return r,
            }
        }
    }

    fn server(path: &str, first: bool) -> Result<NamedPipeServer> {
        mush_platform::pipe_server(path, first).with_context(|| format!("cannot open {path}"))
    }

    pub async fn listen(
        path: &str,
        _daemon: &Path,
        new: impl Fn(Box<dyn AsyncRead + Send + Unpin>, Box<dyn AsyncWrite + Send + Unpin>),
    ) -> Result<()> {
        // `first` fails if a different program has the name already.
        let mut next = server(path, true)?;
        loop {
            next.connect().await?;
            let s = std::mem::replace(&mut next, server(path, false)?);
            let (r, w) = tokio::io::split(s);
            new(Box::new(r), Box::new(w));
        }
    }
}

/// The folder `svc` next to the socket of the helper, for the service socket of `mushd`
/// (`svc.sock`). `mushd` has no right to write in the folder of the helper, and the folder is
/// gone after a restart of the computer. Owner: the account of `mushd`. Mode 0750.
#[cfg(unix)]
fn svc_folder(socket: &str, daemon: &Path) -> Result<()> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt, chown};
    let parent = Path::new(socket)
        .parent()
        .context("the socket has no folder")?;
    // `mushd` must reach the socket in this folder. macOS removes the folder at each restart, so
    // the helper makes it here. 0.1.3 made it with 0750: also correct a folder that is there.
    std::fs::create_dir_all(parent)?;
    let mode = std::fs::metadata(parent)?.permissions().mode();
    if mode & 0o055 != 0o055 {
        std::fs::set_permissions(parent, std::fs::Permissions::from_mode(mode | 0o055))?;
    }
    let d = parent.join("svc");
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o750)
        .create(&d)?;
    let m = std::fs::metadata(daemon).context("the folder of mushd is missing")?;
    chown(&d, Some(m.uid()), Some(m.gid()))?;
    std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o750))?;
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn mushd_can_reach_the_folder_of_the_socket() {
        let top = std::env::temp_dir().join(format!("mush-svc-{}", std::process::id()));
        fs::create_dir_all(&top).unwrap();
        let parent = top.join("run");
        let socket = parent.join("helper.sock");
        let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
        for _ in 0..2 {
            svc_folder(socket.to_str().unwrap(), &top).unwrap();
            assert_eq!(mode(&parent) & 0o055, 0o055);
            assert_eq!(mode(&parent.join("svc")), 0o750);
            // The folder that 0.1.3 made.
            fs::set_permissions(&parent, fs::Permissions::from_mode(0o750)).unwrap();
        }
        fs::remove_dir_all(&top).unwrap();
    }
}
