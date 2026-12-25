//! Windows services: run this program under the service control manager, and install a service.
use std::{
    ffi::c_void,
    io, ptr,
    sync::{Mutex, OnceLock},
};
use tokio::sync::Notify;
use windows_sys::Win32::System::Services::{
    ChangeServiceConfig2W, CloseServiceHandle, ControlService, CreateServiceW, DeleteService,
    OpenSCManagerW, OpenServiceW, QueryServiceStatus, RegisterServiceCtrlHandlerExW, SC_ACTION,
    SC_ACTION_RESTART, SC_HANDLE, SC_MANAGER_ALL_ACCESS, SERVICE_ACCEPT_SHUTDOWN,
    SERVICE_ACCEPT_STOP, SERVICE_ALL_ACCESS, SERVICE_AUTO_START, SERVICE_CONFIG_DESCRIPTION,
    SERVICE_CONFIG_FAILURE_ACTIONS, SERVICE_CONTROL_INTERROGATE, SERVICE_CONTROL_SHUTDOWN,
    SERVICE_CONTROL_STOP, SERVICE_DESCRIPTIONW, SERVICE_ERROR_NORMAL, SERVICE_FAILURE_ACTIONSW,
    SERVICE_RUNNING, SERVICE_START_PENDING, SERVICE_STATUS, SERVICE_STATUS_HANDLE,
    SERVICE_STOP_PENDING, SERVICE_STOPPED, SERVICE_TABLE_ENTRYW, SERVICE_WIN32_OWN_PROCESS,
    StartServiceCtrlDispatcherW, StartServiceW,
};

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn check(ok: i32) -> io::Result<()> {
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

type Body = Box<dyn FnOnce() -> i32 + Send>;

static BODY: Mutex<Option<(String, Body)>> = Mutex::new(None);
static STOP: OnceLock<Notify> = OnceLock::new();
static HANDLE: Mutex<usize> = Mutex::new(0);

fn stop() -> &'static Notify {
    STOP.get_or_init(Notify::new)
}

/// Completes when the service control manager asks the service to stop.
pub async fn stopped() {
    stop().notified().await;
}

fn report(state: u32, exit: u32) {
    let handle = *HANDLE.lock().unwrap_or_else(|e| e.into_inner()) as SERVICE_STATUS_HANDLE;
    if handle.is_null() {
        return;
    }
    let accept = if state == SERVICE_RUNNING {
        SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN
    } else {
        0
    };
    let status = SERVICE_STATUS {
        dwServiceType: SERVICE_WIN32_OWN_PROCESS,
        dwCurrentState: state,
        dwControlsAccepted: accept,
        dwWin32ExitCode: exit,
        dwServiceSpecificExitCode: 0,
        dwCheckPoint: 0,
        dwWaitHint: if state == SERVICE_RUNNING || state == SERVICE_STOPPED {
            0
        } else {
            10_000
        },
    };
    // SAFETY: the handle came from `RegisterServiceCtrlHandlerExW`, and `status` is valid.
    unsafe { windows_sys::Win32::System::Services::SetServiceStatus(handle, &status) };
}

unsafe extern "system" fn handler(control: u32, _: u32, _: *mut c_void, _: *mut c_void) -> u32 {
    match control {
        SERVICE_CONTROL_STOP | SERVICE_CONTROL_SHUTDOWN => {
            report(SERVICE_STOP_PENDING, 0);
            // `notify_one` keeps the permit if nobody waits yet.
            stop().notify_one();
        }
        SERVICE_CONTROL_INTERROGATE => {}
        _ => return 120, // ERROR_CALL_NOT_IMPLEMENTED
    }
    0
}

unsafe extern "system" fn service_main(_: u32, _: *mut windows_sys::core::PWSTR) {
    let Some((name, body)) = BODY.lock().unwrap_or_else(|e| e.into_inner()).take() else {
        return;
    };
    let name = wide(&name);
    // SAFETY: the name ends with 0. The handler is a static function.
    let handle =
        unsafe { RegisterServiceCtrlHandlerExW(name.as_ptr(), Some(handler), ptr::null()) };
    if handle.is_null() {
        return;
    }
    *HANDLE.lock().unwrap_or_else(|e| e.into_inner()) = handle as usize;
    report(SERVICE_START_PENDING, 0);
    report(SERVICE_RUNNING, 0);
    let code = body();
    // 1066 is ERROR_SERVICE_SPECIFIC_ERROR: the manager then restarts the service.
    report(SERVICE_STOPPED, if code == 0 { 0 } else { 1066 });
}

/// Runs `body` as the service `name`. It returns when the service stops.
pub fn run(name: &str, body: impl FnOnce() -> i32 + Send + 'static) -> io::Result<()> {
    *BODY.lock().unwrap_or_else(|e| e.into_inner()) = Some((name.into(), Box::new(body)));
    let mut name = wide(name);
    let table = [
        SERVICE_TABLE_ENTRYW {
            lpServiceName: name.as_mut_ptr(),
            lpServiceProc: Some(service_main),
        },
        SERVICE_TABLE_ENTRYW {
            lpServiceName: ptr::null_mut(),
            lpServiceProc: None,
        },
    ];
    // SAFETY: the table ends with a null entry, and `name` lives until the dispatcher returns.
    check(unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) })
}

struct Handle(SC_HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: the handle is open.
        unsafe { CloseServiceHandle(self.0) };
    }
}

fn manager() -> io::Result<Handle> {
    // SAFETY: null names mean this computer and the default database.
    let h = unsafe { OpenSCManagerW(ptr::null(), ptr::null(), SC_MANAGER_ALL_ACCESS) };
    if h.is_null() {
        Err(io::Error::last_os_error())
    } else {
        Ok(Handle(h))
    }
}

