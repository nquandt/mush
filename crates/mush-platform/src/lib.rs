//! The code for each system. The other crates of mush contain no unsafe code.
use std::{fs::File, io, sync::Arc};

#[cfg(unix)]
mod unix;
#[cfg(unix)]
use unix as system;
#[cfg(windows)]
pub mod nrpt;
#[cfg(windows)]
pub mod search_path;
#[cfg(windows)]
pub mod service;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows as system;

pub use system::terminal::{Raw, is_terminal, read_keys, window_size};
pub use system::{can_change_user, is_admin, user_name};
#[cfg(windows)]
pub use windows::{pipe_server, remove_at_restart};

/// What to start.
#[derive(Clone, Debug, Default)]
pub struct Run {
    /// The program and its arguments. An empty list starts the shell of the user.
    pub command: Vec<String>,
    /// The account. `None` is the account of this process.
    pub user: Option<String>,
    /// The folder. `None` is the home folder of the account.
    pub dir: Option<String>,
    /// The size of the window, in columns and rows. `None` gives pipes and no terminal.
    pub window: Option<(u16, u16)>,
    /// The kind of the terminal, for example `xterm-256color`.
    pub term: Option<String>,
}

/// A process that runs.
pub struct Running {
    pub input: File,
    pub output: File,
    /// With a terminal, the errors are in the output.
    pub errors: Option<File>,
    pub control: Control,
    pub exit: Exit,
}

/// Changes a process while it runs. After the end of the process, the functions do nothing.
#[derive(Clone)]
pub struct Control(Arc<system::Inner>);

impl Control {
    pub fn resize(&self, cols: u16, rows: u16) {
        self.0.resize(cols.max(1), rows.max(1));
    }

    /// Stops the process and the processes that it started.
    pub fn kill(&self) {
        self.0.kill();
    }
}

/// Waits for the end of a process. Always call `wait`, on a thread that can block.
pub struct Exit(system::Exit);

impl Exit {
    pub fn wait(self) -> i32 {
        self.0.wait()
    }
}

pub fn start(run: &Run) -> io::Result<Running> {
    let zero = |s: &String| s.contains('\0');
    if run.command.iter().any(zero)
        || [&run.user, &run.dir, &run.term]
            .iter()
            .any(|o| o.as_ref().is_some_and(zero))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "a text contains a 0 character",
        ));
    }
    system::start(run)
}
