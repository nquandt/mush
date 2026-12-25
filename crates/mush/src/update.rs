//! The updater (section 8). `mushd` finds an approved release, waits for its turn, downloads
//! the file, and asks the helper. The helper checks everything again, changes the program,
//! and goes back if the new `mushd` does not report "healthy" in 5 minutes.
use crate::{install, sessions::ipc};
use anyhow::{Context, Result, bail};
use mush_core::{
    Caps, Key, Kind, Roster,
    release::{self, Manifest, PROJECT_KEY, compare, file_hash, manifest_hash, target},
};
use mush_net::{Node, now_ms};
use serde::{Deserialize, Serialize};
use std::{
    cmp::Ordering,
    fs,
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// Each release on GitHub Releases has the program files and the install scripts.
/// The target in a release of this build: `linux-x86_64` for mush-full, `lite-linux-x86_64` for
/// mush-lite. A machine always updates to the same build.
pub fn build_target() -> String {
    if cfg!(feature = "portal") {
        target()
    } else {
        format!("lite-{}", target())
    }
}

#[cfg(feature = "portal")]
pub const SCRIPTS: &str = "https://github.com/nquandt/mush/releases/latest/download";
const DEFAULT_URL: &str = "https://github.com/nquandt/mush/releases";
/// The new `mushd` must sync in this time, or the helper goes back.
const TRIAL_SECONDS: u64 = 300;
/// A machine that nobody heard in this time does not stop the rollout.
const SILENT_MS: u64 = 10 * 60 * 1000;
const MAX_FILE: u64 = 64 * 1024 * 1024;

/// The first byte on the socket of the helper.
pub const SESSION: u8 = 0;
const INSTALL: u8 = 1;
const HEALTHY: u8 = 2;

#[derive(Serialize, Deserialize)]
struct Install {
    version: String,
    manifest: Vec<u8>,
}

fn program_name(version: &str) -> String {
    format!("mush-{version}{}", std::env::consts::EXE_SUFFIX)
}

pub fn release_url(r: &Roster) -> String {
    r.settings
        .get("release.url")
        .cloned()
        .unwrap_or_else(|| DEFAULT_URL.into())
        .trim_end_matches('/')
        .to_string()
}

/// The address of a release file. GitHub Releases keeps each version under the tag `v<version>`.
/// Other sites use `<url>/<version>/<file>` and `<url>/latest`.
fn file_url(url: &str, version: Option<&str>, name: &str) -> String {
    let github = url.starts_with("https://github.com/");
    match (version, github) {
        (Some(v), true) => format!("{url}/download/v{v}/{name}"),
        (None, true) => format!("{url}/latest/download/{name}"),
        (Some(v), false) => format!("{url}/{v}/{name}"),
        (None, false) => format!("{url}/{name}"),
    }
}

/// A redirect to a different host is usually a login page. GitHub sends its files from
/// its own file hosts. The signature of the project protects the content in each case.
fn good_redirect(asked: Option<&str>, got: Option<&str>) -> bool {
    asked == got
        || (asked == Some("github.com")
            && got.is_some_and(|h| h.ends_with(".githubusercontent.com")))
}

async fn download(url: &str, max: u64) -> Result<Vec<u8>> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(300))
        .build()?;
    let mut response = client
        .get(url)
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .with_context(|| format!("cannot download {url}"))?;
    let asked = reqwest::Url::parse(url)?;
    if !good_redirect(asked.host_str(), response.url().host_str()) {
        bail!(
            "{} sends the request to {}. A login page can do this. The release site must be open to all",
            asked.host_str().unwrap_or("?"),
            response.url().host_str().unwrap_or("?"),
        );
    }
    let mut out = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        out.extend_from_slice(&chunk);
        if out.len() as u64 > max {
            bail!("{url} is too large");
        }
    }
    Ok(out)
}