fn open(name: &str) -> io::Result<Option<Handle>> {
    let m = manager()?;
    let name = wide(name);
    // SAFETY: the name ends with 0.
    let h = unsafe { OpenServiceW(m.0, name.as_ptr(), SERVICE_ALL_ACCESS) };
    if !h.is_null() {
        return Ok(Some(Handle(h)));
    }
    let e = io::Error::last_os_error();
    // 1060 is ERROR_SERVICE_DOES_NOT_EXIST.
    if e.raw_os_error() == Some(1060) {
        Ok(None)
    } else {
        Err(e)
    }
}

/// What a new service gets.
pub struct Service<'a> {
    pub name: &'a str,
    pub display: &'a str,
    /// What the service does, for the list of services.
    pub description: &'a str,
    pub command_line: &'a str,
    /// For example `NT AUTHORITY\LocalService`. `None` is LocalSystem.
    pub account: Option<&'a str>,
    pub depends: &'a [&'a str],
}

/// Makes the service. It starts with Windows, and the manager restarts it after a failure.
pub fn install(s: &Service) -> io::Result<()> {
    let m = manager()?;
    let name = wide(s.name);
    let display = wide(s.display);
    let line = wide(s.command_line);
    let account = s.account.map(wide);
    // A list of texts that ends with an empty text.
    let depends: Vec<u16> = s
        .depends
        .iter()
        .flat_map(|d| wide(d))
        .chain(Some(0))
        .collect();
    // SAFETY: each text ends with 0, and the list ends with two 0. A null password is correct
    // for the built-in service accounts.
    let h = unsafe {
        CreateServiceW(
            m.0,
            name.as_ptr(),
            display.as_ptr(),
            SERVICE_ALL_ACCESS,
            SERVICE_WIN32_OWN_PROCESS,
            SERVICE_AUTO_START,
            SERVICE_ERROR_NORMAL,
            line.as_ptr(),
            ptr::null(),
            ptr::null_mut(),
            depends.as_ptr(),
            account.as_ref().map_or(ptr::null(), |a| a.as_ptr()),
            ptr::null(),
        )
    };
    if h.is_null() {
        return Err(io::Error::last_os_error());
    }
    let h = Handle(h);
    let mut text = wide(s.description);
    let description = SERVICE_DESCRIPTIONW {
        lpDescription: text.as_mut_ptr(),
    };
    // SAFETY: `description` and its text are valid for the call.
    check(unsafe {
        ChangeServiceConfig2W(
            h.0,
            SERVICE_CONFIG_DESCRIPTION,
            (&raw const description).cast(),
        )
    })?;
    let mut actions = [
        SC_ACTION {
            Type: SC_ACTION_RESTART,
            Delay: 2_000,
        },
        SC_ACTION {
            Type: SC_ACTION_RESTART,
            Delay: 10_000,
        },
        SC_ACTION {
            Type: SC_ACTION_RESTART,
            Delay: 60_000,
        },
    ];
    let failure = SERVICE_FAILURE_ACTIONSW {
        dwResetPeriod: 24 * 3600,
        lpRebootMsg: ptr::null_mut(),
        lpCommand: ptr::null_mut(),
        cActions: actions.len() as u32,
        lpsaActions: actions.as_mut_ptr(),
    };
    // SAFETY: `failure` and `actions` are valid for the call.
    check(unsafe {
        ChangeServiceConfig2W(
            h.0,
            SERVICE_CONFIG_FAILURE_ACTIONS,
            (&raw const failure).cast(),
        )
    })
}

pub fn start(name: &str) -> io::Result<()> {
    let h = open(name)?.ok_or_else(|| io::Error::other(format!("no service {name}")))?;
    // SAFETY: no arguments.
    match check(unsafe { StartServiceW(h.0, 0, ptr::null()) }) {
        // 1056 is ERROR_SERVICE_ALREADY_RUNNING.
        Err(e) if e.raw_os_error() == Some(1056) => Ok(()),
        r => r,
    }
}

/// Is the service there, and does it run?
pub fn state(name: &str) -> io::Result<Option<bool>> {
    let Some(h) = open(name)? else {
        return Ok(None);
    };
    // SAFETY: the structure contains only numbers.
    let mut s: SERVICE_STATUS = unsafe { std::mem::zeroed() };
    // SAFETY: `s` is valid.
    check(unsafe { QueryServiceStatus(h.0, &mut s) })?;
    Ok(Some(s.dwCurrentState == SERVICE_RUNNING))
}

/// Stops the service and waits up to 30 s. A service that is not there is not an error.
pub fn stop_service(name: &str) -> io::Result<()> {
    let Some(h) = open(name)? else {
        return Ok(());
    };
    // SAFETY: the structure contains only numbers.
    let mut s: SERVICE_STATUS = unsafe { std::mem::zeroed() };
    // SAFETY: `s` is valid. An error means that it does not run.
    unsafe { ControlService(h.0, SERVICE_CONTROL_STOP, &mut s) };
    for _ in 0..300 {
        // SAFETY: `s` is valid.
        check(unsafe { QueryServiceStatus(h.0, &mut s) })?;
        if s.dwCurrentState == SERVICE_STOPPED {
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    Err(io::Error::other(format!(
        "the service {name} does not stop"
    )))
}

/// Stops and removes the service.
pub fn remove(name: &str) -> io::Result<()> {
    stop_service(name)?;
    let Some(h) = open(name)? else {
        return Ok(());
    };
    // SAFETY: the handle has the DELETE right.
    check(unsafe { DeleteService(h.0) })
}
