//! Windows.
use crate::{Control, Run, Running};
use std::{
    ffi::c_void,
    io, mem,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr,
    sync::{Arc, Mutex},
};
use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};
use windows_sys::Win32::{
    Foundation::{
        HANDLE, HANDLE_FLAG_INHERIT, LUID, LocalFree, SetHandleInformation, WAIT_OBJECT_0,
    },
    Security::{
        Authentication::Identity::{
            KERB_S4U_LOGON, KerbS4ULogon, LSA_STRING, LsaConnectUntrusted,
            LsaDeregisterLogonProcess, LsaFreeReturnBuffer, LsaLogonUser,
            LsaLookupAuthenticationPackage, LsaNtStatusToWinError, SECURITY_LOGON_TYPE,
        },
        Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1},
        CheckTokenMembership, CreateWellKnownSid, DuplicateTokenEx, GetTokenInformation,
        IsWellKnownSid, PSECURITY_DESCRIPTOR, QUOTA_LIMITS, SECURITY_ATTRIBUTES,
        SecurityImpersonation, TOKEN_ALL_ACCESS, TOKEN_QUERY, TOKEN_SOURCE, TOKEN_USER,
        TokenPrimary, TokenUser, WinBuiltinAdministratorsSid, WinLocalSystemSid,
    },
    System::{
        Console::{COORD, ClosePseudoConsole, CreatePseudoConsole, HPCON, ResizePseudoConsole},
        Environment::{CreateEnvironmentBlock, DestroyEnvironmentBlock},
        JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
            SetInformationJobObject, TerminateJobObject,
        },
        Pipes::CreatePipe,
        RemoteDesktop::{
            WTS_CURRENT_SERVER_HANDLE, WTS_SESSION_INFOW, WTSEnumerateSessionsW, WTSFreeMemory,
            WTSQuerySessionInformationW, WTSQueryUserToken, WTSUserName,
        },
        Threading::{
            CREATE_NO_WINDOW, CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, CreateProcessAsUserW,
            DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT, GetCurrentProcess,
            GetExitCodeProcess, INFINITE, InitializeProcThreadAttributeList, OpenProcessToken,
            PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE,
            PROCESS_INFORMATION, ResumeThread, STARTF_USESTDHANDLES, STARTUPINFOEXW,
            TerminateProcess, UpdateProcThreadAttribute, WaitForSingleObject,
        },
    },
    UI::Shell::{GetUserProfileDirectoryW, LoadUserProfileW, PROFILEINFOW},
};

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn check(ok: i32) -> io::Result<()> {
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn nt(status: i32) -> io::Result<()> {
    if status >= 0 {
        return Ok(());
    }
    // SAFETY: this changes only a number.
    Err(io::Error::from_raw_os_error(
        unsafe { LsaNtStatusToWinError(status) } as i32,
    ))
}

/// # Safety
/// `h` must be an open handle with no other owner.
unsafe fn own(h: HANDLE) -> OwnedHandle {
    // SAFETY: the caller promises it.
    unsafe { OwnedHandle::from_raw_handle(h) }
}

// ---- accounts ----

fn my_token(access: u32) -> io::Result<OwnedHandle> {
    let mut t = ptr::null_mut();
    // SAFETY: `t` is valid for the call, and the new handle has no other owner.
    unsafe {
        check(OpenProcessToken(GetCurrentProcess(), access, &mut t))?;
        Ok(own(t))
    }
}

pub fn is_admin() -> bool {
    // An elevated token is not enough: a service account can be elevated with no administrator
    // group. A group that UAC removed is "deny only", and `CheckTokenMembership` does not count it.
    let mut sid = [0u64; 12];
    let mut size = size_of_val(&sid) as u32;
    let mut member = 0;
    // SAFETY: `sid` has `size` bytes. A null token means the token of this thread or process.
    let admin = unsafe {
        CreateWellKnownSid(
            WinBuiltinAdministratorsSid,
            ptr::null_mut(),
            sid.as_mut_ptr().cast(),
            &mut size,
        ) != 0
            && CheckTokenMembership(ptr::null_mut(), sid.as_mut_ptr().cast(), &mut member) != 0
            && member != 0
    };
    admin || can_change_user()
}

/// Can this process start a process as a different account? On Windows, only SYSTEM can.
pub fn can_change_user() -> bool {
    let Ok(t) = my_token(TOKEN_QUERY) else {
        return false;
    };
    let mut user = [0u64; 32];
    let mut size = size_of_val(&user) as u32;
    // SAFETY: `user` has `size` bytes and the alignment of the structure. The ID is inside it.
    unsafe {
        GetTokenInformation(
            t.as_raw_handle(),
            TokenUser,
            user.as_mut_ptr().cast(),
            size,
            &mut size,
        ) != 0
            && IsWellKnownSid(
                (*user.as_ptr().cast::<TOKEN_USER>()).User.Sid,
                WinLocalSystemSid,
            ) != 0
    }
}

/// The name of the account of this process.
pub fn user_name() -> Option<String> {
    std::env::var("USERNAME").ok()
}

/// The token of an account that is signed in, also with a locked screen.
/// For an administrator, this is the token with no administrator rights.
fn signed_in(user: &str) -> Option<OwnedHandle> {
    let mut list: *mut WTS_SESSION_INFOW = ptr::null_mut();
    let mut n = 0;
    // SAFETY: the pointers are valid. The list has `n` entries, and this function frees it.
    unsafe {
        if WTSEnumerateSessionsW(WTS_CURRENT_SERVER_HANDLE, 0, 1, &mut list, &mut n) == 0 {
            return None;
        }
        let ids: Vec<u32> = std::slice::from_raw_parts(list, n as usize)
            .iter()
            .map(|s| s.SessionId)
            .collect();
        WTSFreeMemory(list.cast());
        ids.into_iter().find_map(|id| {
            let (mut text, mut bytes) = (ptr::null_mut::<u16>(), 0);
            if WTSQuerySessionInformationW(
                WTS_CURRENT_SERVER_HANDLE,
                id,
                WTSUserName,
                (&raw mut text).cast(),
                &mut bytes,
            ) == 0
            {
                return None;
            }
            let name = std::slice::from_raw_parts(text, bytes as usize / 2);
            let name = String::from_utf16_lossy(name.split(|c| *c == 0).next().unwrap_or(&[]));
            WTSFreeMemory(text.cast());
            let mut t = ptr::null_mut();
            (name.eq_ignore_ascii_case(user) && WTSQueryUserToken(id, &mut t) != 0).then(|| own(t))
        })
    }
}

/// A token for an account that is not signed in. Windows needs no password for this from SYSTEM,
/// but the token cannot open network shares or files with user encryption.
fn without_password(user: &str) -> io::Result<OwnedHandle> {
    let text = |s: &'static str| LSA_STRING {
        Length: s.len() as u16,
        MaximumLength: s.len() as u16,
        Buffer: s.as_ptr() as *mut _,
    };
    // One block: the request, and then the two texts.
    let name: Vec<u16> = user.encode_utf16().collect();
    let domain: Vec<u16> = ".".encode_utf16().collect();
    let head = size_of::<KERB_S4U_LOGON>();
    let mut block = vec![0u64; (head + 2 * (name.len() + domain.len())).div_ceil(8)];
    let total = (head + 2 * (name.len() + domain.len())) as u32;
    // SAFETY: the block has room for the request and the texts. Each pointer is valid for its call.
    // The LSA handle and the returned buffer are freed one time.
    unsafe {
        let base = block.as_mut_ptr().cast::<u8>();
        let at_name = base.add(head).cast::<u16>();
        ptr::copy_nonoverlapping(name.as_ptr(), at_name, name.len());
        let at_domain = at_name.add(name.len());
        ptr::copy_nonoverlapping(domain.as_ptr(), at_domain, domain.len());
        let request = &mut *base.cast::<KERB_S4U_LOGON>();
        // The number is the same for Kerberos and for the local accounts.
        request.MessageType = KerbS4ULogon;
        request.ClientUpn.Length = 2 * name.len() as u16;
        request.ClientUpn.MaximumLength = request.ClientUpn.Length;
        request.ClientUpn.Buffer = at_name;
        request.ClientRealm.Length = 2 * domain.len() as u16;
        request.ClientRealm.MaximumLength = request.ClientRealm.Length;
        request.ClientRealm.Buffer = at_domain;

        let mut lsa = ptr::null_mut();
        nt(LsaConnectUntrusted(&mut lsa))?;
        let result = (|| {
            let mut package = 0;
            nt(LsaLookupAuthenticationPackage(
                lsa,
                &text("MICROSOFT_AUTHENTICATION_PACKAGE_V1_0"),
                &mut package,
            ))?;
            let mut source: TOKEN_SOURCE = mem::zeroed();
            for (to, from) in source.SourceName.iter_mut().zip(b"mush") {
                *to = *from as _;
            }
            let (mut profile, mut size) = (ptr::null_mut(), 0);
            let mut id: LUID = mem::zeroed();
            let mut token = ptr::null_mut();
            let mut quota: QUOTA_LIMITS = mem::zeroed();
            let mut sub = 0;
            nt(LsaLogonUser(
                lsa,
                &text("mush"),
                SECURITY_LOGON_TYPE(3), // A network logon
                package,
                base.cast_const().cast(),
                total,
                ptr::null(),
                &source,
                &mut profile,
                &mut size,
                &mut id,
                &mut token,
                &mut quota,
                &mut sub,
            ))?;
            if !profile.is_null() {
                LsaFreeReturnBuffer(profile);
            }
            let token = own(token);
            let mut primary = ptr::null_mut();
            check(DuplicateTokenEx(
                token.as_raw_handle(),
                TOKEN_ALL_ACCESS,
                ptr::null(),
                SecurityImpersonation,
                TokenPrimary,
                &mut primary,
            ))?;
            Ok(own(primary))
        })();
        LsaDeregisterLogonProcess(lsa);
        result
    }
}

