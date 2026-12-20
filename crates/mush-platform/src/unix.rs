//! Linux and macOS.
use crate::{Control, Run, Running};
use std::{
    ffi::{CStr, CString, OsStr},
    fs::File,
    io,
    mem::MaybeUninit,
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd},
        unix::{
            ffi::OsStrExt,
            process::{CommandExt, ExitStatusExt},
        },
    },
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    ptr,
    sync::{Arc, Mutex},
    time::Duration,
};

const PATH: &str = if cfg!(target_os = "macos") {
    "/opt/homebrew/bin:/usr/local/bin:/usr/local/sbin:/usr/bin:/bin:/usr/sbin:/sbin"
} else {
    "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin:/snap/bin"
};

struct Account {
    name: CString,
    uid: libc::uid_t,
    gid: libc::gid_t,
    home: PathBuf,
    shell: PathBuf,
}

/// Looks for an account by name, or for the account of this process.
fn account(name: Option<&str>) -> io::Result<Account> {
    let name = name.map(CString::new).transpose()?;
    let mut buf = vec![0 as libc::c_char; 16 * 1024];
    let mut entry = MaybeUninit::<libc::passwd>::uninit();
    let mut found = ptr::null_mut();
    // SAFETY: all pointers are valid for the call, and `buf.len()` is the size of the buffer.
    let code = unsafe {
        match &name {
            Some(n) => libc::getpwnam_r(
                n.as_ptr(),
                entry.as_mut_ptr(),
                buf.as_mut_ptr(),
                buf.len(),
                &mut found,
            ),
            None => libc::getpwuid_r(
                libc::geteuid(),
                entry.as_mut_ptr(),
                buf.as_mut_ptr(),
                buf.len(),
                &mut found,
            ),
        }
    };
    if code != 0 {
        return Err(io::Error::from_raw_os_error(code));
    }
    if found.is_null() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "this computer does not have the account",
        ));
    }
    // SAFETY: `found` is not null, so the entry is complete, and its texts are in `buf`.
    let (entry, text) = unsafe {
        let text = |p: *const libc::c_char| {
            if p.is_null() {
                c"".to_owned()
            } else {
                CStr::from_ptr(p).to_owned()
            }
        };
        let e = entry.assume_init();
        (e, [text(e.pw_name), text(e.pw_dir), text(e.pw_shell)])
    };
    let [name, home, shell] = text;
    let path = |c: CString, other: &str| {
        if c.is_empty() {
            other.into()
        } else {
            PathBuf::from(OsStr::from_bytes(c.as_bytes()))
        }
    };
    Ok(Account {
        name,
        uid: entry.pw_uid,
        gid: entry.pw_gid,
        home: path(home, "/"),
        shell: path(shell, "/bin/sh"),
    })
}

/// The groups of an account. The child cannot look for them, because that is not safe after `fork`.
fn groups(a: &Account) -> Vec<libc::gid_t> {
    let mut n: libc::c_int = 256;
    let mut list = vec![0 as libc::gid_t; n as usize];
    // SAFETY: `list` has `n` places. The types of the arguments are different on macOS.
    let code = unsafe {
        libc::getgrouplist(
            a.name.as_ptr(),
            a.gid as _,
            list.as_mut_ptr().cast(),
            &mut n,
        )
    };
    if code < 0 {
        return vec![a.gid];
    }
    // macOS permits 16 groups in this call.
    list.truncate((n.max(0) as usize).min(if cfg!(target_os = "macos") { 16 } else { 256 }));
    list
}

pub fn is_admin() -> bool {
    // SAFETY: this call always works.
    unsafe { libc::geteuid() == 0 }
}

/// Can this process start a process as a different account?
pub fn can_change_user() -> bool {
    is_admin()
}

/// The name of the account of this process.
pub fn user_name() -> Option<String> {
    account(None).ok().and_then(|a| a.name.into_string().ok())
}

pub struct Inner {
    /// The process group, until the process ended.
    group: Mutex<Option<libc::pid_t>>,
    terminal: Option<OwnedFd>,
}

