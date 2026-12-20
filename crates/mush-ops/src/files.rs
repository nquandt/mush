//! A copy of one file. It can continue after a break, and the target appears only when it is complete.
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};

/// What identifies the content of a file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Meta {
    pub size: u64,
    pub hash: [u8; 32],
    /// The permissions on Linux and macOS.
    pub mode: Option<u32>,
}

fn at(path: &Path) -> String {
    path.display().to_string()
}

/// `~` is the home folder, and a relative path starts in the current folder.
pub fn expand(path: &str) -> PathBuf {
    let home = || std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" });
    match path.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with(['/', '\\']) => match home() {
            Some(h) => PathBuf::from(h).join(rest.trim_start_matches(['/', '\\'])),
            None => path.into(),
        },
        _ if path.is_empty() => ".".into(),
        _ => path.into(),
    }
}

/// Opens a file to send it, and reads it one time for the hash.
pub fn open(path: &Path) -> Result<(File, Meta)> {
    let mut file = File::open(path).with_context(|| format!("cannot open {}", at(path)))?;
    let info = file.metadata()?;
    if !info.is_file() {
        bail!("{} is not a file", at(path));
    }
    let mut hash = blake3::Hasher::new();
    let size = copy(&mut file, &mut hash, u64::MAX)
        .with_context(|| format!("cannot read {}", at(path)))?;
    #[cfg(unix)]
    let mode = Some(std::os::unix::fs::PermissionsExt::mode(&info.permissions()) & 0o777);
    #[cfg(not(unix))]
    let mode = None;
    Ok((
        file,
        Meta {
            size,
            hash: *hash.finalize().as_bytes(),
            mode,
        },
    ))
}

fn copy(from: &mut File, to: &mut blake3::Hasher, max: u64) -> std::io::Result<u64> {
    let mut buf = vec![0; 256 * 1024];
    let mut done = 0;
    while done < max {
        let n = (max - done).min(buf.len() as u64) as usize;
        let n = from.read(&mut buf[..n])?;
        if n == 0 {
            break;
        }
        to.update(&buf[..n]);
        done += n as u64;
    }
    Ok(done)
}

/// Goes to the place where the other side wants to continue.
pub fn skip(file: &mut File, meta: &Meta, start: u64) -> Result<()> {
    if start > meta.size {
        bail!("the other side wants a part after the end of the file");
    }
    file.seek(SeekFrom::Start(start))?;
    Ok(())
}

/// A file that arrives.
pub struct Incoming {
    target: PathBuf,
    part: PathBuf,
    file: File,
    hash: blake3::Hasher,
    done: u64,
    meta: Meta,
}