struct Account {
    token: OwnedHandle,
    /// `None` uses the desktop of this process.
    desktop: Option<&'static str>,
}

fn account(user: Option<&str>) -> io::Result<Account> {
    let Some(user) = user else {
        return Ok(Account {
            token: my_token(TOKEN_ALL_ACCESS)?,
            desktop: None,
        });
    };
    if let Some(token) = signed_in(user) {
        return Ok(Account {
            token,
            desktop: Some("winsta0\\default"),
        });
    }
    let token = without_password(user)?;
    let mut name = wide(user);
    // SAFETY: the structure contains only numbers and pointers. `name` is valid for the call.
    unsafe {
        let mut p: PROFILEINFOW = mem::zeroed();
        p.dwSize = size_of::<PROFILEINFOW>() as u32;
        p.dwFlags = 1; // No error window.
        p.lpUserName = name.as_mut_ptr();
        // With no profile, the programs of the account still start.
        let _ = LoadUserProfileW(token.as_raw_handle(), &mut p);
    }
    // An empty text gives the account its own desktop, because it has no rights on the one of SYSTEM.
    Ok(Account {
        token,
        desktop: Some(""),
    })
}

fn home(token: &OwnedHandle) -> Option<String> {
    let mut buf = [0u16; 1024];
    let mut n = buf.len() as u32;
    // SAFETY: `buf` has `n` characters.
    let ok = unsafe { GetUserProfileDirectoryW(token.as_raw_handle(), buf.as_mut_ptr(), &mut n) };
    (ok != 0).then(|| String::from_utf16_lossy(buf.split(|c| *c == 0).next().unwrap_or(&[])))
}