impl Inner {
    pub fn resize(&self, cols: u16, rows: u16) {
        if let Some(t) = &self.terminal {
            let size = window(cols, rows);
            // SAFETY: the terminal is open, and `size` is valid for the call.
            unsafe { libc::ioctl(t.as_raw_fd(), libc::TIOCSWINSZ, &size) };
        }
    }

    fn signal(&self, signal: libc::c_int) -> bool {
        let group = self.group.lock().unwrap_or_else(|e| e.into_inner());
        // SAFETY: `wait` clears the number before the system can use it again.
        group.is_some_and(|g| unsafe { libc::killpg(g, signal) } == 0)
    }

    pub fn kill(self: &Arc<Self>) {
        if self.signal(libc::SIGHUP) {
            self.signal(libc::SIGTERM);
            let me = self.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_secs(3));
                me.signal(libc::SIGKILL);
            });
        }
    }
}

pub struct Exit {
    child: Child,
    inner: Arc<Inner>,
}

impl Exit {
    pub fn wait(mut self) -> i32 {
        // Wait, but keep the process number in use until `group` is empty.
        // SAFETY: the process is a child of this process, and `info` is valid for the call.
        unsafe {
            let mut info = MaybeUninit::<libc::siginfo_t>::zeroed();
            while libc::waitid(
                libc::P_PID,
                self.child.id(),
                info.as_mut_ptr(),
                libc::WEXITED | libc::WNOWAIT,
            ) != 0
                && io::Error::last_os_error().kind() == io::ErrorKind::Interrupted
            {}
        }
        *self.inner.group.lock().unwrap_or_else(|e| e.into_inner()) = None;
        match self.child.wait() {
            Ok(s) => s.code().unwrap_or_else(|| 128 + s.signal().unwrap_or(0)),
            Err(_) => -1,
        }
    }
}

fn window(cols: u16, rows: u16) -> libc::winsize {
    libc::winsize {
        ws_row: rows,
        ws_col: cols,
        ws_xpixel: 0,
        ws_ypixel: 0,
    }
}

/// Opens a terminal: the side of mush, and the side of the program.
fn open_terminal(cols: u16, rows: u16, owner: Option<&Account>) -> io::Result<(OwnedFd, OwnedFd)> {
    let (mut master, mut slave) = (-1, -1);
    let mut size = window(cols, rows);
    // SAFETY: the pointers are valid for the call. Null means "no name" and "default settings".
    let fds = unsafe {
        if libc::openpty(
            &mut master,
            &mut slave,
            ptr::null_mut(),
            ptr::null_mut(),
            &raw mut size,
        ) != 0
        {
            return Err(io::Error::last_os_error());
        }
        (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave))
    };
    // SAFETY: both descriptors are open.
    unsafe {
        libc::fcntl(master, libc::F_SETFD, libc::FD_CLOEXEC);
        libc::fcntl(slave, libc::F_SETFD, libc::FD_CLOEXEC);
        if let Some(a) = owner {
            libc::fchown(slave, a.uid, a.gid);
            libc::fchmod(slave, 0o600);
        }
    }
    Ok(fds)
}

