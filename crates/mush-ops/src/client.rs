//! The side of the control device.
use crate::{
    Down, Op, PIECE, Up, What, Who,
    files::{self, Incoming},
    seal::{self, Reader, Receiver, Sender, Writer},
    worker::{Ask, Entry, MAX_FRAME, Reply, frame},
};
use anyhow::{Context, Result, anyhow, bail};
use mush_core::{Id, Key, Secret};
use mush_platform::{Raw, read_keys, window_size};
use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    sync::mpsc,
    time::interval,
};

const LOST: &str = "the connection to the machine is lost";
const WRONG: &str = "the machine sent a wrong answer";

/// A session that the machine started.
pub struct Session {
    tx: Sender,
    rx: Receiver,
}

impl Session {
    /// `mesh` and `machine` are part of the signature, so no other machine can use the request.
    pub async fn open(
        from: Reader,
        to: Writer,
        me: &Secret,
        mesh: Id,
        machine: &Key,
        op: &Op,
    ) -> Result<Session> {
        let (tx, rx) = seal::ask(from, to, me, mesh, machine, op).await?;
        Self::started(tx, rx, op).await
    }

    /// A mushd forwards an order that a browser signed.
    pub async fn open_order(
        from: Reader,
        to: Writer,
        order: &mush_core::passkey::SignedOrder,
        op: &Op,
    ) -> Result<Session> {
        let (tx, rx) = seal::ask_order(from, to, order, op).await?;
        Self::started(tx, rx, op).await
    }

    async fn started(mut tx: Sender, mut rx: Receiver, op: &Op) -> Result<Session> {
        match rx
            .receive()
            .await
            .context("the machine closed the session")?
        {
            Down::Started => Ok(Session { tx, rx }),
            Down::Exit(_)
                if matches!(op.what, What::Reboot | What::PowerOff | What::Wake { .. }) =>
            {
                tx.send(&Up::Bye).await?;
                Ok(Session { tx, rx })
            }
            Down::Failed(why) => {
                let _ = tx.send(&Up::Bye).await;
                bail!("{why}")
            }
            _ => bail!(WRONG),
        }
    }

    /// Connects this session to the keyboard and the screen. Returns the exit code.
    pub async fn attach(self, input: Input) -> Result<i32> {
        let Session { tx, mut rx } = self;
        let terminal = matches!(input, Input::Terminal);
        let raw = terminal
            .then(Raw::start)
            .transpose()
            .context("cannot use the terminal")?;
        let keys = input.start();
        let mut write = AbortOnDrop(tokio::spawn(send_input(tx, keys, terminal)));
        let read = async {
            loop {
                match rx.receive().await.context(LOST)? {
                    Down::Output(b) => print(std::io::stdout(), &b)?,
                    Down::Errors(b) => print(std::io::stderr(), &b)?,
                    Down::Exit(code) => return Ok(code),
                    Down::Failed(why) => bail!("{why}"),
                    Down::Started | Down::Alive => {}
                }
            }
        };
        let result = tokio::select! {
            r = read => r,
            stopped = &mut write.0 => match stopped {
                Ok(true) => Ok(255),
                _ => Err(anyhow!(LOST)),
            },
        };
        drop(raw);
        result
    }

    /// The two halves, for a caller that moves the messages itself.
    pub fn into_parts(self) -> (Sender, Receiver) {
        (self.tx, self.rx)
    }

    /// Reads all the output. For a short command with no input.
    pub async fn collect(mut self) -> Result<(i32, Vec<u8>, Vec<u8>)> {
        let (mut out, mut err) = (vec![], vec![]);
        self.tx.send(&Up::InputEnd).await?;
        loop {
            match self.rx.receive().await.context(LOST)? {
                Down::Output(b) => out.extend(b),
                Down::Errors(b) => err.extend(b),
                Down::Exit(code) => {
                    let _ = self.tx.send(&Up::Bye).await;
                    return Ok((code, out, err));
                }
                Down::Failed(why) => bail!("{why}"),
                Down::Started | Down::Alive => {}
            }
        }
    }
}

/// Sends the keys and the window size. Returns `true` when the user stops the session.
/// The end of this function drops the sender, and this closes the session.
async fn send_input(mut tx: Sender, mut keys: mpsc::Receiver<Vec<u8>>, terminal: bool) -> bool {
    let mut size = window_size();
    let mut tick = interval(Duration::from_millis(250));
    let mut open = true;
    let mut escape = Escape::default();
    loop {
        let message = tokio::select! {
            k = keys.recv(), if open => match k {
                Some(k) if terminal && escape.found(&k) => return true,
                Some(k) => Up::Input(k),
                None => {
                    open = false;
                    Up::InputEnd
                }
            },
            _ = tick.tick(), if terminal => match window_size() {
                Some((c, r)) if size != Some((c, r)) => {
                    size = Some((c, r));
                    Up::Window(c, r)
                }
                _ => continue,
            },
            else => std::future::pending().await,
        };
        if tx.send(&message).await.is_err() {
            return false;
        }
    }
}

