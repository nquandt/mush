//! Streams for the work on a machine: `mush/op/1`. This module moves bytes and does not read them.
//!
//! A person can have many sessions at the same time, but a network key works in only one process.
//! So each command makes a temporary network key, and the key of the device signs a ticket for it.
//! The ticket only opens a stream. The helper of the machine checks a signature for each request.
use crate::{
    Net, Presence,
    dir::read_files,
    wire::{self, PATIENCE, SMALL_FRAME, endpoint_id},
};
use anyhow::{Context, Result, bail};
use iroh::{
    Endpoint,
    endpoint::{Connection, RecvStream, SendStream, VarInt},
};
use mush_core::{Caps, Id, Key, Roster, Secret};
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, path::Path, pin::Pin, sync::Arc, time::Duration};
use tokio::time::timeout;

/// Gets the two sides of each stream of a control device.
pub type Handler =
    Arc<dyn Fn(RecvStream, SendStream) -> Pin<Box<dyn Future<Output = ()> + Send>> + Send + Sync>;

/// The code that an unknown device gets.
pub(crate) const NO_TICKET: u32 = 1;
/// The first byte of each stream. It makes the stream visible to the machine.
const HELPER: u8 = 0;

#[derive(Debug, Serialize, Deserialize)]
struct Ticket {
    who: Key,
    signature: Vec<u8>,
}

/// The ticket is good for one temporary key and one machine, so nobody else can use it.
fn text(mesh: Id, machine: &Key, temporary: &Key) -> Vec<u8> {
    [
        b"mush op ticket v1\0".as_slice(),
        &mesh.0,
        &machine.0,
        &temporary.0,
    ]
    .concat()
}

/// Sends the ticket on a new connection of `mush/op/1`. `temporary` is the dial ID of this side.
pub(crate) async fn send_ticket(
    conn: &Connection,
    me: &Secret,
    mesh: Id,
    machine: &Key,
    temporary: &Key,
) -> Result<()> {
    let (mut tx, _) = conn.open_bi().await?;
    let signature = me.sign(&text(mesh, machine, temporary)).to_vec();
    wire::send(
        &mut tx,
        &Ticket {
            who: me.public(),
            signature,
        },
    )
    .await?;
    tx.finish()?;
    Ok(())
}

/// Reads the ticket of a new connection. The caller must check the rights.
pub(crate) async fn read_ticket(conn: &Connection, mesh: Id, me: &Key) -> Result<Key> {
    let (_, mut rx) = timeout(PATIENCE, conn.accept_bi())
        .await
        .context("no ticket")??;
    let t: Ticket = wire::receive_within(&mut rx, SMALL_FRAME, PATIENCE).await?;
    let signature = t
        .signature
        .as_slice()
        .try_into()
        .context("a wrong ticket")?;
    if !t.who.verify(
        &text(mesh, me, &Key(*conn.remote_id().as_bytes())),
        signature,
    ) {
        bail!("a wrong ticket");
    }
    Ok(t.who)
}

/// Gives each stream to the handler, until the connection closes.
pub(crate) async fn serve(conn: &Connection, handler: &Handler) {
    while let Ok((tx, mut rx)) = conn.accept_bi().await {
        let handler = handler.clone();
        tokio::spawn(async move {
            let mut kind = [0];
            let read = timeout(PATIENCE, rx.read_exact(&mut kind)).await;
            if matches!(read, Ok(Ok(()))) && kind[0] == HELPER {
                handler(rx, tx).await;
            }
        });
    }
}

/// Opens sessions from a control device. It only reads the folder, so it needs no lock.
pub struct Dialer {
    ep: Endpoint,
    me: Secret,
    roster: Roster,
    heard: HashMap<Key, Presence>,
}

impl Dialer {
    pub async fn open(dir: &Path, net: &Net) -> Result<Dialer> {
        let f = read_files(dir)?;
        let roster = f.store.roster().clone();
        let caps = roster.caps(&f.key.public());
        if !caps.has(Caps::USER) && !caps.has(Caps::ROOT) {
            bail!("this device does not have the right `user` or `root`");
        }
        let heard = f
            .presence
            .iter()
            .filter_map(|(b, _)| Presence::parse(b, roster.mesh))
            .map(|p| (p.key, p))
            .collect();
        let ep = net.bind_temporary().await?;
        net.use_relays(&ep, &roster).await;
        Ok(Dialer {
            ep,
            me: f.key,
            roster,
            heard,
        })
    }

    /// A dialer with the roster and the addresses of an open node, and an endpoint that the
    /// caller keeps. Do not call `close`: it closes that endpoint.
    pub fn from_node(node: &crate::Node, ep: Endpoint) -> Dialer {
        Dialer {
            ep,
            me: node.secret().clone(),
            roster: node.roster(),
            heard: node
                .heard()
                .into_iter()
                .map(|(k, h)| (k, h.presence))
                .collect(),
        }
    }

    pub fn roster(&self) -> &Roster {
        &self.roster
    }

    /// The last presence record of each member that this device has.
    pub fn heard(&self) -> &HashMap<Key, Presence> {
        &self.heard
    }

    pub fn secret(&self) -> &Secret {
        &self.me
    }

    /// Connects to a machine. The error `Unknown` means that the machine does not know this device.
    pub async fn connect(&self, machine: &Key) -> Result<Link> {
        let addr = match self.heard.get(machine).and_then(Presence::addr) {
            Some(a) => a,
            None => endpoint_id(machine)
                .context("the key is not a dial ID")?
                .into(),
        };
        let conn = timeout(Duration::from_secs(15), self.ep.connect(addr, crate::OP))
            .await
            .context("no answer")?
            .context("no answer")?;
        let temporary = Key(*self.ep.id().as_bytes());
        send_ticket(&conn, &self.me, self.roster.mesh, machine, &temporary).await?;
        Ok(Link(conn))
    }

    pub async fn close(&self) {
        self.ep.close().await;
    }
}

/// An open connection to one machine.
#[derive(Clone)]
pub struct Link(pub(crate) Connection);

impl Link {
    pub async fn stream(&self) -> Result<(RecvStream, SendStream)> {
        let (mut tx, rx) = self.0.open_bi().await?;
        tx.write_all(&[HELPER]).await?;
        Ok((rx, tx))
    }

    /// Did the machine refuse the ticket? It can then be necessary to sync first.
    pub fn refused(&self) -> bool {
        use iroh::endpoint::ConnectionError::ApplicationClosed;
        matches!(self.0.close_reason(), Some(ApplicationClosed(c)) if c.error_code == VarInt::from_u32(NO_TICKET))
    }

    /// Is the selected path direct, or through a relay?
    pub fn is_direct(&self) -> bool {
        is_direct(&self.0)
    }
}

/// Is the selected path of a connection direct, or through a relay?
pub fn is_direct(conn: &Connection) -> bool {
    conn.paths()
        .iter()
        .any(|p| p.is_selected() && !p.is_relay())
}