// ---- processes ----

struct Console(Mutex<Option<HPCON>>);

impl Console {
    fn close(&self) {
        if let Some(h) = self.0.lock().unwrap_or_else(|e| e.into_inner()).take() {
            // SAFETY: `take` makes this the only close.
            unsafe { ClosePseudoConsole(h) };
        }
    }
}

impl Drop for Console {
    fn drop(&mut self) {
        self.close();
    }
}

pub struct Inner {
    console: Option<Console>,
    job: OwnedHandle,
}

fn coord(cols: u16, rows: u16) -> COORD {
    let c = |v: u16| i16::try_from(v.max(1)).unwrap_or(i16::MAX);
    COORD {
        X: c(cols),
        Y: c(rows),
    }
}

impl Inner {
    pub fn resize(&self, cols: u16, rows: u16) {
        if let Some(c) = &self.console
            && let Some(h) = *c.0.lock().unwrap_or_else(|e| e.into_inner())
        {
            // SAFETY: the lock keeps the console open during the call.
            unsafe { ResizePseudoConsole(h, coord(cols, rows)) };
        }
    }

    pub fn kill(&self) {
        // SAFETY: the job is open.
        unsafe { TerminateJobObject(self.job.as_raw_handle(), 1) };
    }
}

pub struct Exit {
    process: OwnedHandle,
    inner: Arc<Inner>,
}

