//! The side of the machine. It starts the process and moves its input and output.
use crate::{
    Down, Op, PIECE, Up, What, Who,
    seal::{self, Reader, Receiver, Sender, Writer},
};
use anyhow::{Context, Result, bail};
use mush_core::{Caps, Id, Key};
use mush_platform::{Run, Running};
use std::{
    fs::File,
    io::{Read, Write},
    time::Duration,
};
use tokio::{
    sync::mpsc,
    time::{Instant, interval_at, timeout},
};
use tracing::{debug, info};

const ALIVE: Duration = Duration::from_secs(30);

/// What the helper knows about the mesh.
pub trait Gate: Send + Sync {
    fn mesh(&self) -> Id;
    fn machine(&self) -> Key;
    /// The rights of a key now, from statements that the helper checked itself.
    fn caps(&self, key: &Key) -> Result<Caps>;
    /// The account for `Who::Default`. `None` is the account of this process.
    fn default_user(&self) -> Option<String>;
    /// Can this process start work as a different account?
    fn can_change_user(&self) -> bool;
    fn record(&self, key: &Key, op: &Op, result: &str);
    /// The command that starts `worker::run`.
    fn worker(&self) -> Vec<String>;
}

/// Does one request, from the first byte to the last one.
pub async fn serve(gate: &dyn Gate, from: Reader, to: Writer) -> Result<()> {
    let (key, op, tx, rx) = seal::answer(from, to, gate.mesh(), &gate.machine()).await?;
    let allowed = gate.caps(&key).and_then(|caps| {
        let needs = needs(gate, &op);
        if !caps.has(needs) {
            bail!("this device does not have the right `{needs}`");
        }
        Ok(())
    });
    let started = match allowed {
        Ok(()) => begin(gate, &op),
        Err(e) => Err(e),
    };
    let result = match &started {
        Ok(_) => "started".into(),
        Err(e) => format!("refused: {e:#}"),
    };
    info!("{}: {}: {result}", key.short(), op.summary());
    gate.record(&key, &op, &result);
    match started {
        Ok(Some(p)) => session(gate, &key, &op, p, tx, rx).await,
        Ok(None) => finish(tx, rx, &Down::Exit(0)).await,
        Err(e) => finish(tx, rx, &Down::Failed(format!("{e:#}"))).await,
    }
}

/// With no default account, the session has the rights of this process.
fn needs(gate: &dyn Gate, op: &Op) -> Caps {
    let same = op.who == Who::Default && (gate.default_user().is_none() || !gate.can_change_user());
    if same && mush_platform::is_admin() {
        Caps::ROOT
    } else {
        op.needs()
    }
}

async fn finish(mut tx: Sender, mut rx: Receiver, last: &Down) -> Result<()> {
    tx.send(last).await?;
    // A pipe loses the data that the other side did not read. So wait for the answer.
    let bye = async { while !matches!(rx.receive().await, Ok(Up::Bye) | Err(_)) {} };
    let _ = timeout(Duration::from_secs(10), bye).await;
    tx.finish().await;
    Ok(())
}

fn begin(gate: &dyn Gate, op: &Op) -> Result<Option<Running>> {
    let user = match &op.who {
        Who::Root if !mush_platform::is_admin() => {
            bail!("mush on this machine has no administrator rights")
        }
        Who::Root => None,
        Who::Named(n)
            if !gate.can_change_user() && mush_platform::user_name().as_ref() != Some(n) =>
        {
            bail!("mush on this machine cannot change to a different account")
        }
        Who::Named(n) => Some(n.clone()),
        Who::Default => gate.default_user(),
    }
    .filter(|_| gate.can_change_user());
    let run = match &op.what {
        What::Run {
            command,
            dir,
            window,
            term,
        } => Run {
            command: command.clone(),
            user,
            dir: dir.clone(),
            window: *window,
            term: term.clone(),
        },
        What::Worker => Run {
            command: gate.worker(),
            user,
            ..Run::default()
        },
        What::Reboot | What::PowerOff => {
            power(op.what == What::Reboot)?;
            return Ok(None);
        }
        What::Wake { mac, broadcast } => {
            wake(mac, broadcast)?;
            return Ok(None);
        }
    };
    let name = run.command.first().cloned().unwrap_or("the shell".into());
    mush_platform::start(&run)
        .map(Some)
        .with_context(|| format!("cannot start {name}"))
}

/// Starts the restart after some seconds, so the control device gets the answer.
fn power(reboot: bool) -> Result<()> {
    if !mush_platform::is_admin() {
        bail!("mush on this machine has no administrator rights");
    }
    let (program, args): (&str, Vec<&str>) = if cfg!(windows) {
        (
            "shutdown.exe",
            vec![if reboot { "/r" } else { "/s" }, "/t", "3"],
        )
    } else {
        let script = if reboot {
            "sleep 3; shutdown -r now"
        } else {
            "sleep 3; shutdown -h now"
        };
        ("/bin/sh", vec!["-c", script])
    };
    std::process::Command::new(program)
        .args(args)
        .spawn()
        .context("cannot restart")?;
    Ok(())
}

