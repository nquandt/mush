//! The PATH of all accounts on Windows. A terminal that opens after the change finds the programs
//! in the folder.
use crate::nrpt::{RegKey, wide};
use std::{io, path::Path, ptr};
use windows_sys::Win32::{
    System::Registry::{HKEY, HKEY_LOCAL_MACHINE, REG_EXPAND_SZ, REG_SZ},
    UI::WindowsAndMessaging::{
        HWND_BROADCAST, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_SETTINGCHANGE,
    },
};

const ENVIRONMENT: &str = r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment";

/// Adds the folder to the end of the PATH. Only an administrator or SYSTEM can do this.
pub fn add(dir: &Path) -> io::Result<()> {
    change(HKEY_LOCAL_MACHINE, ENVIRONMENT, dir, with)
}

/// Removes the folder from the PATH.
pub fn remove(dir: &Path) -> io::Result<()> {
    change(HKEY_LOCAL_MACHINE, ENVIRONMENT, dir, without)
}

fn same(entry: &str, dir: &str) -> bool {
    let clean = |s: &str| {
        s.trim()
            .trim_matches('"')
            .trim_end_matches('\\')
            .to_lowercase()
    };
    clean(entry) == clean(dir)
}

fn with(path: &str, dir: &str) -> String {
    if path.split(';').any(|e| same(e, dir)) {
        path.to_owned()
    } else if path.is_empty() || path.ends_with(';') {
        format!("{path}{dir}")
    } else {
        format!("{path};{dir}")
    }
}

fn without(path: &str, dir: &str) -> String {
    let rest: Vec<_> = path.split(';').filter(|e| !same(e, dir)).collect();
    rest.join(";")
}

/// Writes only if the text changes. Entries such as `%SystemRoot%` and the kind of the value stay.
fn change(root: HKEY, key: &str, dir: &Path, edit: fn(&str, &str) -> String) -> io::Result<()> {
    let wrong = |what| io::Error::new(io::ErrorKind::InvalidData, what);
    let dir = dir
        .to_str()
        .ok_or_else(|| wrong("the folder is not text"))?;
    let key = RegKey::open(root, key)?.ok_or(io::ErrorKind::NotFound)?;
    let (kind, old) = match key.get("Path")? {
        Some((kind, _)) if kind != REG_SZ && kind != REG_EXPAND_SZ => {
            return Err(wrong("the PATH in the registry is not text"));
        }
        // A text that is not correct gives an error, because a repair could lose an entry.
        Some((kind, data)) => {
            let units: Vec<u16> = data
                .chunks_exact(2)
                .map(|b| u16::from_le_bytes([b[0], b[1]]))
                .collect();
            let end = units.iter().position(|c| *c == 0).unwrap_or(units.len());
            let text = String::from_utf16(&units[..end])
                .map_err(|_| wrong("the PATH in the registry is not correct text"))?;
            (kind, text)
        }
        None => (REG_EXPAND_SZ, String::new()),
    };
    let new = edit(&old, dir);
    if new == old {
        return Ok(());
    }
    key.set("Path", kind, &crate::nrpt::bytes(&wide(&new)))?;
    if root == HKEY_LOCAL_MACHINE {
        tell_programs();
    }
    Ok(())
}

/// The desktop reads the PATH again, so a new terminal has it with no new sign-in.
fn tell_programs() {
    let name = wide("Environment");
    // SAFETY: the name ends with 0 and lives until the call returns. A null result is permitted.
    unsafe {
        SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_SETTINGCHANGE,
            0,
            name.as_ptr() as isize,
            SMTO_ABORTIFHUNG,
            500,
            ptr::null_mut(),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RegDeleteTreeW};

    const DIR: &str = r"C:\Program Files\mush";

    #[test]
    fn the_folder_is_in_the_path_one_time() {
        assert_eq!(with("", DIR), DIR);
        assert_eq!(with(r"C:\a", DIR), format!(r"C:\a;{DIR}"));
        assert_eq!(with(r"C:\a;", DIR), format!(r"C:\a;{DIR}"));
        for there in [
            r"c:\program files\MUSH\;C:\a",
            "\"C:\\Program Files\\mush\"",
        ] {
            assert_eq!(with(there, DIR), there);
        }
        // A folder with a longer name is a different folder.
        let other = r"C:\Program Files\mushroom";
        assert_eq!(with(other, DIR), format!("{other};{DIR}"));
        assert_eq!(
            without(&format!(r"C:\a;{DIR}\;;{other}"), DIR),
            format!(r"C:\a;;{other}")
        );
    }

    /// Uses a key of this user, not the real PATH.
    #[test]
    fn the_other_entries_and_the_kind_stay() {
        let path = format!(r"Software\mush-test-path-{}", std::process::id());
        let root = HKEY_CURRENT_USER;
        let key = RegKey::create(root, &path).unwrap();
        // Longer than the limit of old tools (2047 characters).
        let old = format!(r"%SystemRoot%\system32;{}", r"C:\folder;".repeat(300));
        for kind in [REG_SZ, REG_EXPAND_SZ] {
            let data = crate::nrpt::bytes(&wide(&old));
            key.set("Path", kind, &data).unwrap();
            change(root, &path, Path::new(DIR), with).unwrap();
            let new = crate::nrpt::bytes(&wide(&format!("{old}{DIR}")));
            assert_eq!(key.get("Path").unwrap(), Some((kind, new)));
            change(root, &path, Path::new(DIR), without).unwrap();
            let (k, back) = key.get("Path").unwrap().unwrap();
            let want = crate::nrpt::bytes(&wide(old.trim_end_matches(';')));
            assert_eq!((k, back), (kind, want));
        }
        // SAFETY: the path ends with 0. It is the key of this test.
        assert_eq!(unsafe { RegDeleteTreeW(root, wide(&path).as_ptr()) }, 0);
    }
}
