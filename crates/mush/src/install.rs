//! `mush install` and `mush uninstall`: this computer becomes a machine with two services.
//!
//! - The helper runs as root or SYSTEM. It starts the sessions.
//! - `mushd` runs as an account with no rights (`mush`, `_mush` or LocalService). It talks to the network.
use crate::{Place, computer_name, owner::machine_code, sessions};
use anyhow::{Context, Result, bail};
use mush_net::{Dir, InviteToken, node::join_mesh};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

/// The places of an installation. They are fixed, so the updater and `uninstall` find them.
pub struct Layout {
    pub bin: PathBuf,
    /// A link in the PATH, on Linux and macOS.
    pub link: Option<PathBuf>,
    pub machine: PathBuf,
    pub helper: PathBuf,
    pub socket: String,
}

#[cfg(windows)]
pub fn layout() -> Layout {
    let env = |n: &str, d: &str| PathBuf::from(std::env::var_os(n).unwrap_or_else(|| d.into()));
    let data = env("ProgramData", r"C:\ProgramData").join("mush");
    Layout {
        bin: env("ProgramFiles", r"C:\Program Files").join(r"mush\mush.exe"),
        link: None,
        machine: data.join("machine"),
        helper: data.join("helper"),
        socket: r"\\.\pipe\mush-helper".into(),
    }
}

