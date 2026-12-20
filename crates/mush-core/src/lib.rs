//! The rules of a mush mesh: keys, signed statements, the roster and the sync logic.
//!
//! This crate does no I/O. The roster is a pure function of a set of statements, so two
//! machines with the same statements always have the same roster.
#![forbid(unsafe_code)]

pub mod keys;
pub mod passkey;
pub mod policy;
pub mod release;
pub mod roster;
pub mod statement;
pub mod store;
pub mod sync;

pub use keys::{Key, MeetingKey, Root, Secret};
pub use roster::{Controller, Invite, Machine, MachineState, Passkey, Roster};
pub use statement::{Caps, Id, Kind, Statement};
pub use store::{Refused, Store};
