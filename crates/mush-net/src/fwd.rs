//! `mush/fwd/1`: a TCP connection from a program on one machine to a port on a different machine.
//! Level 1 of section 10.1 of the architecture.
//!
//! The dialing machine opens one stream for each TCP connection and sends the port (u16, big
//! endian). The target `mushd` checks the signed policy with the key of the dialing machine. It
//! then connects to the port on its own loopback address and answers one byte: [`OK`],
//! [`REFUSED`] or [`CLOSED`]. After `OK`, the stream carries the bytes of the TCP connection.
//!
//! A service stream sends port 0, then the length of the name (u8) and the name. The target
//! checks the policy for the service and connects to the local port that the program gave
//! when it offered the service (section 10 of the architecture).
//!
//! The policy names machines, not persons: each program on an allowed machine can connect.
use crate::Node;
use anyhow::{Context, Result, bail};
use iroh::endpoint::{Connection, RecvStream, SendStream};
use mush_core::{Key, policy};
use std::time::Duration;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    time::timeout,
};
use tracing::debug;

pub const OK: u8 = 0;
/// The policy does not permit the port.
pub const REFUSED: u8 = 1;
/// Nothing listens on the port.
pub const CLOSED: u8 = 2;

const CONNECT: Duration = Duration::from_secs(5);

/// The target side. It answers the streams of one machine until the connection closes.
pub async fn serve(node: Node, from: Key, conn: Connection) {
    while let Ok((send, recv)) = conn.accept_bi().await {
        let node = node.clone();
        tokio::spawn(async move {
            if let Err(e) = answer(&node, &from, send, recv).await {
                debug!("forward from {}: {e:#}", from.short());
            }
        });
    }
}

async fn answer(node: &Node, from: &Key, mut send: SendStream, mut recv: RecvStream) -> Result<()> {
    let port = timeout(CONNECT, recv.read_u16()).await??;
    if port == 0 {
        return answer_service(node, from, send, recv).await;
    }
    if !policy::allows(&node.roster(), from, &node.key(), port) {
        send.write_all(&[REFUSED]).await?;
        send.finish()?;
        bail!("the policy does not permit port {port}");
    }
    // A different part of mush can listen for this port, for example to end HTTPS.
    let to = node.local_port(port).unwrap_or(port);
    let tcp = match local(to).await {
        Ok(t) => t,
        Err(e) => {
            send.write_all(&[CLOSED]).await?;
            send.finish()?;
            return Err(e);
        }
    };
    send.write_all(&[OK]).await?;
    join(tcp, send, recv).await
}

async fn answer_service(
    node: &Node,
    from: &Key,
    mut send: SendStream,
    mut recv: RecvStream,
) -> Result<()> {
    let len = timeout(CONNECT, recv.read_u8()).await?? as usize;
    let mut name = vec![0; len];
    timeout(CONNECT, recv.read_exact(&mut name)).await??;
    let name = String::from_utf8(name).unwrap_or_default();
    if !policy::allows_service(&node.roster(), from, &node.key(), &name) {
        send.write_all(&[REFUSED]).await?;
        send.finish()?;
        bail!("the policy does not permit the service {name:?}");
    }
    let tcp = match node.service_port(&name) {
        Some(port) => local(port).await,
        None => Err(anyhow::anyhow!("no program offers {name}")),
    };
    let tcp = match tcp {
        Ok(t) => t,
        Err(e) => {
            send.write_all(&[CLOSED]).await?;
            send.finish()?;
            return Err(e);
        }
    };
    send.write_all(&[OK]).await?;
    join(tcp, send, recv).await
}

/// Connects to a port of this machine: IPv4 first, then IPv6.
async fn local(port: u16) -> Result<TcpStream> {
    let v4 = timeout(CONNECT, TcpStream::connect(("127.0.0.1", port))).await;
    if let Ok(Ok(t)) = v4 {
        return Ok(t);
    }
    timeout(CONNECT, TcpStream::connect(("::1", port)))
        .await
        .context("no answer")?
        .with_context(|| format!("nothing listens on port {port}"))
}

/// Copies the bytes in both directions until both sides close.
pub async fn join(tcp: TcpStream, mut send: SendStream, mut recv: RecvStream) -> Result<()> {
    let _ = tcp.set_nodelay(true);
    let (mut r, mut w) = tcp.into_split();
    let up = async {
        tokio::io::copy(&mut r, &mut send).await?;
        send.finish()?;
        anyhow::Ok(())
    };
    let down = async {
        tokio::io::copy(&mut recv, &mut w).await?;
        w.shutdown().await?;
        anyhow::Ok(())
    };
    let (a, b) = tokio::join!(up, down);
    a.and(b)
}

/// The dialing side. Opens a stream to the service `name` on `to`.
pub async fn open_service(node: &Node, to: &Key, name: &str) -> Result<(SendStream, RecvStream)> {
    if !policy::good_service(name) {
        bail!("{name:?} is not a service name such as drover.agent");
    }
    let conn = node.connect_forward(to).await?;
    let (mut send, mut recv) = conn.open_bi().await?;
    let mut head = vec![0, 0, name.len() as u8];
    head.extend_from_slice(name.as_bytes());
    send.write_all(&head).await?;
    let answer = timeout(2 * CONNECT + Duration::from_secs(5), recv.read_u8())
        .await
        .context("no answer")??;
    match answer {
        OK => Ok((send, recv)),
        REFUSED => bail!("the policy of the mesh does not permit the service {name}"),
        CLOSED => bail!("no program offers {name} there"),
        n => bail!("unknown answer {n}"),
    }
}

/// The dialing side. Opens a stream to `port` on `to`. The error tells why the target refused.
pub async fn open(node: &Node, to: &Key, port: u16) -> Result<(SendStream, RecvStream)> {
    let conn = node.connect_forward(to).await?;
    let (mut send, mut recv) = conn.open_bi().await?;
    send.write_u16(port).await?;
    let answer = timeout(2 * CONNECT + Duration::from_secs(5), recv.read_u8())
        .await
        .context("no answer")??;
    match answer {
        OK => Ok((send, recv)),
        REFUSED => bail!("the policy of the mesh does not permit port {port}"),
        CLOSED => bail!("nothing listens on port {port}"),
        n => bail!("unknown answer {n}"),
    }
}