impl Exit {
    pub fn wait(self) -> i32 {
        let mut code = 0;
        // SAFETY: the process handle is open, and `code` is valid for the call.
        let ok = unsafe {
            WaitForSingleObject(self.process.as_raw_handle(), INFINITE) == WAIT_OBJECT_0
                && GetExitCodeProcess(self.process.as_raw_handle(), &mut code) != 0
        };
        if let Some(c) = &self.inner.console {
            // This sends the last output and then ends it.
            c.close();
        }
        if ok { code as i32 } else { -1 }
    }
}

fn pipe() -> io::Result<(OwnedHandle, OwnedHandle)> {
    let (mut r, mut w) = (ptr::null_mut(), ptr::null_mut());
    // SAFETY: the pointers are valid, and the new handles have no other owner.
    unsafe {
        check(CreatePipe(&mut r, &mut w, ptr::null(), 0))?;
        Ok((own(r), own(w)))
    }
}

/// A group of processes that stops when the last handle closes.
fn job() -> io::Result<OwnedHandle> {
    // SAFETY: the structure contains only numbers. Its size is correct.
    unsafe {
        let j = CreateJobObjectW(ptr::null(), ptr::null());
        if j.is_null() {
            return Err(io::Error::last_os_error());
        }
        let j = own(j);
        let mut l: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = mem::zeroed();
        l.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        check(SetInformationJobObject(
            j.as_raw_handle(),
            JobObjectExtendedLimitInformation,
            (&raw const l).cast(),
            size_of_val(&l) as u32,
        ))?;
        Ok(j)
    }
}

/// The list with one attribute for a new process.
struct Attribute(Vec<usize>);

impl Attribute {
    /// # Safety
    /// The value must be correct for the attribute, and valid until the process starts.
    unsafe fn new(kind: u32, value: *const c_void, size: usize) -> io::Result<Attribute> {
        let mut bytes = 0;
        // SAFETY: the first call only asks for the size. The memory then has this size.
        unsafe {
            InitializeProcThreadAttributeList(ptr::null_mut(), 1, 0, &mut bytes);
            let mut a = vec![0usize; bytes.div_ceil(size_of::<usize>())];
            check(InitializeProcThreadAttributeList(
                a.as_mut_ptr().cast(),
                1,
                0,
                &mut bytes,
            ))?;
            let mut a = Attribute(a);
            check(UpdateProcThreadAttribute(
                a.0.as_mut_ptr().cast(),
                0,
                kind as usize,
                value,
                size,
                ptr::null_mut(),
                ptr::null(),
            ))?;
            Ok(a)
        }
    }
}

impl Drop for Attribute {
    fn drop(&mut self) {
        // SAFETY: the list is initialized, and this is its only end.
        unsafe { DeleteProcThreadAttributeList(self.0.as_mut_ptr().cast()) };
    }
}