/// Gets and checks the manifest of `version`. `hash` is the approved hash, if there is one.
async fn manifest(
    url: &str,
    version: &str,
    hash: Option<&[u8; 32]>,
) -> Result<(Manifest, Vec<u8>)> {
    let bytes = download(&file_url(url, Some(version), "manifest"), 1024 * 1024).await?;
    if let Some(h) = hash
        && manifest_hash(&bytes) != *h
    {
        bail!("the manifest of {version} is not the approved one");
    }
    let m = Manifest::open(&bytes, &PROJECT_KEY)?;
    if m.version != version {
        bail!("the manifest is for {}, not {version}", m.version);
    }
    Ok((m, bytes))
}

async fn send(stream: &mut (impl AsyncWrite + Unpin), kind: u8, body: &[u8]) -> Result<()> {
    stream.write_u8(kind).await?;
    stream.write_u32(body.len() as u32).await?;
    stream.write_all(body).await?;
    stream.flush().await?;
    Ok(())
}

async fn read_body(stream: &mut (impl AsyncRead + Unpin)) -> Result<Vec<u8>> {
    let len = stream.read_u32().await?;
    if len > 4 * 1024 * 1024 {
        bail!("the message is too large");
    }
    let mut body = vec![0; len as usize];
    stream.read_exact(&mut body).await?;
    Ok(body)
}

// ---- mushd ----

/// The files of `mushd` for the updater.
struct DaemonFiles {
    dir: PathBuf,
}

impl DaemonFiles {
    fn tried(&self) -> PathBuf {
        self.dir.join("update-tried")
    }
    fn failed(&self) -> Vec<String> {
        fs::read_to_string(self.dir.join("update-failed"))
            .unwrap_or_default()
            .lines()
            .map(String::from)
            .collect()
    }
    fn add_failed(&self, version: &str) {
        let mut list = self.failed();
        list.push(version.into());
        let _ = fs::write(self.dir.join("update-failed"), list.join("\n"));
    }
    /// After a start: did the last update work?
    fn check_last(&self) {
        let Ok(tried) = fs::read_to_string(self.tried()) else {
            return;
        };
        let tried = tried.trim();
        if tried == VERSION {
            tracing::info!("the update to {VERSION} worked");
        } else {
            tracing::warn!("the update to {tried} failed: the helper went back to {VERSION}");
            self.add_failed(tried);
        }
        let _ = fs::remove_file(self.tried());
        let _ = fs::remove_dir_all(self.dir.join("update"));
    }
}

/// True when all machines before this one in the order have `version`, are silent, or do not
/// update themselves (a daemon with no helper).
/// Machines with the tag `test` are first. A machine that failed stays on its old version,
/// so all machines after it wait: that stops a bad release.
fn my_turn(node: &Node, version: &str) -> bool {
    let r = node.roster();
    let me = node.key();
    let mut order: Vec<(&Key, bool)> = r
        .machines
        .iter()
        .filter(|(_, m)| m.state != mush_core::MachineState::Removed)
        .map(|(k, m)| (k, !m.tags.iter().any(|t| t == "test")))
        .collect();
    order.sort_by_key(|(k, later)| (*later, **k));
    let heard = node.heard();
    let now = now_ms();
    for (k, _) in order {
        if *k == me {
            return true;
        }
        let Some(h) = heard.get(k) else { continue };
        if !h.presence.manual
            && now.saturating_sub(h.at) < SILENT_MS
            && compare(&h.presence.version, version) == Ordering::Less
        {
            return false;
        }
    }
    true
}

