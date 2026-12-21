//! Work on a machine: sessions and files.
//!
//! The helper has administrator rights, and `mushd` talks to the network. So the helper does not
//! trust `mushd`, which only moves bytes between the two ends:
//!
//! 1. The helper sends a new public key ([`seal::Hello`]).
//! 2. The control device signs that key, its own new key and the request ([`seal::Ask`]).
//! 3. All later bytes are encrypted between the control device and the helper.
//!
//! A `mushd` with a fault can stop a session, but it cannot start, read or change one.
#![forbid(unsafe_code)]

pub mod client;
pub mod files;
pub mod helper;
pub mod seal;
pub mod worker;

use mush_core::Caps;
use serde::{Deserialize, Serialize};

/// The largest piece of data in one message.
pub const PIECE: usize = 16 * 1024;

/// The account that does the work.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Who {
    /// The account that the installer selected.
    Default,
    /// root or SYSTEM.
    Root,
    Named(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum What {
    /// A program. An empty list is the shell of the account.
    Run {
        command: Vec<String>,
        dir: Option<String>,
        window: Option<(u16, u16)>,
        term: Option<String>,
    },
    /// A process of mush that works with files, facts and ports. See [`worker`].
    Worker,
    Reboot,
    PowerOff,
    /// Send a Wake-on-LAN packet for a different machine on the same network.
    Wake {
        mac: [u8; 6],
        broadcast: [u8; 4],
    },
}

/// One request of the owner.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Op {
    pub who: Who,
    pub what: What,
}

impl Op {
    /// The right that this request needs.
    pub fn needs(&self) -> Caps {
        match (&self.who, &self.what) {
            (_, What::Reboot | What::PowerOff) => Caps::ROOT,
            (_, What::Wake { .. }) => Caps::USER,
            (Who::Default, _) => Caps::USER,
            // A different account can be an administrator.
            (Who::Root | Who::Named(_), _) => Caps::ROOT,
        }
    }

    /// For the record of activity. It contains no arguments, because they can be secret.
    pub fn summary(&self) -> String {
        let who = match &self.who {
            Who::Default => "default",
            Who::Root => "root",
            Who::Named(n) => n,
        };
        let what = match &self.what {
            What::Run { command, .. } => match command.first() {
                Some(p) => format!("run {p:?}"),
                None => "shell".into(),
            },
            What::Worker => "files".into(),
            What::Reboot => "reboot".into(),
            What::PowerOff => "power off".into(),
            What::Wake { .. } => "wake".into(),
        };
        format!("{who} {what}")
    }
}

/// From the control device to the machine.
#[derive(Debug, Serialize, Deserialize)]
pub enum Up {
    Input(Vec<u8>),
    InputEnd,
    Window(u16, u16),
    /// The control device has the exit code.
    Bye,
}

/// From the machine to the control device.
#[derive(Debug, Serialize, Deserialize)]
pub enum Down {
    Started,
    Output(Vec<u8>),
    Errors(Vec<u8>),
    Exit(i32),
    Failed(String),
    /// Shows that the connection works.
    Alive,
}