/// One argument in the form that `CommandLineToArgvW` reads.
fn quote(arg: &str) -> String {
    if !arg.is_empty() && !arg.contains([' ', '\t', '\n', '"']) {
        return arg.into();
    }
    let mut out = String::from('"');
    let mut slashes = 0;
    for c in arg.chars() {
        match c {
            '\\' => slashes += 1,
            '"' => {
                // Each `\` before a quote needs a second one, and the quote needs one.
                out.extend(std::iter::repeat_n('\\', slashes + 1));
                slashes = 0;
            }
            _ => slashes = 0,
        }
        out.push(c);
    }
    out.extend(std::iter::repeat_n('\\', slashes));
    out.push('"');
    out
}

fn command_line(command: &[String]) -> String {
    let Some(program) = command.first() else {
        return "powershell.exe -NoLogo".into();
    };
    let name = program
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or("")
        .to_lowercase();
    if matches!(name.as_str(), "cmd" | "cmd.exe") {
        // `cmd` does not use the normal rules for quotes, so it gets the text with no change.
        return [quote(program)]
            .into_iter()
            .chain(command[1..].iter().cloned())
            .collect::<Vec<_>>()
            .join(" ");
    }
    command
        .iter()
        .map(|a| quote(a))
        .collect::<Vec<_>>()
        .join(" ")
}

struct Environment(*mut c_void);

impl Drop for Environment {
    fn drop(&mut self) {
        // SAFETY: the block came from `CreateEnvironmentBlock`.
        unsafe { DestroyEnvironmentBlock(self.0) };
    }
}

pub fn start(run: &Run) -> io::Result<Running> {
    let account = account(run.user.as_deref())?;
    let mut line = wide(&command_line(&run.command));
    let mut desktop = account.desktop.map(wide);
    let dir = run
        .dir
        .clone()
        .or_else(|| home(&account.token))
        .filter(|d| run.dir.is_some() || std::path::Path::new(d).is_dir());
    let dir = wide(dir.as_deref().unwrap_or("C:\\"));
    let (in_read, in_write) = pipe()?;
    let (out_read, out_write) = pipe()?;
    let mut errors = None;
    let mut handles: Vec<HANDLE> = vec![];
    let mut console = None;

    // SAFETY: each handle is open until after the process starts. The structures contain only
    // numbers and pointers, so zero is correct for them. All buffers live longer than the call.
    unsafe {
        let attribute = match run.window {
            Some((cols, rows)) => {
                let mut h: HPCON = 0;
                let code = CreatePseudoConsole(
                    coord(cols, rows),
                    in_read.as_raw_handle(),
                    out_write.as_raw_handle(),
                    0,
                    &mut h,
                );
                if code < 0 {
                    return Err(io::Error::from_raw_os_error(code));
                }
                console = Some(Console(Mutex::new(Some(h))));
                // For this attribute, the value is the handle and not a pointer to it.
                Attribute::new(
                    PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE,
                    h as *const c_void,
                    size_of::<HPCON>(),
                )?
            }
            None => {
                let (r, w) = pipe()?;
                handles = vec![
                    in_read.as_raw_handle(),
                    out_write.as_raw_handle(),
                    w.as_raw_handle(),
                ];
                errors = Some((r, w));
                for h in &handles {
                    check(SetHandleInformation(
                        *h,
                        HANDLE_FLAG_INHERIT,
                        HANDLE_FLAG_INHERIT,
                    ))?;
                }
                // The process inherits only these three handles.
                Attribute::new(
                    PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
                    handles.as_ptr().cast(),
                    size_of_val(handles.as_slice()),
                )?
            }
        };
        let mut s: STARTUPINFOEXW = mem::zeroed();
        s.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
        // With a console, the handles are empty. If not, the process uses the handles of mush.
        s.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        if let [i, o, e] = handles[..] {
            (
                s.StartupInfo.hStdInput,
                s.StartupInfo.hStdOutput,
                s.StartupInfo.hStdError,
            ) = (i, o, e);
        }
        if let Some(d) = &mut desktop {
            s.StartupInfo.lpDesktop = d.as_mut_ptr();
        }
        s.lpAttributeList = attribute.0.as_ptr().cast_mut().cast();
        let mut env = ptr::null_mut();
        check(CreateEnvironmentBlock(
            &mut env,
            account.token.as_raw_handle(),
            0,
        ))?;
        let env = Environment(env);
        let job = job()?;
        let mut info: PROCESS_INFORMATION = mem::zeroed();
        let window = if run.window.is_some() {
            0
        } else {
            CREATE_NO_WINDOW
        };
        check(CreateProcessAsUserW(
            account.token.as_raw_handle(),
            ptr::null(),
            line.as_mut_ptr(),
            ptr::null(),
            ptr::null(),
            i32::from(run.window.is_none()),
            EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT | CREATE_SUSPENDED | window,
            env.0,
            dir.as_ptr(),
            &s.StartupInfo,
            &mut info,
        ))?;
        let (process, thread) = (own(info.hProcess), own(info.hThread));
        // The process starts only after it is in the job, so it cannot start a child outside.
        if AssignProcessToJobObject(job.as_raw_handle(), process.as_raw_handle()) == 0
            || ResumeThread(thread.as_raw_handle()) == u32::MAX
        {
            let e = io::Error::last_os_error();
            TerminateProcess(process.as_raw_handle(), 1);
            return Err(e);
        }
        let inner = Arc::new(Inner { console, job });
        Ok(Running {
            input: in_write.into(),
            output: out_read.into(),
            errors: errors.map(|(r, _)| r.into()),
            control: Control(inner.clone()),
            exit: crate::Exit(Exit { process, inner }),
        })
    }
}