async fn try_update(node: &Node, files: &DaemonFiles, socket: &str) -> Result<()> {
    let r = node.roster();
    let failed = files.failed();
    let Some((version, hash)) = release::newest(&r.releases, VERSION)
        .filter(|(v, _)| !failed.contains(v))
        .cloned()
    else {
        return Ok(());
    };
    if !my_turn(node, &version) {
        tracing::debug!("the update to {version} waits for other machines");
        return Ok(());
    }
    tracing::info!("update to {version}");
    let url = release_url(&r);
    let (m, manifest_bytes) = manifest(&url, &version, Some(&hash)).await?;
    let file = m
        .file(&build_target())
        .with_context(|| format!("release {version} has no file for {}", build_target()))?
        .clone();
    let name = format!("mush-{}{}", build_target(), std::env::consts::EXE_SUFFIX);
    let bytes = download(
        &file_url(&url, Some(&version), &name),
        MAX_FILE.min(file.size),
    )
    .await?;
    if bytes.len() as u64 != file.size || file_hash(&bytes) != file.hash {
        bail!("the file of {version} does not agree with the manifest");
    }
    let dir = files.dir.join("update");
    fs::create_dir_all(&dir)?;
    fs::write(dir.join(program_name(&version)), &bytes)?;
    fs::write(files.tried(), &version)?;
    let mut s = ipc::connect(socket).await?;
    let body = postcard::to_stdvec(&Install {
        version: version.clone(),
        manifest: manifest_bytes,
    })?;
    send(&mut s, INSTALL, &body).await?;
    let answer = String::from_utf8_lossy(&read_body(&mut s).await?).into_owned();
    if answer != "ok" {
        // The helper refused the file. Do not try the same version again.
        let _ = fs::remove_file(files.tried());
        files.add_failed(&version);
        bail!("the helper refused {version}: {answer}");
    }
    // The helper restarts `mushd` now.
    Ok(())
}

/// The task of `mushd` with a helper.
pub async fn run_daemon(node: Node, dir: PathBuf, socket: String) {
    let files = DaemonFiles { dir };
    files.check_last();
    while !node.is_synced() {
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    // Tell the helper that this version works. It ends a trial.
    match ipc::connect(&socket).await {
        Ok(mut s) => {
            let _ = send(&mut s, HEALTHY, VERSION.as_bytes()).await;
        }
        Err(e) => tracing::warn!("the helper does not answer: {e}"),
    }
    loop {
        tokio::time::sleep(Duration::from_secs(60)).await;
        if let Err(e) = try_update(&node, &files, &socket).await {
            tracing::warn!("{e:#}");
        }
    }
}

// ---- helper ----

/// The files of the helper for the updater.
pub struct HelperFiles {
    pub dir: PathBuf,
    pub daemon: PathBuf,
}

impl HelperFiles {
    fn trial(&self) -> PathBuf {
        self.dir.join("trial")
    }

    /// The version and the start time of the trial.
    fn read_trial(&self) -> Option<(String, u64)> {
        let text = fs::read_to_string(self.trial()).ok()?;
        let (v, t) = text.trim().split_once('\t')?;
        Some((v.into(), t.parse().ok()?))
    }
}

pub(crate) fn old(bin: &Path) -> PathBuf {
    bin.with_file_name(format!("mush.old{}", std::env::consts::EXE_SUFFIX))
}

/// Checks the new file and changes the program. `approved` comes from the roster of the helper.
pub fn install(files: &HelperFiles, approved: &[(String, [u8; 32])], ask: &[u8]) -> Result<()> {
    let ask: Install = postcard::from_bytes(ask)?;
    let hash = manifest_hash(&ask.manifest);
    if !approved
        .iter()
        .any(|(v, h)| *v == ask.version && *h == hash)
    {
        bail!("the owner did not approve this release");
    }
    let m = Manifest::open(&ask.manifest, &PROJECT_KEY)?;
    if m.version != ask.version || compare(&m.version, VERSION) != Ordering::Greater {
        bail!("{} is not newer than {VERSION}", m.version);
    }
    let file = m
        .file(&build_target())
        .context("no file for this computer")?;
    // `program_name` has only the checked version, so the path stays in the folder.
    let from = files.daemon.join("update").join(program_name(&m.version));
    let bytes = fs::read(&from).with_context(|| format!("cannot read {}", from.display()))?;
    if bytes.len() as u64 != file.size || file_hash(&bytes) != file.hash {
        bail!("the file does not agree with the manifest");
    }
    let bin = install::layout().bin;
    let new = bin.with_file_name(format!("mush.new{}", std::env::consts::EXE_SUFFIX));
    fs::write(&new, &bytes)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&new, fs::Permissions::from_mode(0o755))?;
    }
    // A file for a different CPU, or a damaged file, stops here.
    let out = std::process::Command::new(&new)
        .arg("--version")
        .output()
        .context("the new program does not start")?;
    let said = String::from_utf8_lossy(&out.stdout);
    if !out.status.success() || said.trim() != format!("mush {}", m.version) {
        let _ = fs::remove_file(&new);
        bail!("the new program says \"{}\"", said.trim());
    }
    let old = old(&bin);
    let _ = fs::remove_file(&old);
    fs::rename(&bin, &old)?;
    if let Err(e) = fs::rename(&new, &bin) {
        fs::rename(&old, &bin)?;
        return Err(e.into());
    }
    fs::write(files.trial(), format!("{}\t{}", m.version, now_ms() / 1000))?;
    tracing::info!("trial of {}: restart mushd", m.version);
    Ok(())
}

