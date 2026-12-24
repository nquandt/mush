//! The helper tells the system to send only the name ending of the mesh to `mushd`
//! (section 10.1 of the architecture). All other DNS queries stay as they are.
//!
//! - Windows: one NRPT rule with the comment `mush`.
//! - macOS: a file in `/etc/resolver`, and loopback aliases for the addresses of `mushd`.
//! - Linux with systemd-resolved: a dummy link `mush0` with a routing domain `~<ending>`.
//!
//! The helper runs as root or as LocalSystem. It reads the name ending from its own roster,
//! so `mushd` cannot change the system setting.
use crate::dns;
use anyhow::Result;
use mush_core::{Roster, policy};
use std::net::Ipv4Addr;

/// What the system has now. The helper changes the system only when this changes.
#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub struct Wanted {
    pub suffix: Option<String>,
    /// The local addresses. Only macOS needs them as aliases.
    pub addresses: Vec<Ipv4Addr>,
}

pub fn wanted(r: &Roster) -> Wanted {
    let suffix = policy::suffix(r);
    let mut addresses: Vec<Ipv4Addr> = if suffix.is_some() || !policy::rules(r).is_empty() {
        policy::local_addresses(r).into_values().collect()
    } else {
        vec![]
    };
    if suffix.is_some() {
        addresses.push(dns::ADDRESS);
    }
    #[cfg(all(target_os = "macos", feature = "portal"))]
    if r.settings
        .get(policy::PORTAL_NAME)
        .is_some_and(|v| !v.is_empty())
    {
        addresses.push(crate::door::ADDRESS);
    }
    addresses.sort();
    Wanted { suffix, addresses }
}

/// Makes the system the same as `w`. `old` is the last state that this helper set.
pub fn apply(old: &Wanted, w: &Wanted) -> Result<()> {
    imp::apply(old, w)
}

#[cfg(windows)]
mod imp {
    use super::*;

    pub fn apply(old: &Wanted, w: &Wanted) -> Result<()> {
        if old.suffix == w.suffix && old != &Wanted::default() {
            return Ok(());
        }
        let mut script = String::from(
            "$ErrorActionPreference='Stop'; \
             Get-DnsClientNrptRule | Where-Object { $_.Comment -eq 'mush' } | \
             ForEach-Object { Remove-DnsClientNrptRule -Name $_.Name -Force }; ",
        );
        if let Some(s) = &w.suffix {
            script.push_str(&format!(
                "Add-DnsClientNrptRule -Namespace '.{s}' -NameServers '{}' -Comment 'mush' | Out-Null; ",
                dns::ADDRESS
            ));
        }
        script.push_str("Clear-DnsClientCache");
        crate::install::run(
            "powershell.exe",
            &["-NoProfile", "-NonInteractive", "-Command", &script],
        )?;
        Ok(())
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use super::*;
    use std::fs;

    const DIR: &str = "/etc/resolver";
    const MARK: &str = "# mush: the names of the mesh. mush changes this file.";

    pub fn apply(old: &Wanted, w: &Wanted) -> Result<()> {
        // A restart of macOS removes the aliases, so add each one again.
        for ip in &w.addresses {
            let has = crate::install::run("ifconfig", &["lo0"])
                .is_ok_and(|o| o.contains(&format!("inet {ip} ")));
            if !has {
                crate::install::run("ifconfig", &["lo0", "alias", &ip.to_string(), "up"])?;
            }
        }
        for ip in old.addresses.iter().filter(|ip| !w.addresses.contains(ip)) {
            let _ = crate::install::run("ifconfig", &["lo0", "-alias", &ip.to_string()]);
        }
        // Remove the files of an old name ending. Only files that mush wrote.
        if let Ok(entries) = fs::read_dir(DIR) {
            for e in entries.flatten() {
                let ours = fs::read_to_string(e.path()).is_ok_and(|t| t.starts_with(MARK));
                let name = e.file_name().to_string_lossy().into_owned();
                if ours && w.suffix.as_deref() != Some(&name) {
                    fs::remove_file(e.path())?;
                }
            }
        }
        if let Some(s) = &w.suffix {
            fs::create_dir_all(DIR)?;
            fs::write(
                format!("{DIR}/{s}"),
                format!("{MARK}\nnameserver {}\nport 53\n", dns::ADDRESS),
            )?;
        }
        Ok(())
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod imp {
    use super::*;
    use crate::install::run;

    const LINK: &str = "mush0";

    pub fn apply(old: &Wanted, w: &Wanted) -> Result<()> {
        if old.suffix == w.suffix && old != &Wanted::default() && link_up() {
            return Ok(());
        }
        let Some(s) = &w.suffix else {
            let _ = run("ip", &["link", "del", LINK]);
            return Ok(());
        };
        if run("resolvectl", &["status"]).is_err() {
            anyhow::bail!(
                "this system has no systemd-resolved. Send the queries for {s} to {} by hand",
                dns::ADDRESS
            );
        }
        if !link_up() {
            let _ = run("ip", &["link", "add", LINK, "type", "dummy"]);
            run("ip", &["link", "set", LINK, "up"])?;
            // systemd-resolved uses only a link with an address.
            let _ = run("ip", &["addr", "add", "169.254.53.53/32", "dev", LINK]);
        }
        let ip = dns::ADDRESS.to_string();
        run("resolvectl", &["dns", LINK, &ip])?;
        run("resolvectl", &["domain", LINK, &format!("~{s}")])?;
        run("resolvectl", &["default-route", LINK, "false"])?;
        Ok(())
    }

    fn link_up() -> bool {
        run("ip", &["link", "show", LINK]).is_ok_and(|o| o.contains("UP"))
    }
}

/// The task of the helper: it checks the roster each minute.
pub async fn keep(roster: impl Fn() -> Option<Roster> + Send + 'static) {
    let mut now = Wanted::default();
    let mut told = String::new();
    loop {
        if let Some(r) = roster() {
            let w = wanted(&r);
            if w != now || w.suffix.is_some() {
                match apply(&now, &w) {
                    Ok(()) => {
                        if w != now {
                            tracing::info!("names: {}", w.suffix.as_deref().unwrap_or("off"));
                        }
                        now = w;
                        told.clear();
                    }
                    Err(e) => {
                        let text = format!("{e:#}");
                        if text != told {
                            tracing::warn!("cannot set the names of the mesh: {text}");
                            told = text;
                        }
                    }
                }
            }
        }
        tokio::time::sleep(std::time::Duration::from_secs(60)).await;
    }
}