// ---- the pipe of the helper ----

/// Opens one instance of a named pipe. SYSTEM and administrators have all rights on it, and
/// Windows services can read and write. The caller must be in a tokio runtime.
pub fn pipe_server(path: &str, first: bool) -> io::Result<NamedPipeServer> {
    let text = wide("D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GA;;;OW)(A;;GRGW;;;SU)");
    let mut d: PSECURITY_DESCRIPTOR = ptr::null_mut();
    // SAFETY: the text ends with 0. The descriptor is valid until `LocalFree`, after its use.
    unsafe {
        check(ConvertStringSecurityDescriptorToSecurityDescriptorW(
            text.as_ptr(),
            SDDL_REVISION_1,
            &mut d,
            ptr::null_mut(),
        ))?;
        let mut a = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: d,
            bInheritHandle: 0,
        };
        let r = ServerOptions::new()
            .first_pipe_instance(first)
            .create_with_security_attributes_raw(path, (&raw mut a).cast());
        LocalFree(d);
        r
    }
}

pub mod terminal {
    use super::*;
    use std::io::IsTerminal;
    use windows_sys::Win32::System::Console::{
        CONSOLE_SCREEN_BUFFER_INFO, DISABLE_NEWLINE_AUTO_RETURN, ENABLE_PROCESSED_OUTPUT,
        ENABLE_VIRTUAL_TERMINAL_INPUT, ENABLE_VIRTUAL_TERMINAL_PROCESSING, GetConsoleMode,
        GetConsoleOutputCP, GetConsoleScreenBufferInfo, GetStdHandle, ReadConsoleW,
        STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, SetConsoleMode, SetConsoleOutputCP,
    };

    pub fn is_terminal() -> bool {
        io::stdin().is_terminal() && io::stdout().is_terminal()
    }

    pub fn window_size() -> Option<(u16, u16)> {
        // SAFETY: the structure is valid for the call.
        unsafe {
            let mut i: CONSOLE_SCREEN_BUFFER_INFO = mem::zeroed();
            if GetConsoleScreenBufferInfo(GetStdHandle(STD_OUTPUT_HANDLE), &mut i) == 0 {
                return None;
            }
            let w = i.srWindow;
            Some(((w.Right - w.Left + 1) as u16, (w.Bottom - w.Top + 1) as u16))
        }
    }