/// The new `mushd` works. The helper starts again, from the new file.
fn healthy(files: &HelperFiles, version: &str) {
    if let Some((v, _)) = files.read_trial()
        && v == version
    {
        let _ = fs::remove_file(files.trial());
        tracing::info!("mushd {version} is healthy. The helper starts again");
        // The service manager starts the helper again after a fault code.
        std::process::exit(3);
    }
}

/// Goes back to the old program if the trial took too long.
fn check_trial(files: &HelperFiles) {
    let bin = install::layout().bin;
    let old = old(&bin);
    match files.read_trial() {
        None => {
            // After a good trial, the old file is not necessary.
            if old.exists() && fs::remove_file(&old).is_ok() {
                tracing::info!("removed the old program");
            }
        }
        Some((version, start)) if now_ms() / 1000 > start + TRIAL_SECONDS => {
            tracing::error!("mushd {version} did not sync in {TRIAL_SECONDS} s. Go back");
            if old.exists() {
                let bad = bin.with_file_name(format!("mush.bad{}", std::env::consts::EXE_SUFFIX));
                let _ = fs::remove_file(&bad);
                if fs::rename(&bin, &bad)
                    .and_then(|_| fs::rename(&old, &bin))
                    .is_err()
                {
                    tracing::error!("cannot go back to the old program");
                    return;
                }
            }
            let _ = fs::remove_file(files.trial());
            if let Err(e) = install::restart_daemon() {
                tracing::error!("cannot restart mushd: {e:#}");
            }
            // The helper also runs from the old file again.
            std::process::exit(3);
        }
        Some(_) => {}
    }
}

pub async fn watch(files: std::sync::Arc<HelperFiles>) {
    loop {
        check_trial(&files);
        tokio::time::sleep(Duration::from_secs(15)).await;
    }
}

/// A request on the socket of the helper that is not a session.
pub async fn serve_helper(
    files: &HelperFiles,
    approved: impl FnOnce() -> Vec<(String, [u8; 32])>,
    kind: u8,
    mut r: impl AsyncRead + Unpin,
    mut w: impl AsyncWrite + Unpin,
) -> Result<()> {
    let body = read_body(&mut r).await?;
    match kind {
        INSTALL => {
            let result = install(files, &approved(), &body);
            let answer = match &result {
                Ok(()) => "ok".to_string(),
                Err(e) => format!("{e:#}"),
            };
            w.write_u32(answer.len() as u32).await?;
            w.write_all(answer.as_bytes()).await?;
            w.flush().await?;
            if result.is_ok() {
                install::restart_daemon()?;
            }
            result
        }
        HEALTHY => {
            healthy(files, &String::from_utf8_lossy(&body));
            Ok(())
        }
        k => bail!("unknown request {k}"),
    }
}

// ---- the owner ----