impl Incoming {
    /// `name` is the name of the source. It is in use when `target` is a folder.
    pub fn open(target: &Path, name: &str, meta: Meta) -> Result<Incoming> {
        let mut target = target.to_owned();
        if target.is_dir() {
            if name.is_empty() || name.contains(['/', '\\', ':']) || name == ".." || name == "." {
                bail!(
                    "{} is a folder, and the source has no good name",
                    at(&target)
                );
            }
            target.push(name);
            if target.is_dir() {
                bail!("{} is a folder", at(&target));
            }
        }
        if target.to_string_lossy().ends_with(['/', '\\']) {
            bail!("the folder {} does not exist", at(&target));
        }
        // Write through a link, and do not replace the link.
        if let Ok(real) = fs::canonicalize(&target) {
            target = real;
        }
        let name = target
            .file_name()
            .context("the target has no file name")?
            .to_string_lossy()
            .into_owned();
        let id: String = meta.hash[..8].iter().map(|b| format!("{b:02x}")).collect();
        let part = target.with_file_name(format!(".{name}.{id}.mush-part"));
        let mut o = OpenOptions::new();
        o.read(true).write(true).create(true).truncate(false);
        // Do not follow a link that a different account put at this name.
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            let no_follow = if cfg!(target_os = "macos") {
                0x100
            } else {
                NO_FOLLOW
            };
            o.mode(0o600).custom_flags(no_follow);
        }
        let mut file = o
            .open(&part)
            .with_context(|| format!("cannot write to {}", at(&target)))?;
        // The part can be longer than the data that is really on the disk. The last hash shows this.
        let mut hash = blake3::Hasher::new();
        let mut done = 0;
        if file.metadata()?.len() <= meta.size {
            done = copy(&mut file, &mut hash, meta.size)?;
        } else {
            file.set_len(0)?;
        }
        file.seek(SeekFrom::Start(done))?;
        Ok(Incoming {
            target,
            part,
            file,
            hash,
            done,
            meta,
        })
    }

    /// The number of bytes that this side has.
    pub fn done(&self) -> u64 {
        self.done
    }

    pub fn complete(&self) -> bool {
        self.done == self.meta.size
    }

    pub fn write(&mut self, bytes: &[u8]) -> Result<()> {
        if self.done + bytes.len() as u64 > self.meta.size {
            bail!("the other side sent too much data");
        }
        self.file
            .write_all(bytes)
            .with_context(|| format!("cannot write to {}", at(&self.target)))?;
        self.hash.update(bytes);
        self.done += bytes.len() as u64;
        Ok(())
    }

    /// Checks the hash, and then gives the file its name.
    pub fn finish(self) -> Result<PathBuf> {
        if !self.complete() {
            bail!("the file is not complete");
        }
        if *self.hash.finalize().as_bytes() != self.meta.hash {
            drop(self.file);
            let _ = fs::remove_file(&self.part);
            bail!(
                "the data is not equal to the source. The source changed during the copy, \
                 or a part was damaged. Try again"
            );
        }
        self.file.sync_all()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let old = fs::metadata(&self.target)
                .ok()
                .map(|m| m.permissions().mode() & 0o777);
            let mode = old.or(self.meta.mode).unwrap_or(0o644);
            self.file
                .set_permissions(fs::Permissions::from_mode(mode))?;
        }
        drop(self.file);
        fs::rename(&self.part, &self.target)
            .with_context(|| format!("cannot write {}", at(&self.target)))?;
        Ok(self.target)
    }
}

/// `O_NOFOLLOW` on Linux. ARM has a different number than x86.
#[cfg(unix)]
const NO_FOLLOW: i32 = if cfg!(any(target_arch = "aarch64", target_arch = "arm")) {
    0x8000
} else {
    0x20000
};

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("mush-files-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        p
    }

    #[test]
    fn a_copy_continues_after_a_break() {
        let d = folder("break");
        let data: Vec<u8> = (0..100_000u32).flat_map(|i| i.to_le_bytes()).collect();
        fs::write(d.join("source"), &data).unwrap();
        let (_, meta) = open(&d.join("source")).unwrap();
        let mut i = Incoming::open(&d.join("target"), "source", meta.clone()).unwrap();
        i.write(&data[..123_456]).unwrap();
        drop(i);
        assert!(!d.join("target").exists());
        let mut i = Incoming::open(&d.join("target"), "source", meta).unwrap();
        assert_eq!(i.done(), 123_456);
        i.write(&data[123_456..]).unwrap();
        i.finish().unwrap();
        assert_eq!(fs::read(d.join("target")).unwrap(), data);
        assert_eq!(fs::read_dir(&d).unwrap().count(), 2);
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn wrong_data_does_not_replace_the_target() {
        let d = folder("wrong");
        fs::write(d.join("source"), b"good data").unwrap();
        fs::write(d.join("target"), b"old").unwrap();
        let (_, meta) = open(&d.join("source")).unwrap();
        let mut i = Incoming::open(&d.join("target"), "", meta).unwrap();
        i.write(b"evil data").unwrap();
        assert!(i.finish().is_err());
        assert_eq!(fs::read(d.join("target")).unwrap(), b"old");
        assert_eq!(fs::read_dir(&d).unwrap().count(), 2);
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_folder_gets_the_name_of_the_source() {
        let d = folder("name");
        fs::write(d.join("empty"), b"").unwrap();
        fs::create_dir(d.join("in")).unwrap();
        let (_, meta) = open(&d.join("empty")).unwrap();
        assert!(Incoming::open(&d.join("in"), "../x", meta.clone()).is_err());
        let i = Incoming::open(&d.join("in"), "empty", meta).unwrap();
        assert!(i.finish().unwrap().ends_with("empty"));
        assert!(d.join("in").join("empty").exists());
        fs::remove_dir_all(d).unwrap();
    }
}
