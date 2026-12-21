//! Collects the facts of this machine and sends them to the mesh. See `docs/facts.md`.
use mush_core::{Id, Key};
use mush_net::{
    Node,
    facts::{Disk, Facts},
};
use std::{collections::BTreeMap, time::Duration};
use sysinfo::{CpuRefreshKind, Disks, MemoryRefreshKind, RefreshKind, System};

/// A new record each 15 minutes. The facts change slowly, and each record goes to all members.
const PERIOD: Duration = Duration::from_secs(15 * 60);
/// At most this number of disks in a record.
const MAX_DISKS: usize = 16;

/// File systems that are not real disks: snaps, containers and memory.
const SKIP_FS: &[&str] = &[
    "squashfs", "overlay", "tmpfs", "devtmpfs", "ramfs", "iso9660",
];

/// The facts of this machine now. The mesh, the key and the number come from the node.
pub fn collect() -> anyhow::Result<Facts> {
    let sys = System::new_with_specifics(
        RefreshKind::nothing()
            .with_cpu(CpuRefreshKind::nothing())
            .with_memory(MemoryRefreshKind::everything()),
    )?;
    let cpus = sys.cpus();
    let cpu = cpus
        .first()
        .map(|c| c.brand().trim().to_string())
        .unwrap_or_default();
    let threads = cpus.len() as u32;
    let mut disks: Vec<Disk> = Vec::new();
    let all = Disks::new_with_refreshed_list()?;
    for d in &all {
        let fs = d.file_system().to_string_lossy().to_string();
        let mount = d.mount_point().to_string_lossy().to_string();
        if d.total_space() == 0
            || SKIP_FS.contains(&fs.as_str())
            || disks.iter().any(|x| x.mount == mount)
        {
            continue;
        }
        disks.push(Disk {
            mount,
            fs,
            total: d.total_space(),
            free: d.available_space(),
            removable: d.is_removable(),
        });
    }
    // The disks of the system first, then the large ones.
    disks.sort_by_key(|d| {
        (
            d.removable,
            !is_system(&d.mount),
            std::cmp::Reverse(d.total),
        )
    });
    disks.truncate(MAX_DISKS);
    let load = System::load_average().unwrap_or_default();
    Ok(Facts {
        mesh: Id([0; 32]),
        key: Key([0; 32]),
        number: 0,
        host: System::host_name().unwrap_or_default(),
        system: System::long_os_version()
            .or_else(|_| System::name())
            .unwrap_or_default(),
        kernel: System::kernel_version().unwrap_or_default(),
        arch: System::cpu_arch(),
        cpu,
        cores: System::physical_core_count().unwrap_or(0) as u32,
        threads,
        memory: sys.total_memory(),
        memory_used: sys.used_memory(),
        swap: sys.total_swap(),
        swap_used: sys.used_swap(),
        disks,
        boot: System::boot_time().unwrap_or(0),
        load: [load.one as f32, load.five as f32, load.fifteen as f32],
        more: BTreeMap::new(),
    })
}

fn is_system(mount: &str) -> bool {
    mount == "/" || mount.eq_ignore_ascii_case("C:\\") || mount == "/System/Volumes/Data"
}

