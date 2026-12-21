//! The network part of mush. Only this crate uses iroh.
#![forbid(unsafe_code)]

pub mod device;
pub mod dir;
pub mod facts;
pub mod fwd;
pub mod mailbox;
pub mod meeting;
pub mod node;
pub mod recover;
pub mod relays;
pub mod session;
pub mod wire;

pub use dir::Dir;
pub use iroh::Endpoint;
pub use meeting::Meeting;
pub use node::{Net, Node};
pub use session::{Dialer, Handler};
pub use wire::{InviteToken, Presence};

pub const JOIN: &[u8] = b"mush/join/1";
pub const SYNC: &[u8] = b"mush/sync/1";
/// Work on a machine. See [`session`].
pub const OP: &[u8] = b"mush/op/1";
/// A TCP connection between two machines, by the policy of the mesh. See [`fwd`].
pub const FWD: &[u8] = b"mush/fwd/1";
/// Adds a new control device. Only a device that waits for this accepts it.
pub const DEVICE: &[u8] = b"mush/device/1";

/// The time now, in milliseconds since 1970. A machine with no battery clock can be wrong.
pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}