struct AbortOnDrop<T>(tokio::task::JoinHandle<T>);

impl<T> Drop for AbortOnDrop<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}

fn print(mut to: impl Write, bytes: &[u8]) -> Result<()> {
    to.write_all(bytes)?;
    to.flush()?;
    Ok(())
}

pub enum Input {
    None,
    /// The standard input, for example a file or a pipe.
    Pipe,
    /// Each key goes to the machine. Enter, `~`, `.` stops the session.
    Terminal,
}

impl Input {
    /// Reads on a thread, because a read of the keyboard cannot stop.
    fn start(self) -> mpsc::Receiver<Vec<u8>> {
        let (tx, rx) = mpsc::channel(8);
        let read: fn(&mut [u8]) -> std::io::Result<usize> = match self {
            Input::None => return rx,
            Input::Pipe => |buf| std::io::stdin().lock().read(buf),
            Input::Terminal => read_keys,
        };
        std::thread::spawn(move || {
            let mut buf = vec![0; PIECE];
            while let Ok(n @ 1..) = read(&mut buf) {
                if tx.blocking_send(buf[..n].to_vec()).is_err() {
                    break;
                }
            }
        });
        rx
    }
}

/// Finds the keys Enter, `~`, `.`, the same as in `ssh`.
#[derive(Default)]
struct Escape(u8);

impl Escape {
    fn found(&mut self, keys: &[u8]) -> bool {
        for k in keys {
            self.0 = match (self.0, k) {
                (_, b'\r' | b'\n') => 1,
                (1, b'~') => 2,
                (2, b'.') => return true,
                _ => 0,
            };
        }
        false
    }
}

/// A worker process on the machine.
pub struct Worker {
    tx: Sender,
    rx: Replies,
}

/// The request that starts a worker.
pub fn worker(who: Who) -> Op {
    Op {
        who,
        what: What::Worker,
    }
}

impl From<Session> for Worker {
    fn from(s: Session) -> Worker {
        Worker {
            tx: s.tx,
            rx: Replies {
                rx: s.rx,
                buf: vec![],
                errors: vec![],
            },
        }
    }
}

impl Worker {
    async fn call(&mut self, m: &Ask) -> Result<Reply> {
        send(&mut self.tx, m).await?;
        self.rx.next().await
    }

    async fn simple(&mut self, m: &Ask) -> Result<()> {
        match self.call(m).await? {
            Reply::Done => Ok(()),
            _ => bail!(WRONG),
        }
    }

    pub async fn stat(&mut self, path: &str) -> Result<Entry> {
        match self.call(&Ask::Stat(path.into())).await? {
            Reply::Entry(e) => Ok(e),
            _ => bail!(WRONG),
        }
    }

    /// The full path on the machine, for example of `~`.
    pub async fn expand(&mut self, path: &str) -> Result<String> {
        match self.call(&Ask::Expand(path.into())).await? {
            Reply::Wrote(p) => Ok(p),
            _ => bail!(WRONG),
        }
    }

    pub async fn list(&mut self, path: &str) -> Result<Vec<Entry>> {
        send(&mut self.tx, &Ask::List(path.into())).await?;
        let mut all = vec![];
        loop {
            let Reply::Entries { list, more } = self.rx.next().await? else {
                bail!(WRONG)
            };
            all.extend(list);
            if !more {
                return Ok(all);
            }
        }
    }

    pub async fn make_dir(&mut self, path: &str) -> Result<()> {
        self.simple(&Ask::MakeDir(path.into())).await
    }

    pub async fn remove(&mut self, path: &str, all: bool) -> Result<()> {
        self.simple(&Ask::Remove {
            path: path.into(),
            all,
        })
        .await
    }

    pub async fn rename(&mut self, from: &str, to: &str) -> Result<()> {
        self.simple(&Ask::Rename {
            from: from.into(),
            to: to.into(),
        })
        .await
    }

