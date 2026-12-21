//! The files of one device.
//!
//! - `key`: the private key of the device (32 bytes).
//! - `roster`: all statements, the genesis first. mush only adds to this file.
//! - `meeting`: the meeting keys that this device holds.
//! - `presence`: the last news from the other members. mush can lose it.
use anyhow::{Context, Result, bail};
use mush_core::{MeetingKey, Secret, Statement, Store, statement::MAX_STATEMENT};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
};

#[derive(Debug)]
pub struct Dir {
    path: PathBuf,
    /// While this file is open, no other mush process uses the folder.
    _lock: File,
}

impl Dir {
    pub fn open(path: &Path) -> Result<Dir> {
        make_private_dir(path)
            .with_context(|| format!("cannot make the folder {}", path.display()))?;
        let lock = private(&path.join("lock"), |o| {
            o.write(true).create(true).truncate(false)
        })?;
        // A different short command can be at work. A daemon holds the lock all the time.
        let mut tries = 0;
        while lock.try_lock().is_err() {
            tries += 1;
            if tries < 100 {
                std::thread::sleep(std::time::Duration::from_millis(100));
                continue;
            }
            bail!(
                "a different mush process uses the folder {}",
                path.display()
            );
        }
        Ok(Dir {
            path: path.to_owned(),
            _lock: lock,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The key of this device. The first call makes it.
    pub fn key(&self) -> Result<Secret> {
        if let Some(seed) = self.read("key")? {
            let seed = seed
                .as_slice()
                .try_into()
                .context("the file `key` has a wrong size")?;
            return Ok(Secret::from_seed(&seed));
        }
        let key = Secret::generate();
        self.replace("key", key.seed().as_slice())?;
        Ok(key)
    }

    pub fn set_key(&self, key: &Secret) -> Result<()> {
        self.replace("key", key.seed().as_slice())
    }

    /// Starts the roster file. It fails if this device is already in a mesh.
    pub fn create_roster(&self, store: &Store) -> Result<()> {
        if self.path.join("roster").exists() {
            bail!("this device is already in a mesh ({})", self.path.display());
        }
        let others = store.statements().filter(|s| s.id != store.mesh());
        let all: Vec<u8> = std::iter::once(store.genesis())
            .chain(others)
            .flat_map(frame)
            .collect();
        self.replace("roster", &all)
    }

    /// Reads the roster, or `None` if this device is not in a mesh.
    pub fn roster(&self) -> Result<Option<Store>> {
        let Some(bytes) = self.read("roster")? else {
            return Ok(None);
        };
        let (store, rest) = parse_roster(&bytes)?;
        if rest > 0 {
            // The power failed during a write. Remove the part, or the next statement is not readable.
            tracing::warn!("the last {rest} bytes of the roster file are not complete");
            let f = private(&self.path.join("roster"), |o| o.write(true))?;
            f.set_len((bytes.len() - rest) as u64)?;
            f.sync_all()?;
        }
        Ok(Some(store))
    }

    /// Adds statements. When this returns, they are on the disk.
    pub fn append<'a>(&self, list: impl IntoIterator<Item = &'a Statement>) -> Result<()> {
        let bytes: Vec<u8> = list.into_iter().flat_map(frame).collect();
        let mut f = private(&self.path.join("roster"), |o| o.append(true))?;
        f.write_all(&bytes)?;
        f.sync_data()?;
        Ok(())
    }

    pub fn meeting(&self) -> Result<Vec<MeetingKey>> {
        Ok(self
            .read("meeting")?
            .and_then(|b| postcard::from_bytes(&b).ok())
            .unwrap_or_default())
    }

    pub fn set_meeting(&self, keys: &[MeetingKey]) -> Result<()> {
        self.replace("meeting", &postcard::to_stdvec(keys)?)
    }

    pub fn presence(&self) -> Vec<(Vec<u8>, u64)> {
        self.read("presence")
            .ok()
            .flatten()
            .and_then(|b| postcard::from_bytes(&b).ok())
            .unwrap_or_default()
    }

    pub fn set_presence(&self, list: &[(Vec<u8>, u64)]) -> Result<()> {
        self.replace("presence", &postcard::to_stdvec(list)?)
    }

    pub fn facts(&self) -> Vec<(Vec<u8>, u64)> {
        self.read("facts")
            .ok()
            .flatten()
            .and_then(|b| postcard::from_bytes(&b).ok())
            .unwrap_or_default()
    }

    pub fn set_facts(&self, list: &[(Vec<u8>, u64)]) -> Result<()> {
        self.replace("facts", &postcard::to_stdvec(list)?)
    }

    /// A private file of a different part of mush, for example a TLS key.
    pub fn private_file(&self, name: &str) -> Result<Option<Vec<u8>>> {
        self.read(name)
    }

    pub fn set_private_file(&self, name: &str, bytes: &[u8]) -> Result<()> {
        self.replace(name, bytes)
    }

    fn read(&self, name: &str) -> Result<Option<Vec<u8>>> {
        let mut out = Vec::new();
        match File::open(self.path.join(name)) {
            Ok(mut f) => f
                .read_to_end(&mut out)
                .with_context(|| format!("cannot read the file `{name}`"))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e).with_context(|| format!("cannot open the file `{name}`")),
        };
        Ok(Some(out))
    }

    /// Writes a new file and then renames it, so a power failure leaves the old or the new one.
    fn replace(&self, name: &str, bytes: &[u8]) -> Result<()> {
        let new = self.path.join(format!("{name}.new"));
        let mut f = private(&new, |o| o.write(true).create(true).truncate(true))?;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        fs::rename(&new, self.path.join(name))
            .with_context(|| format!("cannot write the file `{name}`"))
    }
}

/// Returns the statements, and the number of bytes at the end that are not complete.
fn parse_roster(bytes: &[u8]) -> Result<(Store, usize)> {
    let mut rest = bytes;
    let mut list = Vec::new();
    while let Some((size, tail)) = rest.split_first_chunk::<4>() {
        let size = u32::from_be_bytes(*size) as usize;
        let Some((one, tail)) = tail
            .split_at_checked(size)
            .filter(|_| size <= MAX_STATEMENT)
        else {
            break;
        };
        // A sync gets a damaged statement again from a different member.
        match Statement::parse(one) {
            Ok(s) => list.push(s),
            Err(e) => tracing::warn!("the roster file has a damaged statement: {e}"),
        }
        rest = tail;
    }
    let mut list = list.into_iter();
    let genesis = list.next().context("the roster file is damaged")?;
    let mut store = Store::new(genesis)?;
    store.insert(list);
    Ok((store, rest.len()))
}

/// Reads the roster of a folder that a different process can use now.
pub fn read_roster_file(dir: &Path) -> Result<Store> {
    let path = dir.join("roster");
    let bytes = fs::read(&path).with_context(|| format!("cannot read {}", path.display()))?;
    Ok(parse_roster(&bytes)?.0)
}

/// The public key of a folder that a different process can use now.
pub fn read_key_file(dir: &Path) -> Result<mush_core::Key> {
    Ok(read_seed(dir)?.public())
}

fn read_seed(dir: &Path) -> Result<Secret> {
    let seed = fs::read(dir.join("key")).context("cannot read the key of this device")?;
    let seed = seed
        .as_slice()
        .try_into()
        .context("the file `key` has a wrong size")?;
    Ok(Secret::from_seed(&seed))
}

pub(crate) struct Files {
    pub key: Secret,
    pub store: Store,
    pub presence: Vec<(Vec<u8>, u64)>,
}

/// Reads the files of a device with no lock.
pub(crate) fn read_files(dir: &Path) -> Result<Files> {
    if !dir.join("roster").exists() {
        bail!("this device is not in a mesh yet");
    }
    Ok(Files {
        key: read_seed(dir)?,
        store: read_roster_file(dir)?,
        presence: fs::read(dir.join("presence"))
            .ok()
            .and_then(|b| postcard::from_bytes(&b).ok())
            .unwrap_or_default(),
    })
}

fn frame(s: &Statement) -> Vec<u8> {
    [&(s.bytes().len() as u32).to_be_bytes(), s.bytes()].concat()
}

/// Opens a file that only the owner can read. On Windows, the folder gives this protection.
fn private(path: &Path, set: impl FnOnce(&mut OpenOptions) -> &mut OpenOptions) -> Result<File> {
    let mut o = OpenOptions::new();
    set(&mut o);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    o.open(path)
        .with_context(|| format!("cannot open {}", path.display()))
}

fn make_private_dir(path: &Path) -> std::io::Result<()> {
    let mut b = fs::DirBuilder::new();
    b.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
    b.create(path)
}