/// `mush release approve`: the owner approves a release for this mesh.
pub async fn approve(node: &Node, version: Option<String>) -> Result<()> {
    crate::owner::need(node, Caps::MANAGE)?;
    node.reach(3).await;
    let r = node.roster();
    let (version, m, hash) = find_release(&r, version).await?;
    if r.releases.iter().any(|(v, h)| *v == version && *h == hash) {
        println!("mush {version} is already approved.");
        return Ok(());
    }
    node.sign(Kind::ReleaseApprove {
        version: version.clone(),
        hash,
    })?;
    let targets: Vec<&str> = m.files.iter().map(|f| f.target.as_str()).collect();
    println!("Approved mush {version}, for {}.", targets.join(", "));
    println!("Machines with the tag `test` update first. Then the others, one after the other.");
    crate::owner::share(node).await;
    Ok(())
}

/// Downloads and checks the manifest of a release. `None` is the newest release.
async fn find_release(r: &Roster, version: Option<String>) -> Result<(String, Manifest, [u8; 32])> {
    let url = release_url(r);
    let version = match version {
        Some(v) => v,
        None => String::from_utf8(download(&file_url(&url, None, "latest"), 64).await?)?
            .trim()
            .to_string(),
    };
    let (m, bytes) = manifest(&url, &version, None).await?;
    Ok((version, m, manifest_hash(&bytes)))
}

/// For the portal: the version and the hash to approve.
#[cfg(feature = "portal")]
pub async fn check_release(node: &Node, version: Option<String>) -> Result<(String, [u8; 32])> {
    let (v, _, hash) = find_release(&node.roster(), version).await?;
    Ok((v, hash))
}

/// `mush release ls`: the approved versions, and the version of each machine.
pub async fn list(node: &Node) -> Result<()> {
    node.reach(3).await;
    let r = node.roster();
    let newest = release::newest(&r.releases, "0.0.0").map(|(v, _)| v.clone());
    match &newest {
        Some(v) => println!("Newest approved version: {v}"),
        None => println!("No version is approved."),
    }
    let heard = node.heard();
    for (k, m) in r
        .machines
        .iter()
        .filter(|(_, m)| m.state != mush_core::MachineState::Removed)
    {
        let version = heard
            .get(k)
            .map_or("?".to_string(), |h| h.presence.version.clone());
        let state = match &newest {
            Some(v) if compare(&version, v) != Ordering::Less => "current",
            Some(_) => "old",
            None => "",
        };
        println!("{:<20} {:<10} {state}", m.name, version);
    }
    Ok(())
}

// ---- the mush project ----

/// `mush release keygen`: a new release key. The file is secret.
pub fn keygen(out: &Path) -> Result<()> {
    if out.exists() {
        bail!("{} exists already", out.display());
    }
    let secret = mush_core::Secret::generate();
    let mut o = fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    use std::io::Write;
    o.open(out)?.write_all(secret.seed().as_slice())?;
    println!("public key: {}", secret.public());
    Ok(())
}

/// `mush release sign`: makes `manifest` in a folder with the files `mush-<target>[.exe]`.
pub fn sign(key: &Path, version: &str, dir: &Path) -> Result<()> {
    if release::parse_version(version).is_none() {
        bail!("{version} is not a version like 1.2.3");
    }
    let seed: [u8; 32] = fs::read(key)?
        .try_into()
        .map_err(|_| anyhow::anyhow!("the key file is not correct"))?;
    let secret = mush_core::Secret::from_seed(&seed);
    let mut files = Vec::new();
    for e in fs::read_dir(dir)? {
        let path = e?.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let Some(t) = name.strip_prefix("mush-") else {
            continue;
        };
        let t = t.strip_suffix(".exe").unwrap_or(t);
        let bytes = fs::read(&path)?;
        files.push(release::File {
            target: t.into(),
            size: bytes.len() as u64,
            hash: file_hash(&bytes),
        });
        println!("{t}: {} bytes", bytes.len());
    }
    if files.is_empty() {
        bail!("{} has no files mush-<target>", dir.display());
    }
    files.sort_by(|a, b| a.target.cmp(&b.target));
    let m = Manifest {
        version: version.into(),
        time: now_ms() / 1000,
        files,
    };
    let bytes = m.sign(&secret);
    fs::write(dir.join("manifest"), &bytes)?;
    println!(
        "manifest: {}",
        manifest_hash(&bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    );
    Ok(())
}