#[cfg(target_os = "macos")]
pub fn layout() -> Layout {
    let data = PathBuf::from("/Library/Application Support/mush");
    Layout {
        bin: "/usr/local/lib/mush/mush".into(),
        link: Some("/usr/local/bin/mush".into()),
        machine: data.join("machine"),
        helper: data.join("helper"),
        socket: "/var/run/mush/helper.sock".into(),
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
pub fn layout() -> Layout {
    Layout {
        bin: "/usr/local/lib/mush/mush".into(),
        link: Some("/usr/local/bin/mush".into()),
        machine: "/var/lib/mush/machine".into(),
        helper: "/var/lib/mush/helper".into(),
        socket: "/run/mush/helper.sock".into(),
    }
}

/// The name of the account of `mushd`.
#[cfg(target_os = "macos")]
const ACCOUNT: &str = "_mush";
#[cfg(all(unix, not(target_os = "macos")))]
const ACCOUNT: &str = "mush";
#[cfg(windows)]
const ACCOUNT: &str = r"NT AUTHORITY\LocalService";

pub(crate) fn run(program: &str, args: &[&str]) -> Result<String> {
    let out = Command::new(program)
        .args(args)
        .output()
        .with_context(|| format!("cannot start {program}"))?;
    if !out.status.success() {
        bail!(
            "`{program} {}` failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

#[cfg(unix)]
fn works(program: &str, args: &[&str]) -> bool {
    Command::new(program)
        .args(args)
        .output()
        .is_ok_and(|o| o.status.success())
}

pub struct Options {
    /// With no invite, only the program is installed.
    pub invite: Option<String>,
    pub name: Option<String>,
    /// The account for sessions with no account name.
    pub user: Option<String>,
    pub no_user: bool,
}

/// The person who started the installer, not root.
fn installer_account() -> Option<String> {
    #[cfg(unix)]
    {
        std::env::var("SUDO_USER")
            .ok()
            .filter(|u| !u.is_empty() && u != "root")
    }
    #[cfg(windows)]
    {
        // SYSTEM is not a person: a session as SYSTEM needs the right `root`.
        if mush_platform::can_change_user() {
            None
        } else {
            mush_platform::user_name()
        }
    }
}

pub async fn install(p: &Place, o: Options) -> Result<()> {
    if !mush_platform::is_admin() {
        bail!(if cfg!(windows) {
            "start PowerShell as administrator, then run the command again"
        } else {
            "run the command with sudo"
        });
    }
    let l = layout();
    let Some(invite) = o.invite else {
        return install_program(&l);
    };
    let token = InviteToken::parse(&invite)?;
    if l.machine.join("roster").exists() {
        bail!(
            "mush is already installed on this computer. To install it again, run `mush uninstall` first"
        );
    }
    let user = if o.no_user {
        None
    } else {
        o.user.or_else(installer_account)
    };
    copy_binary(&l)?;
    let ready = add_to_path(&l);
    make_account()?;
    make_folders(&l)?;
    {
        let dir = Dir::open(&l.machine)?;
        let name = o.name.unwrap_or_else(computer_name);
        join_mesh(&dir, &p.net(), &token, &name)
            .await
            .context("this computer is not in the mesh")?;
        let code = machine_code(&dir.key()?.public());
        let store = dir.roster()?.context("the roster is missing")?;
        println!("This computer is in the mesh \"{}\".", store.roster().name);
        println!("Check code: {code}");
    }
    give_to_account(&l.machine)?;
    sessions::setup(Dir::open(&l.helper)?, &l.machine, user.clone())?;
    services(&l)?;
    firewall(&l, true)?;
    match &user {
        Some(u) => println!("A session with no account name runs as \"{u}\"."),
        None => println!("A session with no account name needs the right `root`."),
    }
    if cfg!(windows) {
        println!("The services run. Remove them with `mush uninstall`, as administrator.");
    } else {
        println!("The services run. Remove them with `sudo mush uninstall`.");
    }
    // The machine works with no PATH, so this is only a warning.
    if let Err(e) = ready {
        eprintln!("`mush` is not in the PATH: {e:#}");
    }
    Ok(())
}

/// Installs no services and joins no mesh. The computer of an owner needs only the program.
fn install_program(l: &Layout) -> Result<()> {
    if l.machine.join("roster").exists() {
        // The updater installs only versions that the owner approved. Do not replace its program.
        add_to_path(l)?;
        println!("This computer is already a machine. Its program did not change.");
    } else {
        copy_binary(l)?;
        add_to_path(l)?;
        println!(
            "mush {} is in {}.",
            env!("CARGO_PKG_VERSION"),
            l.bin.display()
        );
        println!(
            "This computer is not a machine of a mesh. For that, use `mush install <invite>`."
        );
    }
    println!("Open a new terminal, then type `mush`.");
    Ok(())
}

pub fn uninstall(keep_data: bool) -> Result<()> {
    if !mush_platform::is_admin() {
        bail!("run the command as an administrator");
    }
    let l = layout();
    remove_services()?;
    #[cfg(feature = "names")]
    if let Err(e) = crate::resolver::clear() {
        eprintln!("The DNS setting for the names of the mesh stays: {e:#}");
    }
    #[cfg(all(feature = "portal", feature = "names"))]
    crate::door::clear();
    firewall(&l, false)?;
    #[cfg(unix)]
    {
        let socket = Path::new(&l.socket);
        let _ = fs::remove_file(socket);
        if let Some(dir) = socket.parent() {
            let _ = fs::remove_dir(dir);
        }
    }
    if !keep_data {
        for d in [&l.machine, &l.helper] {
            match fs::remove_dir_all(d) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                    return Err(e).with_context(|| format!("cannot remove {}", d.display()));
                }
                _ => {}
            }
        }
        if let Some(data) = l.machine.parent() {
            let _ = fs::remove_dir(data);
        }
        #[cfg(target_os = "macos")]
        let _ = fs::remove_dir_all("/Library/Logs/mush");
    }
    if let Some(link) = &l.link
        && fs::symlink_metadata(link).is_ok_and(|m| m.file_type().is_symlink())
    {
        fs::remove_file(link)?;
    }
    #[cfg(windows)]
    if let Some(dir) = l.bin.parent()
        && let Err(e) = mush_platform::search_path::remove(dir)
    {
        eprintln!("The folder {} stays in the PATH: {e}", dir.display());
    }
    let me = std::env::current_exe()
        .ok()
        .and_then(|p| fs::canonicalize(p).ok());
    if me.is_some() && me == fs::canonicalize(&l.bin).ok() {
        // Windows cannot remove a program that runs. Linux and macOS can.
        #[cfg(windows)]
        {
            mush_platform::remove_at_restart(&l.bin)?;
            if let Some(dir) = l.bin.parent() {
                mush_platform::remove_at_restart(dir)?;
            }
            println!("Windows removes {} at the next restart.", l.bin.display());
        }
        #[cfg(unix)]
        fs::remove_file(&l.bin)?;
    } else if l.bin.exists() {
        fs::remove_file(&l.bin)?;
    }
    if let Some(dir) = l.bin.parent() {
        let _ = fs::remove_dir(dir);
    }
    if !keep_data && let Err(e) = remove_account() {
        // macOS can refuse this to a process without "Full Disk Access". The account has no
        // shell and no password, so it is safe, and a new installation uses it again.
        eprintln!("The account {ACCOUNT} stays: {e:#}");
    }
    println!(
        "mush is removed{}.",
        if keep_data {
            ", but its data stays"
        } else {
            ""
        }
    );
    Ok(())
}

fn copy_binary(l: &Layout) -> Result<()> {
    let me = std::env::current_exe()?;
    let dir = l.bin.parent().context("a wrong path")?;
    fs::create_dir_all(dir)?;
    if fs::canonicalize(&me).ok() != fs::canonicalize(&l.bin).ok() {
        let new = l.bin.with_extension("new");
        fs::copy(&me, &new).with_context(|| format!("cannot write {}", new.display()))?;
        // Windows cannot replace a program that runs, but it can give it a new name.
        if cfg!(windows) && l.bin.exists() {
            let old = crate::update::old(&l.bin);
            let _ = fs::remove_file(&old);
            fs::rename(&l.bin, &old)?;
            if let Err(e) = fs::rename(&new, &l.bin) {
                fs::rename(&old, &l.bin)?;
                return Err(e.into());
            }
            // This fails while the old program runs. The next installation removes it.
            let _ = fs::remove_file(&old);
        } else {
            fs::rename(&new, &l.bin)?;
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&l.bin, fs::Permissions::from_mode(0o755))?;
    }
    Ok(())
}

/// A person can then type `mush`. Linux and macOS use a link in `/usr/local/bin`.
fn add_to_path(l: &Layout) -> Result<()> {
    #[cfg(unix)]
    if let Some(link) = &l.link {
        if let Some(d) = link.parent() {
            fs::create_dir_all(d)?;
        }
        let _ = fs::remove_file(link);
        std::os::unix::fs::symlink(&l.bin, link)
            .with_context(|| format!("cannot make the link {}", link.display()))?;
    }
    #[cfg(windows)]
    mush_platform::search_path::add(l.bin.parent().context("a wrong path")?)
        .context("cannot change the PATH")?;
    Ok(())
}

/// Starts `mushd` again, for example with a new program file.
pub fn restart_daemon() -> Result<()> {
    #[cfg(all(unix, not(target_os = "macos")))]
    run("systemctl", &["restart", "--no-block", "mushd.service"])?;
    #[cfg(target_os = "macos")]
    run("launchctl", &["kickstart", "-k", "system/dev.mush.daemon"])?;
    #[cfg(windows)]
    {
        mush_platform::service::stop_service(SERVICES[0])?;
        mush_platform::service::start(SERVICES[0])?;
    }
    Ok(())
}

// ---- Linux ----

#[cfg(all(unix, not(target_os = "macos")))]
fn make_account() -> Result<()> {
    if works("id", &["-u", ACCOUNT]) {
        return Ok(());
    }
    let shell = ["/usr/sbin/nologin", "/sbin/nologin"]
        .into_iter()
        .find(|s| Path::new(s).exists())
        .unwrap_or("/bin/false");
    if works("useradd", &["--help"]) {
        run(
            "useradd",
            &[
                "--system",
                "--user-group",
                "--home-dir",
                "/var/lib/mush",
                "--no-create-home",
                "--shell",
                shell,
                ACCOUNT,
            ],
        )?;
    } else {
        // BusyBox, for example Alpine.
        run("addgroup", &["-S", ACCOUNT])?;
        run(
            "adduser",
            &[
                "-S",
                "-D",
                "-H",
                "-h",
                "/var/lib/mush",
                "-s",
                shell,
                "-G",
                ACCOUNT,
                ACCOUNT,
            ],
        )?;
    }
    Ok(())
}

#[cfg(all(unix, not(target_os = "macos")))]
fn remove_account() -> Result<()> {
    if works("id", &["-u", ACCOUNT]) {
        if works("userdel", &["--help"]) {
            run("userdel", &[ACCOUNT])?;
        } else {
            run("deluser", &[ACCOUNT])?;
        }
    }
    // `userdel` removes the group of the same name, but not always.
    if works("getent", &["group", ACCOUNT]) {
        let _ = run("groupdel", &[ACCOUNT]);
    }
    Ok(())
}

#[cfg(all(unix, not(target_os = "macos")))]
fn services(l: &Layout) -> Result<()> {
    if !Path::new("/run/systemd/system").exists() {
        bail!(
            "this computer has no systemd. Start these two programs with your init system:\n  \
             {bin} --dir {h} helper --socket {s}\n  {bin} --dir {m} daemon --helper {s}  (as the account {ACCOUNT})",
            bin = l.bin.display(),
            h = l.helper.display(),
            m = l.machine.display(),
            s = l.socket
        );
    }
    let helper = format!(
        "[Unit]\nDescription=mush helper: starts sessions\nAfter=network.target\n\n\
         [Service]\nExecStart={bin} --dir {h} helper --socket {s}\nRestart=always\nRestartSec=2\n\
         RuntimeDirectory=mush\nRuntimeDirectoryMode=0755\nRuntimeDirectoryPreserve=yes\n\n\
         [Install]\nWantedBy=multi-user.target\n",
        bin = l.bin.display(),
        h = l.helper.display(),
        s = l.socket
    );
    let daemon = format!(
        "[Unit]\nDescription=mushd: keeps this machine in its mesh\n\
         After=network-online.target mush-helper.service\nWants=network-online.target mush-helper.service\n\n\
         [Service]\nUser={ACCOUNT}\nGroup={ACCOUNT}\nExecStart={bin} --dir {m} daemon --helper {s}\n\
         Restart=always\nRestartSec=2\nNoNewPrivileges=yes\nProtectSystem=full\nProtectHome=yes\nPrivateTmp=yes\n\
         AmbientCapabilities=CAP_NET_BIND_SERVICE\nCapabilityBoundingSet=CAP_NET_BIND_SERVICE\n\n\
         [Install]\nWantedBy=multi-user.target\n",
        bin = l.bin.display(),
        m = l.machine.display(),
        s = l.socket
    );
    fs::write("/etc/systemd/system/mush-helper.service", helper)?;
    fs::write("/etc/systemd/system/mushd.service", daemon)?;
    run("systemctl", &["daemon-reload"])?;
    run(
        "systemctl",
        &["enable", "--now", "mush-helper.service", "mushd.service"],
    )?;
    Ok(())
}

#[cfg(all(unix, not(target_os = "macos")))]
fn remove_services() -> Result<()> {
    if Path::new("/run/systemd/system").exists() {
        let _ = run(
            "systemctl",
            &["disable", "--now", "mushd.service", "mush-helper.service"],
        );
    }
    for f in ["mushd.service", "mush-helper.service"] {
        let path = Path::new("/etc/systemd/system").join(f);
        if path.exists() {
            fs::remove_file(path)?;
        }
    }
    if Path::new("/run/systemd/system").exists() {
        run("systemctl", &["daemon-reload"])?;
    }
    Ok(())
}

// ---- macOS ----

#[cfg(target_os = "macos")]
fn make_account() -> Result<()> {
    if works("dscl", &[".", "-read", &format!("/Users/{ACCOUNT}")]) {
        return Ok(());
    }
    let used = |kind: &str, key: &str| -> Result<Vec<u32>> {
        Ok(run("dscl", &[".", "-list", kind, key])?
            .lines()
            .filter_map(|l| l.split_whitespace().last()?.parse().ok())
            .collect())
    };
    let mut taken = used("/Users", "UniqueID")?;
    taken.extend(used("/Groups", "PrimaryGroupID")?);
    // Below 500 is for system accounts. They do not show at the login window.
    let id = (400..500)
        .rev()
        .find(|n| !taken.contains(n))
        .context("no free account number below 500")?
        .to_string();
    let group = format!("/Groups/{ACCOUNT}");
    let user = format!("/Users/{ACCOUNT}");
    for args in [
        vec![".", "-create", &group],
        vec![".", "-create", &group, "PrimaryGroupID", &id],
        vec![".", "-create", &group, "RealName", "mush daemon"],
        vec![".", "-create", &group, "Password", "*"],
        vec![".", "-create", &user],
        vec![".", "-create", &user, "UniqueID", &id],
        vec![".", "-create", &user, "PrimaryGroupID", &id],
        vec![".", "-create", &user, "UserShell", "/usr/bin/false"],
        vec![".", "-create", &user, "NFSHomeDirectory", "/var/empty"],
        vec![".", "-create", &user, "RealName", "mush daemon"],
        vec![".", "-create", &user, "Password", "*"],
        vec![".", "-create", &user, "IsHidden", "1"],
    ] {
        run("dscl", &args)?;
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn remove_account() -> Result<()> {
    for path in [format!("/Users/{ACCOUNT}"), format!("/Groups/{ACCOUNT}")] {
        if works("dscl", &[".", "-read", &path]) {
            run("dscl", &[".", "-delete", &path])?;
        }
    }
    Ok(())
}

#[cfg(target_os = "macos")]
const PLISTS: [(&str, &str); 2] = [
    (
        "dev.mush.helper",
        "/Library/LaunchDaemons/dev.mush.helper.plist",
    ),
    (
        "dev.mush.daemon",
        "/Library/LaunchDaemons/dev.mush.daemon.plist",
    ),
];

#[cfg(target_os = "macos")]
fn plist(label: &str, args: &[String], user: Option<&str>, log: &str) -> String {
    let esc = |s: &str| {
        s.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    };
    let args: String = args
        .iter()
        .map(|a| format!("<string>{}</string>", esc(a)))
        .collect();
    let user = user.map_or(String::new(), |u| {
        format!("<key>UserName</key><string>{u}</string>")
    });
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\"><dict><key>Label</key><string>{label}</string>\
         <key>ProgramArguments</key><array>{args}</array>{user}\
         <key>RunAtLoad</key><true/><key>KeepAlive</key><true/>\
         <key>StandardErrorPath</key><string>{log}</string></dict></plist>\n"
    )
}

#[cfg(target_os = "macos")]
fn services(l: &Layout) -> Result<()> {
    let bin = l.bin.display().to_string();
    let s = |x: &str| x.to_string();
    fs::create_dir_all("/Library/Logs/mush")?;
    // launchd opens the log as `_mush`, which cannot make a file in this folder.
    // Without the file, launchd stops with EX_CONFIG.
    fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open("/Library/Logs/mush/mushd.log")?;
    run("chown", &[ACCOUNT, "/Library/Logs/mush/mushd.log"])?;
    let helper = [
        bin.clone(),
        s("--dir"),
        l.helper.display().to_string(),
        s("helper"),
        s("--socket"),
        l.socket.clone(),
    ];
    let daemon = [
        bin,
        s("--dir"),
        l.machine.display().to_string(),
        s("daemon"),
        s("--helper"),
        l.socket.clone(),
    ];
    let texts = [
        plist(PLISTS[0].0, &helper, None, "/Library/Logs/mush/helper.log"),
        plist(
            PLISTS[1].0,
            &daemon,
            Some(ACCOUNT),
            "/Library/Logs/mush/mushd.log",
        ),
    ];
    for ((label, path), text) in PLISTS.iter().zip(texts) {
        let _ = run("launchctl", &["bootout", &format!("system/{label}")]);
        fs::write(path, text)?;
        run("launchctl", &["bootstrap", "system", path])?;
        // The helper must make the socket before `mushd` asks for a session.
        if *label == PLISTS[0].0 {
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn remove_services() -> Result<()> {
    for (label, path) in PLISTS.iter().rev() {
        let _ = run("launchctl", &["bootout", &format!("system/{label}")]);
        if Path::new(path).exists() {
            fs::remove_file(path)?;
        }
    }
    Ok(())
}

// ---- Linux and macOS ----

#[cfg(unix)]
fn account_ids() -> Result<(u32, u32)> {
    let id = |flag: &str| -> Result<u32> { Ok(run("id", &[flag, ACCOUNT])?.trim().parse()?) };
    Ok((id("-u")?, id("-g")?))
}

#[cfg(unix)]
fn make_folders(l: &Layout) -> Result<()> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    for d in [&l.machine, &l.helper] {
        if let Some(parent) = d.parent() {
            fs::create_dir_all(parent)?;
            fs::set_permissions(parent, fs::Permissions::from_mode(0o755))?;
        }
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(d)?;
    }
    Ok(())
}

#[cfg(unix)]
fn give_to_account(dir: &Path) -> Result<()> {
    let (uid, gid) = account_ids()?;
    let mut list = vec![dir.to_owned()];
    while let Some(p) = list.pop() {
        // `lchown`: a link must not move the change to a different file.
        std::os::unix::fs::lchown(&p, Some(uid), Some(gid))?;
        if fs::symlink_metadata(&p)?.is_dir() {
            for e in fs::read_dir(&p)? {
                list.push(e?.path());
            }
        }
    }
    Ok(())
}

#[cfg(unix)]
fn firewall(_: &Layout, _: bool) -> Result<()> {
    Ok(())
}

// ---- Windows ----

#[cfg(windows)]
const SERVICES: [&str; 2] = ["mushd", "mush-helper"];

#[cfg(windows)]
fn make_account() -> Result<()> {
    // `mushd` uses the built-in account LocalService.
    Ok(())
}

#[cfg(windows)]
fn remove_account() -> Result<()> {
    Ok(())
}

#[cfg(windows)]
fn make_folders(l: &Layout) -> Result<()> {
    // SYSTEM (S-1-5-18) and administrators (S-1-5-32-544) have all rights. LocalService
    // (S-1-5-19) can change the folder of `mushd`. Other accounts get nothing.
    let all = ["*S-1-5-18:(OI)(CI)F", "*S-1-5-32-544:(OI)(CI)F"];
    for (d, more) in [(&l.machine, Some("*S-1-5-19:(OI)(CI)M")), (&l.helper, None)] {
        fs::create_dir_all(d)?;
        let d = d.to_string_lossy();
        let mut args = vec![d.as_ref(), "/inheritance:r", "/grant:r"];
        args.extend(all);
        args.extend(more);
        run("icacls", &args)?;
    }
    Ok(())
}

#[cfg(windows)]
fn give_to_account(_: &Path) -> Result<()> {
    Ok(())
}

#[cfg(windows)]
fn services(l: &Layout) -> Result<()> {
    use mush_platform::service::{Service, install, start};
    let q = |p: &Path| format!("\"{}\"", p.display());
    let helper = format!(
        "{} --service mush-helper --dir {} helper --socket {}",
        q(&l.bin),
        q(&l.helper),
        l.socket
    );
    let daemon = format!(
        "{} --service mushd --dir {} daemon --helper {}",
        q(&l.bin),
        q(&l.machine),
        l.socket
    );
    install(&Service {
        name: SERVICES[1],
        display: "mush helper",
        description: "Starts the sessions that the owner of the mesh asks for, and installs the updates that the owner approved. Remove it with: mush uninstall",
        command_line: &helper,
        account: None,
        depends: &[],
    })?;
    install(&Service {
        name: SERVICES[0],
        display: "mushd",
        description: "Connects this computer to the mesh of its owner. Remove it with: mush uninstall",
        command_line: &daemon,
        account: Some(r"NT AUTHORITY\LocalService"),
        depends: &[SERVICES[1]],
    })?;
    start(SERVICES[1])?;
    start(SERVICES[0])?;
    Ok(())
}

#[cfg(windows)]
fn remove_services() -> Result<()> {
    for s in SERVICES {
        mush_platform::service::remove(s)
            .with_context(|| format!("cannot remove the service {s}"))?;
    }
    Ok(())
}

/// Windows can refuse a connection from the same LAN without a rule. The mesh uses QUIC, so
/// UDP is sufficient. The portal is on 127.0.0.1 and needs no rule.
#[cfg(windows)]
fn firewall(l: &Layout, add: bool) -> Result<()> {
    let program = format!("program={}", l.bin.display());
    let rule = ["advfirewall", "firewall"];
    // No rule is not an error.
    let _ = run("netsh", &[rule[0], rule[1], "delete", "rule", "name=mushd"]);
    if add {
        run(
            "netsh",
            &[
                rule[0],
                rule[1],
                "add",
                "rule",
                "name=mushd",
                "dir=in",
                "action=allow",
                "protocol=udp",
                &program,
                "enable=yes",
                "profile=any",
            ],
        )?;
    }
    Ok(())
}
