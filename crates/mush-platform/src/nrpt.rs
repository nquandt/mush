//! One rule in the Name Resolution Policy Table of Windows: the names with one ending go to one
//! DNS server. The rule has the same form as a rule of `Add-DnsClientNrptRule`.
use std::{io, net::Ipv4Addr, ptr};
use windows_sys::Win32::{
    Foundation::{ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_NO_MORE_ITEMS},
    System::{
        Registry::{
            HKEY, HKEY_LOCAL_MACHINE, KEY_ALL_ACCESS, KEY_READ, REG_DWORD, REG_MULTI_SZ,
            REG_OPTION_NON_VOLATILE, REG_SZ, RRF_RT_REG_SZ, RegCloseKey, RegCreateKeyExW,
            RegDeleteTreeW, RegEnumKeyExW, RegGetValueW, RegOpenKeyExW, RegQueryValueExW,
            RegSetValueExW,
        },
        Services::{
            CloseServiceHandle, ControlService, OpenSCManagerW, OpenServiceW, SC_MANAGER_CONNECT,
            SERVICE_CONTROL_PARAMCHANGE, SERVICE_PAUSE_CONTINUE, SERVICE_STATUS,
        },
    },
};

const RULES: &str = r"SYSTEM\CurrentControlSet\Services\Dnscache\Parameters\DnsPolicyConfig";
/// The key of the rule of mush. It is always the same, so there is never a second rule.
const ID: &str = "{6D757368-6E72-4074-8001-6D6573686E73}";
/// mush removes only rules with this comment.
const COMMENT: &str = "mush";

pub(crate) fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn done(code: u32) -> io::Result<()> {
    if code == 0 {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(code as i32))
    }
}

pub(crate) struct RegKey(HKEY);

impl Drop for RegKey {
    fn drop(&mut self) {
        // SAFETY: the key is open.
        unsafe { RegCloseKey(self.0) };
    }
}

impl RegKey {
    pub(crate) fn open(root: HKEY, path: &str) -> io::Result<Option<RegKey>> {
        let mut key = ptr::null_mut();
        // SAFETY: the path ends with 0, and `key` is valid.
        let code = unsafe {
            RegOpenKeyExW(
                root,
                wide(path).as_ptr(),
                0,
                KEY_READ | KEY_ALL_ACCESS,
                &mut key,
            )
        };
        if code == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        done(code).map(|()| Some(RegKey(key)))
    }

    pub(crate) fn create(root: HKEY, path: &str) -> io::Result<RegKey> {
        let mut key = ptr::null_mut();
        // SAFETY: the path ends with 0, `key` is valid, and the null pointers are permitted.
        done(unsafe {
            RegCreateKeyExW(
                root,
                wide(path).as_ptr(),
                0,
                ptr::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_ALL_ACCESS,
                ptr::null(),
                &mut key,
                ptr::null_mut(),
            )
        })?;
        Ok(RegKey(key))
    }