pub fn start(run: &Run) -> io::Result<Running> {
    let account = account(run.user.as_deref())?;
    // SAFETY: this call always works.
    let change = (unsafe { libc::geteuid() } != account.uid).then(|| groups(&account));
    let mut c = match run.command.split_first() {
        Some((program, args)) => {
            let mut c = Command::new(program);
            c.args(args);
            c
        }
        None => {
            // A name that starts with `-` starts a login shell.
            let name = account.shell.file_name().unwrap_or(OsStr::new("sh"));
            let mut c = Command::new(&account.shell);
            c.arg0(
                [b"-", name.as_bytes()]
                    .map(OsStr::from_bytes)
                    .join(OsStr::new("")),
            );
            c
        }
    };
    let name = OsStr::from_bytes(account.name.as_bytes());
    c.env_clear()
        .env("HOME", &account.home)
        .env("USER", name)
        .env("LOGNAME", name)
        .env("SHELL", &account.shell)
        .env("PATH", PATH);
    if let Ok(lang) = std::env::var("LANG") {
        c.env("LANG", lang);
    }
    if run.window.is_some() {
        c.env("TERM", run.term.as_deref().unwrap_or("xterm-256color"));
    }
    match &run.dir {
        Some(d) => c.current_dir(d),
        None if account.home.is_dir() => c.current_dir(&account.home),
        None => c.current_dir(Path::new("/")),
    };

    let terminal = match run.window {
        Some((cols, rows)) => {
            let owner = change.is_some().then_some(&account);
            let (master, slave) = open_terminal(cols.max(1), rows.max(1), owner)?;
            c.stdin(slave.try_clone()?)
                .stdout(slave.try_clone()?)
                .stderr(slave);
            Some(master)
        }
        None => {
            c.stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            None
        }
    };
    let has_terminal = terminal.is_some();
    let (uid, gid) = (account.uid, account.gid);
    let check = |code: libc::c_int| {
        if code < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    };
    // SAFETY: between `fork` and `exec`, the closure makes only system calls and uses no memory.
    unsafe {
        c.pre_exec(move || {
            check(libc::setsid())?;
            if has_terminal {
                check(libc::ioctl(0, libc::TIOCSCTTY as _, 0))?;
            }
            if let Some(list) = &change {
                check(libc::setgroups(list.len() as _, list.as_ptr()))?;
                check(libc::setgid(gid))?;
                check(libc::setuid(uid))?;
            }
            Ok(())
        });
    }
    let mut child = c.spawn()?;
    // Close our copies of the program side, or the output never ends.
    drop(c);
    let group = Mutex::new(Some(child.id() as libc::pid_t));
    let (input, output, errors) = match &terminal {
        Some(t) => (File::from(t.try_clone()?), File::from(t.try_clone()?), None),
        None => {
            let missing = || io::Error::other("a pipe is missing");
            (
                File::from(OwnedFd::from(child.stdin.take().ok_or_else(missing)?)),
                File::from(OwnedFd::from(child.stdout.take().ok_or_else(missing)?)),
                Some(File::from(OwnedFd::from(
                    child.stderr.take().ok_or_else(missing)?,
                ))),
            )
        }
    };
    let inner = Arc::new(Inner { group, terminal });
    Ok(Running {
        input,
        output,
        errors,
        control: Control(inner.clone()),
        exit: crate::Exit(Exit { child, inner }),
    })
}

pub mod terminal {
    use super::*;
    use std::io::{IsTerminal, Read};

    pub fn is_terminal() -> bool {
        io::stdin().is_terminal() && io::stdout().is_terminal()
    }

    pub fn window_size() -> Option<(u16, u16)> {
        let mut s = window(0, 0);
        // SAFETY: `s` is valid for the call.
        let ok = unsafe { libc::ioctl(1, libc::TIOCGWINSZ, &mut s) } == 0;
        (ok && s.ws_col > 0).then_some((s.ws_col, s.ws_row))
    }

    /// Gives each key to the program immediately, until this value goes away.
    pub struct Raw(libc::termios);

    impl Raw {
        pub fn start() -> io::Result<Raw> {
            let mut old = MaybeUninit::uninit();
            // SAFETY: the pointers are valid, and `old` is complete after the first call.
            unsafe {
                if libc::tcgetattr(0, old.as_mut_ptr()) != 0 {
                    return Err(io::Error::last_os_error());
                }
                let old = old.assume_init();
                let mut raw = old;
                libc::cfmakeraw(&mut raw);
                if libc::tcsetattr(0, libc::TCSADRAIN, &raw) != 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(Raw(old))
            }
        }
    }

    impl Drop for Raw {
        fn drop(&mut self) {
            // SAFETY: the settings came from `tcgetattr`.
            unsafe { libc::tcsetattr(0, libc::TCSADRAIN, &self.0) };
        }
    }

    /// Reads keys from the terminal. This blocks.
    pub fn read_keys(buf: &mut [u8]) -> io::Result<usize> {
        io::stdin().lock().read(buf)
    }
}