    /// Gives each key to the program immediately, until this value goes away.
    pub struct Raw {
        input: u32,
        output: u32,
        page: u32,
    }

    impl Raw {
        pub fn start() -> io::Result<Raw> {
            let mut old = Raw {
                input: 0,
                output: 0,
                page: 0,
            };
            // SAFETY: the pointers are valid for the calls.
            unsafe {
                let (i, o) = (
                    GetStdHandle(STD_INPUT_HANDLE),
                    GetStdHandle(STD_OUTPUT_HANDLE),
                );
                check(GetConsoleMode(i, &mut old.input))?;
                check(GetConsoleMode(o, &mut old.output))?;
                old.page = GetConsoleOutputCP();
                check(SetConsoleMode(i, ENABLE_VIRTUAL_TERMINAL_INPUT))?;
                SetConsoleMode(
                    o,
                    ENABLE_PROCESSED_OUTPUT
                        | ENABLE_VIRTUAL_TERMINAL_PROCESSING
                        | DISABLE_NEWLINE_AUTO_RETURN
                        | old.output,
                );
                SetConsoleOutputCP(65001);
            }
            Ok(old)
        }
    }

    impl Drop for Raw {
        fn drop(&mut self) {
            // SAFETY: these calls change only the settings of the console.
            unsafe {
                SetConsoleMode(GetStdHandle(STD_INPUT_HANDLE), self.input);
                SetConsoleMode(GetStdHandle(STD_OUTPUT_HANDLE), self.output);
                SetConsoleOutputCP(self.page);
            }
        }
    }

    /// Reads keys from the terminal. This blocks.
    /// The standard library is not correct here: for it, Ctrl+Z is the end of the input.
    pub fn read_keys(buf: &mut [u8]) -> io::Result<usize> {
        let mut keys = [0u16; 512];
        let max = (buf.len() / 3).min(keys.len() - 1);
        let mut n = 0;
        // SAFETY: `keys` has more than `max` characters.
        unsafe {
            let h = GetStdHandle(STD_INPUT_HANDLE);
            check(ReadConsoleW(
                h,
                keys.as_mut_ptr().cast(),
                max as u32,
                &mut n,
                ptr::null(),
            ))?;
            let last = n.checked_sub(1).map(|i| keys[i as usize]);
            if last.is_some_and(|c| (0xD800..0xDC00).contains(&c)) {
                // The second half of one character.
                let mut more = 0;
                let at = keys.as_mut_ptr().add(n as usize);
                check(ReadConsoleW(h, at.cast(), 1, &mut more, ptr::null()))?;
                n += more;
            }
        }
        let text = String::from_utf16_lossy(&keys[..n as usize]);
        let n = text.len().min(buf.len());
        buf[..n].copy_from_slice(&text.as_bytes()[..n]);
        Ok(n)
    }
}

/// Removes a file that runs now: Windows removes it at the next start of the computer.
pub fn remove_at_restart(path: &std::path::Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{MOVEFILE_DELAY_UNTIL_REBOOT, MoveFileExW};
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    // SAFETY: the path ends with 0. A null target means "remove". This needs administrator rights.
    if unsafe { MoveFileExW(wide.as_ptr(), ptr::null(), MOVEFILE_DELAY_UNTIL_REBOOT) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::quote;

    #[test]
    fn arguments_have_correct_quotes() {
        for (arg, wanted) in [
            ("abc", "abc"),
            ("", "\"\""),
            ("a b", "\"a b\""),
            ("a\"b", "\"a\\\"b\""),
            ("a\\\"b", "\"a\\\\\\\"b\""),
            ("a b\\", "\"a b\\\\\""),
            ("a\\b", "a\\b"),
        ] {
            assert_eq!(quote(arg), wanted);
        }
    }
}