/// Reads a file on its own thread.
fn read_thread(mut f: File, make: fn(Vec<u8>) -> Down, to: mpsc::Sender<Down>) {
    std::thread::spawn(move || {
        let mut buf = vec![0; PIECE];
        // A terminal gives an error at its end.
        while let Ok(n @ 1..) = f.read(&mut buf) {
            if to.blocking_send(make(buf[..n].to_vec())).is_err() {
                break;
            }
        }
    });
}

async fn session(
    gate: &dyn Gate,
    key: &Key,
    op: &Op,
    p: Running,
    mut tx: Sender,
    mut rx: Receiver,
) -> Result<()> {
    let Running {
        mut input,
        output,
        errors,
        control,
        exit,
    } = p;
    // Also when this function stops early.
    struct Guard(mush_platform::Control);
    impl Drop for Guard {
        fn drop(&mut self) {
            self.0.kill();
        }
    }
    let guard = Guard(control.clone());

    let (out, mut from_process) = mpsc::channel(4);
    read_thread(output, Down::Output, out.clone());
    if let Some(e) = errors {
        read_thread(e, Down::Errors, out);
    } else {
        drop(out);
    }
    let (code_tx, mut code) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || code_tx.send(exit.wait()));
    let (keys, mut to_process) = mpsc::channel::<Vec<u8>>(4);
    std::thread::spawn(move || {
        while let Some(bytes) = to_process.blocking_recv() {
            if input.write_all(&bytes).is_err() {
                break;
            }
        }
    });

    // One task reads the requests, because a part of a message must not get lost.
    let resize = control.clone();
    let mut reader = tokio::spawn(async move {
        let mut keys = Some(keys);
        loop {
            match rx.receive().await {
                Ok(Up::Input(b)) => {
                    if let Some(k) = &keys {
                        // After an error, the process does not read more. This is not a fault.
                        let _ = k.send(b).await;
                    }
                }
                Ok(Up::InputEnd) => keys = None,
                Ok(Up::Window(c, r)) => resize.resize(c, r),
                Ok(Up::Bye) | Err(_) => return,
            }
        }
    });

    tx.send(&Down::Started).await?;
    let mut alive = interval_at(Instant::now() + ALIVE, ALIVE);
    let mut exit_code = None;
    // After the end of the process, its children can keep the output open. Do not wait for them.
    let mut last = Instant::now() + Duration::from_secs(u32::MAX.into());
    loop {
        tokio::select! {
            m = from_process.recv() => match m {
                Some(m) => {
                    tx.send(&m).await?;
                    if exit_code.is_some() {
                        last = Instant::now() + Duration::from_millis(500);
                    }
                }
                None => break,
            },
            c = &mut code, if exit_code.is_none() => {
                exit_code = Some(c.unwrap_or(-1));
                last = Instant::now() + Duration::from_millis(500);
            }
            _ = tokio::time::sleep_until(last), if exit_code.is_some() => break,
            _ = alive.tick() => {
                tx.send(&Down::Alive).await?;
                if !gate.caps(key).is_ok_and(|c| c.has(needs(gate, op))) {
                    bail!("{} lost its rights during a session", key.short());
                }
            }
            _ = &mut reader => {
                debug!("{} closed the session", key.short());
                return Ok(());
            }
        }
    }
    let exit_code = match exit_code {
        Some(c) => c,
        // The program closed its output, but it runs. The control device can still stop it.
        None => tokio::select! {
            c = &mut code => c.unwrap_or(-1),
            _ = &mut reader => return Ok(()),
        },
    };
    drop(guard);
    tx.send(&Down::Exit(exit_code)).await?;
    let _ = timeout(Duration::from_secs(10), &mut reader).await;
    reader.abort();
    tx.finish().await;
    Ok(())
}

/// The magic packet: 6 bytes 0xff, then the MAC address 16 times. Some cards listen on port 7,
/// most on port 9. Send it a few times, because UDP can lose it.
fn wake(mac: &[u8; 6], broadcast: &[u8; 4]) -> Result<()> {
    let mut packet = vec![0xff; 6];
    for _ in 0..16 {
        packet.extend_from_slice(mac);
    }
    let socket = std::net::UdpSocket::bind(("0.0.0.0", 0))?;
    socket.set_broadcast(true)?;
    let mut sent = 0;
    for _ in 0..3 {
        for to in [std::net::Ipv4Addr::from(*broadcast), std::net::Ipv4Addr::BROADCAST] {
            for port in [9, 7] {
                if socket.send_to(&packet, (to, port)).is_ok() {
                    sent += 1;
                }
            }
        }
    }
    if sent == 0 {
        bail!("cannot send the Wake-on-LAN packet");
    }
    Ok(())
}
