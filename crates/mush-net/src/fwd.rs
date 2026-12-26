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
//!
//! The target checks the policy again after each change of the roster. A stream that the policy
//! does not permit now stops with a reset, also when it is open for a long time.
use crate::Node;
use anyhow::{Context, Result, bail};
use iroh::endpoint::{Connection, RecvStream, SendStream};
use mush_core::{Key, Roster, policy};
use std::time::Duration;
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::TcpStream,
    sync::{mpsc, oneshot},
    time::timeout,
};
use tracing::debug;

pub const OK: u8 = 0;
/// The policy does not permit the port.
pub const REFUSED: u8 = 1;
/// Nothing listens on the port.
pub const CLOSED: u8 = 2;

const CONNECT: Duration = Duration::from_secs(5);

/// The streams that one machine can have open at the same time. The default of QUIC is 100, and
/// the next one waits with no error. A program such as a network drive keeps many streams open.
const STREAMS: u32 = 1024;

pub type Reader = Box<dyn AsyncRead + Send + Unpin>;
pub type Writer = Box<dyn AsyncWrite + Send + Unpin>;

/// How a program on this machine gets the streams of its service.
#[derive(Clone)]
pub enum Offer {
    /// A connection to a local TCP port.
    Port(u16),
    /// The program gets each call, and gives a connection for it.
    Private(mpsc::Sender<Call>),
}

/// A stream that waits for the program that offers the service.
pub struct Call {
    /// The machine that opened the stream. The connection proves this key.
    pub from: Key,
    /// The local connection for the stream.
    pub take: oneshot::Sender<(Reader, Writer)>,
}

/// The target side. It answers the streams of one machine until the connection closes, or until
/// one of the two is not a machine of the mesh.
pub async fn serve(node: Node, from: Key, conn: Connection) {
    conn.set_max_concurrent_bi_streams(STREAMS.into());
    let me = node.key();
    tokio::select! {
        () = streams(&node, from, &conn) => {}
        () = node.until(|r| !both(r, &from, &me)) => {
            conn.close(crate::node::NOT_A_MEMBER.into(), b"not a machine");
        }
    }
}

fn both(r: &Roster, from: &Key, me: &Key) -> bool {
    r.is_machine(from) && r.is_machine(me)
}

async fn streams(node: &Node, from: Key, conn: &Connection) {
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
    let me = node.key();
    let allowed = |r: &Roster| both(r, from, &me) && policy::allows(r, from, &me, port);
    if !allowed(&node.roster()) {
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
    carry(node, allowed, split(tcp), true, send, recv).await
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
    let me = node.key();
    let allowed = |r: &Roster| both(r, from, &me) && policy::allows_service(r, from, &me, &name);
    if !allowed(&node.roster()) {
        send.write_all(&[REFUSED]).await?;
        send.finish()?;
        bail!("the policy does not permit the service {name:?}");
    }
    let offer = node.service(&name);
    // A named pipe cannot tell the program that only one direction ended.
    let half = !(cfg!(windows) && matches!(offer, Some(Offer::Private(_))));
    let program = match offer {
        Some(Offer::Port(port)) => local(port).await.map(split),
        Some(Offer::Private(calls)) => call(&calls, *from).await,
        None => Err(anyhow::anyhow!("no program offers {name}")),
    };
    let program = match program {
        Ok(p) => p,
        Err(e) => {
            send.write_all(&[CLOSED]).await?;
            send.finish()?;
            return Err(e);
        }
    };
    send.write_all(&[OK]).await?;
    carry(node, allowed, program, half, send, recv).await
}

/// Gives the stream to the program, and waits for its connection.
async fn call(calls: &mpsc::Sender<Call>, from: Key) -> Result<(Reader, Writer)> {
    let (take, taken) = oneshot::channel();
    timeout(CONNECT, async {
        calls
            .send(Call { from, take })
            .await
            .ok()
            .context("the program stopped its offer")?;
        taken.await.context("the program did not take the stream")
    })
    .await
    .context("the program did not take the stream in time")?
}

fn split(tcp: TcpStream) -> (Reader, Writer) {
    let _ = tcp.set_nodelay(true);
    let (r, w) = tcp.into_split();
    (Box::new(r), Box::new(w))
}

/// Copies the bytes while the policy permits it.
async fn carry(
    node: &Node,
    allowed: impl Fn(&Roster) -> bool,
    program: (Reader, Writer),
    half: bool,
    mut send: SendStream,
    mut recv: RecvStream,
) -> Result<()> {
    let ended = tokio::select! {
        r = copy(program, half, &mut send, &mut recv) => return r,
        () = node.until(|r| !allowed(r)) => "the policy does not permit this stream now",
    };
    // A reset, so the other side does not read a correct end.
    let _ = send.reset(1u32.into());
    let _ = recv.stop(1u32.into());
    bail!(ended)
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
    copy(split(tcp), true, &mut send, &mut recv).await
}

/// `half`: the local connection can close one direction. If not, the end of the stream from the
/// other machine closes it.
async fn copy(
    (mut r, mut w): (Reader, Writer),
    half: bool,
    send: &mut SendStream,
    recv: &mut RecvStream,
) -> Result<()> {
    let up = async {
        tokio::io::copy(&mut r, send).await?;
        send.finish()?;
        anyhow::Ok(())
    };
    let down = async {
        tokio::io::copy(recv, &mut w).await?;
        w.shutdown().await?;
        if !half {
            bail!("the other machine closed the stream");
        }
        anyhow::Ok(())
    };
    // An error in one direction stops both. A correct end stops only its own direction.
    tokio::try_join!(up, down)?;
    Ok(())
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