/// Sends a new facts record when the daemon starts, then each [`PERIOD`].
pub async fn run(node: Node) {
    // Wait for the first neighbors, so the first record goes out at once.
    for _ in 0..60 {
        if !node.connected().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    loop {
        match tokio::task::spawn_blocking(collect).await {
            Ok(Ok(f)) => {
                if let Err(e) = node.publish_facts(f) {
                    tracing::warn!("facts: {e:#}");
                }
            }
            Ok(Err(e)) => tracing::warn!("facts: {e:#}"),
            Err(e) => tracing::warn!("facts: {e}"),
        }
        tokio::time::sleep(PERIOD).await;
    }
}

// ---- the command `mush facts` ----

fn gb(bytes: u64) -> String {
    let g = bytes as f64 / (1u64 << 30) as f64;
    if g >= 100.0 {
        format!("{g:.0} GB")
    } else {
        format!("{g:.1} GB")
    }
}

fn up(boot: u64) -> String {
    let now = mush_net::now_ms() / 1000;
    if boot == 0 || boot > now {
        return "-".into();
    }
    let s = now - boot;
    match s {
        0..=7199 => format!("{} min", s / 60),
        7200..=172_799 => format!("{} h", s / 3600),
        _ => format!("{} days", s / 86_400),
    }
}

/// The disk of the system, or the first one.
fn main_disk(f: &Facts) -> Option<&Disk> {
    f.disks
        .iter()
        .find(|d| is_system(&d.mount))
        .or(f.disks.first())
}

/// `mush facts`: a table of all machines, or all facts of one machine.
pub async fn show(node: &Node, machine: Option<&str>) -> anyhow::Result<()> {
    crate::owner::need(node, mush_core::Caps::VIEW)?;
    node.reach(2).await;
    let r = node.roster();
    let all = node.facts();
    if let Some(name) = machine {
        let key = crate::owner::one_machine(&r, name)?;
        let Some(h) = all.get(&key) else {
            println!("No facts from {name} yet. A machine sends them from version 0.1.3.");
            return Ok(());
        };
        let f = &h.facts;
        let rows: [(&str, String); 9] = [
            ("Host", f.host.clone()),
            ("System", f.system.clone()),
            ("Kernel", f.kernel.clone()),
            (
                "CPU",
                format!(
                    "{} ({} cores, {} threads, {})",
                    f.cpu, f.cores, f.threads, f.arch
                ),
            ),
            (
                "Memory",
                format!("{} of {} used", gb(f.memory_used), gb(f.memory)),
            ),
            (
                "Swap",
                format!("{} of {} used", gb(f.swap_used), gb(f.swap)),
            ),
            (
                "Load",
                format!("{:.2} {:.2} {:.2}", f.load[0], f.load[1], f.load[2]),
            ),
            ("Up", up(f.boot)),
            ("Collected", crate::owner::ago(f.number)),
        ];
        for (k, v) in rows {
            println!("{k:<10} {v}");
        }
        for (k, v) in &f.more {
            println!("{k:<10} {v}");
        }
        println!();
        let mut disks = vec![["DISK", "FS", "SIZE", "FREE", ""].map(String::from)];
        for d in &f.disks {
            disks.push([
                d.mount.clone(),
                d.fs.clone(),
                gb(d.total),
                gb(d.free),
                if d.removable {
                    "removable".into()
                } else {
                    String::new()
                },
            ]);
        }
        crate::owner::print_table(&disks);
        return Ok(());
    }
    let mut rows = vec![
        [
            "NAME",
            "SYSTEM",
            "CPU",
            "MEMORY",
            "DISK FREE",
            "UP",
            "COLLECTED",
        ]
        .map(String::from),
    ];
    let mut missing = vec![];
    for (k, m) in &r.machines {
        if m.state == mush_core::MachineState::Removed {
            continue;
        }
        let Some(h) = all.get(k) else {
            missing.push(m.name.clone());
            continue;
        };
        let f = &h.facts;
        rows.push([
            m.name.clone(),
            f.system.clone(),
            format!("{}/{} {}", f.cores, f.threads, f.arch),
            format!("{} / {}", gb(f.memory_used), gb(f.memory)),
            main_disk(f).map_or("-".into(), |d| format!("{} / {}", gb(d.free), gb(d.total))),
            up(f.boot),
            crate::owner::ago(f.number),
        ]);
    }
    rows[1..].sort();
    crate::owner::print_table(&rows);
    if !missing.is_empty() {
        missing.sort();
        println!(
            "\nNo facts yet from: {}. A machine sends them from version 0.1.3.",
            missing.join(", ")
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn collects_the_facts_of_this_computer() {
        let f = super::collect().unwrap();
        assert!(f.threads > 0, "{f:?}");
        assert!(f.memory > 0 && f.memory_used <= f.memory, "{f:?}");
        assert!(!f.arch.is_empty() && !f.system.is_empty(), "{f:?}");
        assert!(!f.disks.is_empty(), "{f:?}");
    }
}