    /// Copies a file to the machine. `progress` gets the bytes that are there, and the size.
    pub async fn upload(
        &mut self,
        from: &Path,
        to: &str,
        mut progress: impl FnMut(u64, u64),
    ) -> Result<String> {
        let name = from
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let path = from.to_owned();
        let (mut file, meta) = tokio::task::spawn_blocking(move || files::open(&path)).await??;
        let size = meta.size;
        let ask = Ask::Write {
            path: to.into(),
            name,
            meta: meta.clone(),
        };
        let Reply::From(start) = self.call(&ask).await? else {
            bail!(WRONG)
        };
        files::skip(&mut file, &meta, start)?;
        let Worker { tx, rx } = self;
        let send_all = async {
            let mut piece = vec![0; PIECE];
            let mut done = start;
            progress(done, size);
            while done < size {
                let n = file.read(&mut piece[..(size - done).min(PIECE as u64) as usize])?;
                if n == 0 {
                    bail!("{} became shorter during the copy", from.display());
                }
                send(tx, &Ask::Data(piece[..n].to_vec())).await?;
                done += n as u64;
                progress(done, size);
            }
            std::future::pending().await
        };
        // An answer before the end is an error, for example a full disk.
        let reply = tokio::select! {
            biased;
            r = rx.next() => r,
            r = send_all => r,
        }?;
        match reply {
            Reply::Wrote(path) => Ok(path),
            _ => bail!(WRONG),
        }
    }

    /// Copies a file from the machine.
    pub async fn download(
        &mut self,
        from: &str,
        to: &Path,
        mut progress: impl FnMut(u64, u64),
    ) -> Result<PathBuf> {
        let Reply::File { name, meta } = self.call(&Ask::Read(from.into())).await? else {
            bail!(WRONG)
        };
        let size = meta.size;
        let to = to.to_owned();
        let mut i = tokio::task::spawn_blocking(move || Incoming::open(&to, &name, meta)).await??;
        send(&mut self.tx, &Ask::From(i.done())).await?;
        progress(i.done(), size);
        loop {
            match self.rx.next().await? {
                Reply::Data(b) => {
                    i.write(&b)?;
                    progress(i.done(), size);
                }
                Reply::Done => break,
                _ => bail!(WRONG),
            }
        }
        tokio::task::spawn_blocking(move || i.finish()).await?
    }

    /// Connects to a port on the network of the machine, and moves the bytes until both sides end.
    pub async fn forward(
        mut self,
        host: &str,
        port: u16,
        local: impl AsyncRead + AsyncWrite + Send + 'static,
    ) -> Result<()> {
        self.simple(&Ask::Connect {
            host: host.into(),
            port,
        })
        .await?;
        let (mut read, mut write) = tokio::io::split(local);
        let Worker { mut tx, mut rx } = self;
        let up = async {
            let mut piece = vec![0; PIECE];
            loop {
                let n = read.read(&mut piece).await.unwrap_or(0);
                send(&mut tx, &Ask::Data(piece[..n].to_vec())).await?;
                if n == 0 {
                    return anyhow::Ok(());
                }
            }
        };
        let down = async {
            loop {
                match rx.next().await? {
                    Reply::Data(b) if b.is_empty() => {
                        let _ = write.shutdown().await;
                        return anyhow::Ok(());
                    }
                    Reply::Data(b) => write.write_all(&b).await?,
                    _ => bail!(WRONG),
                }
            }
        };
        tokio::try_join!(up, down)?;
        Ok(())
    }
}

async fn send(tx: &mut Sender, m: &Ask) -> Result<()> {
    tx.send(&Up::Input(frame(m))).await
}

/// The answers of a worker.
struct Replies {
    rx: Receiver,
    buf: Vec<u8>,
    errors: Vec<u8>,
}

impl Replies {
    async fn next(&mut self) -> Result<Reply> {
        loop {
            if let Some((size, rest)) = self.buf.split_first_chunk::<4>() {
                let size = u32::from_be_bytes(*size) as usize;
                if size > MAX_FRAME {
                    bail!(WRONG);
                }
                if let Some(body) = rest.get(..size) {
                    let m = postcard::from_bytes(body).context(WRONG)?;
                    self.buf.drain(..4 + size);
                    return match m {
                        Reply::Failed(why) => Err(anyhow!(why)),
                        m => Ok(m),
                    };
                }
            }
            match self.rx.receive().await.context(LOST)? {
                Down::Output(b) => self.buf.extend(b),
                Down::Errors(b) if self.errors.len() < 4096 => self.errors.extend(b),
                Down::Exit(code) => bail!(
                    "the worker on the machine stopped with code {code}. {}",
                    String::from_utf8_lossy(&self.errors).trim()
                ),
                Down::Failed(why) => bail!("{why}"),
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Escape;

    #[test]
    fn only_the_three_keys_in_sequence_stop_a_session() {
        let mut e = Escape::default();
        assert!(!e.found(b"~.a\r~a.") && !e.found(b"\r") && !e.found(b"~"));
        assert!(e.found(b"."));
    }
}
