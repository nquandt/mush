//! A process that runs as the selected account. It works with files and ports.
//!
//! So the system checks each access, and the helper with administrator rights never reads a path.
//! The requests arrive on the standard input, and the answers go to the standard output.
use crate::{
    PIECE,
    files::{self, Incoming, Meta, expand},
};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    fs,
    io::{self, BufReader, Read, Write},
    net::{Shutdown, TcpStream, ToSocketAddrs},
    path::Path,
    time::{Duration, UNIX_EPOCH},
};

pub const MAX_FRAME: usize = 64 * 1024;

#[derive(Debug, Serialize, Deserialize)]
pub enum Ask {
    Stat(String),
    /// One folder. The answer is one or more `Entries`.
    List(String),
    /// The answer is `File`. Then send `From`, and the data arrives.
    Read(String),
    From(u64),
    /// The answer is `From`. Then send the data, and the answer is `Wrote`.
    Write {
        path: String,
        name: String,
        meta: Meta,
    },
    Data(Vec<u8>),
    /// Makes a folder, and the folders above it.
    MakeDir(String),
    Remove {
        path: String,
        all: bool,
    },
    Rename {
        from: String,
        to: String,
    },
    /// Connects to a TCP port. After `Done`, both sides send `Data`. An empty piece is the end.
    Connect {
        host: String,
        port: u16,
    },
    /// The full path of a file or folder, for example of `~`. The answer is `Wrote`.
    Expand(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Type {
    File,
    Folder,
    Link,
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub name: String,
    pub kind: Type,
    pub size: u64,
    /// Seconds since 1970.
    pub changed: u64,
    pub mode: Option<u32>,
}

#[derive(Debug, Serialize, Deserialize)]
pub enum Reply {
    Done,
    /// The full path of the file that mush wrote.
    Wrote(String),
    Entry(Entry),
    Entries {
        list: Vec<Entry>,
        more: bool,
    },
    File {
        name: String,
        meta: Meta,
    },
    From(u64),
    Data(Vec<u8>),
    Failed(String),
}

pub fn write(to: &mut impl Write, m: &impl Serialize) -> io::Result<()> {
    to.write_all(&frame(m))?;
    to.flush()
}

pub fn frame(m: &impl Serialize) -> Vec<u8> {
    let body = postcard::to_stdvec(m).expect("plain data always encodes");
    [(body.len() as u32).to_be_bytes().as_slice(), &body].concat()
}

/// Reads one message, or `None` at the end of the input.
fn read<T: DeserializeOwned>(from: &mut impl Read) -> Result<Option<T>> {
    let mut size = [0; 4];
    match from.read_exact(&mut size) {
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        r => r?,
    }
    let size = u32::from_be_bytes(size) as usize;
    if size > MAX_FRAME {
        bail!("a message of {size} bytes is too large");
    }
    let mut body = vec![0; size];
    from.read_exact(&mut body)?;
    Ok(Some(
        postcard::from_bytes(&body).context("a wrong message")?,
    ))
}

/// Answers requests until the input ends.
pub fn run() -> Result<()> {
    let mut input = BufReader::with_capacity(MAX_FRAME, io::stdin());
    let mut output = io::stdout();
    while let Some(ask) = read::<Ask>(&mut input)? {
        match answer(ask, &mut input, &mut output) {
            Ok(Some(r)) => write(&mut output, &r)?,
            Ok(None) => return Ok(()),
            Err(e) => write(&mut output, &Reply::Failed(format!("{e:#}")))?,
        }
    }
    Ok(())
}

fn entry(path: &Path, name: String) -> Result<Entry> {
    let m =
        fs::symlink_metadata(path).with_context(|| format!("cannot open {}", path.display()))?;
    let t = m.file_type();
    #[cfg(unix)]
    let mode = Some(std::os::unix::fs::PermissionsExt::mode(&m.permissions()) & 0o7777);
    #[cfg(not(unix))]
    let mode = None;
    Ok(Entry {
        name,
        kind: if t.is_symlink() {
            Type::Link
        } else if t.is_dir() {
            Type::Folder
        } else if t.is_file() {
            Type::File
        } else {
            Type::Other
        },
        size: m.len(),
        changed: m
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_secs()),
        mode,
    })
}

fn file_name(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// `None` means that the worker must stop.
fn answer(ask: Ask, input: &mut impl Read, output: &mut impl Write) -> Result<Option<Reply>> {
    let wrong = |p: &Path| format!("cannot change {}", p.display());
    Ok(Some(match ask {
        Ask::Stat(p) => {
            // Follow a link here, so `cp machine:link .` copies the file.
            let p = expand(&p);
            let p = fs::canonicalize(&p).with_context(|| format!("cannot open {}", p.display()))?;
            Reply::Entry(entry(&p, file_name(&p))?)
        }
        Ask::Expand(p) => {
            let p = expand(&p);
            let p = fs::canonicalize(&p).with_context(|| format!("cannot open {}", p.display()))?;
            Reply::Wrote(clean_path(&p))
        }
        Ask::List(p) => {
            let p = expand(&p);
            let mut list: Vec<Entry> = fs::read_dir(&p)
                .with_context(|| format!("cannot open the folder {}", p.display()))?
                .filter_map(|e| {
                    let e = e.ok()?;
                    entry(&e.path(), e.file_name().to_string_lossy().into_owned()).ok()
                })
                .collect();
            list.sort_by(|a, b| a.name.cmp(&b.name));
            while list.len() > 100 {
                let rest = list.split_off(100);
                write(output, &Reply::Entries { list, more: true })?;
                list = rest;
            }
            Reply::Entries { list, more: false }
        }
        Ask::Read(p) => {
            let p = expand(&p);
            let (mut file, meta) = files::open(&p)?;
            write(
                output,
                &Reply::File {
                    name: file_name(&p),
                    meta: meta.clone(),
                },
            )?;
            let Some(Ask::From(start)) = read(input)? else {
                return Ok(None);
            };
            files::skip(&mut file, &meta, start)?;
            let mut left = meta.size - start;
            let mut buf = vec![0; PIECE];
            while left > 0 {
                let n = file.read(&mut buf[..left.min(PIECE as u64) as usize])?;
                if n == 0 {
                    bail!("{} became shorter during the copy", p.display());
                }
                write(output, &Reply::Data(buf[..n].to_vec()))?;
                left -= n as u64;
            }
            Reply::Done
        }
        Ask::Write { path, name, meta } => {
            let mut i = Incoming::open(&expand(&path), &name, meta)?;
            write(output, &Reply::From(i.done()))?;
            while !i.complete() {
                let Some(Ask::Data(b)) = read(input)? else {
                    return Ok(None);
                };
                if let Err(e) = i.write(&b) {
                    // The other side continues to send. So tell it the cause, and stop.
                    write(output, &Reply::Failed(format!("{e:#}")))?;
                    return Ok(None);
                }
            }
            Reply::Wrote(i.finish()?.display().to_string())
        }
        Ask::MakeDir(p) => {
            let p = expand(&p);
            fs::create_dir_all(&p)
                .with_context(|| format!("cannot make the folder {}", p.display()))?;
            Reply::Done
        }
        Ask::Remove { path, all } => {
            let p = expand(&path);
            let folder = fs::symlink_metadata(&p)
                .with_context(|| wrong(&p))?
                .is_dir();
            match (folder, all) {
                (true, true) => fs::remove_dir_all(&p),
                (true, false) => fs::remove_dir(&p),
                _ => fs::remove_file(&p),
            }
            .with_context(|| wrong(&p))?;
            Reply::Done
        }
        Ask::Rename { from, to } => {
            let (from, to) = (expand(&from), expand(&to));
            if to.exists() {
                bail!("{} exists", to.display());
            }
            fs::rename(&from, &to).with_context(|| wrong(&from))?;
            Reply::Done
        }
        Ask::Connect { host, port } => {
            forward(&host, port, input)?;
            return Ok(None);
        }
        Ask::From(_) | Ask::Data(_) => bail!("a wrong request"),
    }))
}

fn forward(host: &str, port: u16, input: &mut impl Read) -> Result<()> {
    let addrs = (host, port)
        .to_socket_addrs()
        .with_context(|| format!("cannot find {host}"))?;
    let mut last = None;
    let stream = addrs.into_iter().find_map(|a| {
        TcpStream::connect_timeout(&a, Duration::from_secs(10))
            .map_err(|e| last = Some(e))
            .ok()
    });
    let Some(mut stream) = stream else {
        let why = last.map_or("no address".into(), |e| e.to_string());
        bail!("cannot connect to {host}:{port}: {why}");
    };
    stream.set_nodelay(true)?;
    let mut from = stream.try_clone()?;
    write(&mut io::stdout(), &Reply::Done)?;
    let reader = std::thread::spawn(move || {
        let mut buf = vec![0; PIECE];
        loop {
            let n = from.read(&mut buf).unwrap_or(0);
            let sent = write(&mut io::stdout(), &Reply::Data(buf[..n].to_vec()));
            if sent.is_err() || n == 0 {
                break;
            }
        }
    });
    while let Ok(Some(Ask::Data(b))) = read(input) {
        if b.is_empty() {
            let _ = stream.shutdown(Shutdown::Write);
            break;
        }
        if stream.write_all(&b).is_err() {
            break;
        }
    }
    let _ = reader.join();
    Ok(())
}

/// The path as text, without the `\\?\` prefix that `canonicalize` gives on Windows.
fn clean_path(p: &Path) -> String {
    let s = p.to_string_lossy();
    match s.strip_prefix(r"\\?\UNC\") {
        Some(rest) => format!(r"\\{rest}"),
        None => s.strip_prefix(r"\\?\").unwrap_or(&s).to_owned(),
    }
}