    fn children(&self) -> io::Result<Vec<String>> {
        let mut out = Vec::new();
        loop {
            // The name of a key has at most 255 characters.
            let mut name = [0u16; 256];
            let mut len = name.len() as u32;
            // SAFETY: `name` has room for `len` characters. The null pointers are permitted.
            let code = unsafe {
                RegEnumKeyExW(
                    self.0,
                    out.len() as u32,
                    name.as_mut_ptr(),
                    &mut len,
                    ptr::null(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                )
            };
            if code == ERROR_NO_MORE_ITEMS {
                return Ok(out);
            }
            done(code)?;
            out.push(String::from_utf16_lossy(&name[..len as usize]));
        }
    }

    /// Has the rule `child` the comment of mush? A longer comment gives an error code: not ours.
    fn is_ours(&self, child: &str) -> bool {
        let mut text = [0u16; 16];
        let mut size = size_of_val(&text) as u32;
        // SAFETY: the names end with 0, and `text` has `size` bytes.
        let code = unsafe {
            RegGetValueW(
                self.0,
                wide(child).as_ptr(),
                wide("Comment").as_ptr(),
                RRF_RT_REG_SZ,
                ptr::null_mut(),
                text.as_mut_ptr().cast(),
                &mut size,
            )
        };
        code == 0 && text.starts_with(&wide(COMMENT))
    }

    /// The kind and the data of a value, with no change to entries such as `%SystemRoot%`.
    pub(crate) fn get(&self, name: &str) -> io::Result<Option<(u32, Vec<u8>)>> {
        let name = wide(name);
        // An empty buffer would only ask for the size.
        let mut data = vec![0; 1024];
        loop {
            let (mut kind, mut size) = (0, data.len() as u32);
            // SAFETY: the name ends with 0, and `data` has room for `size` bytes.
            let code = unsafe {
                RegQueryValueExW(
                    self.0,
                    name.as_ptr(),
                    ptr::null(),
                    &mut kind,
                    data.as_mut_ptr(),
                    &mut size,
                )
            };
            match code {
                ERROR_FILE_NOT_FOUND => return Ok(None),
                ERROR_MORE_DATA => data.resize(size as usize, 0),
                _ => {
                    done(code)?;
                    data.truncate(size as usize);
                    return Ok(Some((kind, data)));
                }
            }
        }
    }

    pub(crate) fn set(&self, name: &str, kind: u32, bytes: &[u8]) -> io::Result<()> {
        // SAFETY: the name ends with 0, and the pointer and the length are of `bytes`.
        done(unsafe {
            RegSetValueExW(
                self.0,
                wide(name).as_ptr(),
                0,
                kind,
                bytes.as_ptr(),
                bytes.len() as u32,
            )
        })
    }

    fn text(&self, name: &str, value: &str) -> io::Result<()> {
        self.set(name, REG_SZ, &bytes(&wide(value)))
    }

    fn number(&self, name: &str, value: u32) -> io::Result<()> {
        self.set(name, REG_DWORD, &value.to_le_bytes())
    }
}

pub(crate) fn bytes(text: &[u16]) -> Vec<u8> {
    text.iter().flat_map(|c| c.to_le_bytes()).collect()
}

/// Sends the names that end with `.suffix` to `server`. `None` removes the rule. Rules of other
/// programs stay. Only an administrator or SYSTEM can do this.
pub fn set(suffix: Option<&str>, server: Ipv4Addr) -> io::Result<()> {
    write(HKEY_LOCAL_MACHINE, RULES, suffix, server)?;
    reload()
}

fn write(root: HKEY, path: &str, suffix: Option<&str>, server: Ipv4Addr) -> io::Result<()> {
    if let Some(rules) = RegKey::open(root, path)? {
        for child in rules.children()? {
            if rules.is_ours(&child) {
                // SAFETY: the name ends with 0.
                done(unsafe { RegDeleteTreeW(rules.0, wide(&child).as_ptr()) })?;
            }
        }
    }
    let Some(suffix) = suffix else {
        return Ok(());
    };
    let rule = RegKey::create(root, &format!(r"{path}\{ID}"))?;
    // The comment is first: after a failure, the next call finds this rule and removes it.
    rule.text("Comment", COMMENT)?;
    rule.text("DisplayName", "")?;
    rule.text("IPSECCARestriction", "")?;
    rule.text("GenericDNSServers", &server.to_string())?;
    // 8: the rule has the field GenericDNSServers.
    rule.number("ConfigOptions", 8)?;
    // A list of texts that ends with an empty text.
    let mut names = wide(&format!(".{suffix}"));
    names.push(0);
    rule.set("Name", REG_MULTI_SZ, &bytes(&names))?;
    rule.number("Version", 2)
}

/// Tells the DNS client of Windows to read its settings again.
fn reload() -> io::Result<()> {
    // SAFETY: the names end with 0, `status` is valid, and each handle closes one time.
    unsafe {
        let m = OpenSCManagerW(ptr::null(), ptr::null(), SC_MANAGER_CONNECT);
        if m.is_null() {
            return Err(io::Error::last_os_error());
        }
        let s = OpenServiceW(m, wide("Dnscache").as_ptr(), SERVICE_PAUSE_CONTINUE);
        let result = if s.is_null() {
            Err(io::Error::last_os_error())
        } else {
            let mut status: SERVICE_STATUS = std::mem::zeroed();
            let ok = ControlService(s, SERVICE_CONTROL_PARAMCHANGE, &mut status);
            let e = io::Error::last_os_error();
            CloseServiceHandle(s);
            if ok == 0 { Err(e) } else { Ok(()) }
        };
        CloseServiceHandle(m);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::System::Registry::HKEY_CURRENT_USER;

    /// Uses a key of this user, not the real rules.
    #[test]
    fn it_changes_only_the_rule_of_mush() {
        let path = format!(r"Software\mush-test-{}", std::process::id());
        let ip = Ipv4Addr::new(127, 63, 255, 53);
        let root = HKEY_CURRENT_USER;
        for (name, comment) in [("other", "mushroom"), ("old", COMMENT), ("empty", "")] {
            let k = RegKey::create(root, &format!(r"{path}\{name}")).unwrap();
            k.text("Comment", comment).unwrap();
        }
        let list = || {
            let mut l = RegKey::open(root, &path)
                .unwrap()
                .unwrap()
                .children()
                .unwrap();
            l.sort();
            l
        };
        write(root, &path, Some("one.test"), ip).unwrap();
        write(root, &path, Some("two.test"), ip).unwrap();
        assert_eq!(list(), ["empty", "other", ID].map(String::from));
        let rules = RegKey::open(root, &path).unwrap().unwrap();
        assert!(rules.is_ours(ID));
        write(root, &path, None, ip).unwrap();
        assert_eq!(list(), ["empty", "other"].map(String::from));
        // SAFETY: the path ends with 0. It is the key of this test.
        done(unsafe { RegDeleteTreeW(root, wide(&path).as_ptr()) }).unwrap();
        // No rules at all is not an error.
        write(root, &path, None, ip).unwrap();
    }
}
