//! `mush`: the CLI of the owner. `mush daemon`, or the name `mushd`: the daemon of a machine.
#[cfg(feature = "portal")]
mod access;
#[cfg(feature = "portal")]
mod browser;
#[cfg(feature = "names")]
mod certs;
mod control;
#[cfg(feature = "names")]
mod dns;
mod docs;
#[cfg(all(feature = "portal", feature = "names"))]
mod door;
mod facts;
mod install;
#[cfg(feature = "mailbox")]
mod mailbox;
#[cfg(feature = "names")]
mod names;
mod owner;
mod passkeys;
#[cfg(feature = "names")]
mod resolver;
mod sessions;
mod svc;
#[cfg(feature = "portal")]
mod ui;
mod update;
mod wake;

use anyhow::{Context, Result};
use clap::{Args, Parser, Subcommand};
use control::WhoArgs;
use mush_core::statement::good_name;
use mush_net::{Dir, InviteToken, Meeting, Net, Node, node::join_mesh};
use mush_ops::What;
use std::{path::PathBuf, process::ExitCode};

#[derive(Parser)]
#[command(
    name = "mush",
    version,
    about = "Manage the computers that you own.",
    after_help = "The documents are in this program: `mush docs`. For agents and scripts: `mush docs agents`."
)]
struct Cli {
    #[command(flatten)]
    place: Place,
    /// Run under the Windows service manager with this service name
    #[arg(long, global = true, hide = true)]
    service: Option<String>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Args)]
struct Place {
    /// The folder of this device
    #[arg(long, env = "MUSH_DIR", global = true)]
    dir: Option<PathBuf>,
    /// Use only the local network: no relay and no public service
    #[arg(long, env = "MUSH_LAN", global = true)]
    lan: bool,
}

#[derive(Subcommand)]
enum Command {
    /// Read the documents of this version. For agents and scripts, start with `mush docs agents`
    Docs {
        /// The page. With no page, mush lists the pages
        page: Option<String>,
        /// Find the sections that contain all the words
        #[arg(long, num_args = 1.., conflicts_with = "page")]
        search: Vec<String>,
        /// Print all pages
        #[arg(long, conflicts_with_all = ["page", "search"])]
        all: bool,
    },
    /// Make a new mesh. This device gets all rights
    Init {
        /// The name of the mesh
        #[arg(long, default_value = "home", value_parser = name)]
        name: String,
        /// The name of this device
        #[arg(long, value_parser = name)]
        device: Option<String>,
        /// Do not ask for some of the words again
        #[arg(long)]
        no_check: bool,
    },
    /// Print a command that adds a machine
    Invite {
        /// The number of machines that can use the invite
        #[arg(long, default_value_t = 1)]
        uses: u32,
        /// The life of the invite in hours
        #[arg(long, default_value_t = 1)]
        hours: u32,
        /// Tags for the new machines, with a comma between them
        #[arg(long, value_delimiter = ',', value_parser = name)]
        tags: Vec<String>,
        /// Stay open and accept the new machines on this device
        #[arg(long)]
        wait: bool,
    },
    /// Close all open invites
    CloseInvites,
    /// Add this computer to a mesh as a machine
    Join {
        invite: String,
        /// The name of this machine. The default is the name of the computer
        #[arg(long, value_parser = name)]
        name: Option<String>,
    },
    /// Show the machines
    Ls,
    /// Show the hardware and the system of the machines, or all facts of one machine
    Facts { machine: Option<String> },
    /// Open the portal in the browser. It runs on this computer only
    #[cfg(feature = "portal")]
    Ui {
        /// The port on 127.0.0.1. The default is 7120, or a free port
        #[arg(long)]
        port: Option<u16>,
        /// Do not open the browser. Only show the address
        #[arg(long)]
        no_open: bool,
        /// Serve the portal for this public name, behind a Cloudflare Tunnel with Access.
        /// Then the Access login, not a token, opens the portal
        #[arg(long, requires_all = ["access_team", "access_aud"])]
        host: Option<String>,
        /// The Access team: the first part of <team>.cloudflareaccess.com
        #[arg(long, requires = "host")]
        access_team: Option<String>,
        /// The "Application Audience (AUD) Tag" of the Access application of --host
        #[arg(long, requires = "host")]
        access_aud: Option<String>,
        /// Only these people, also if the Access policy permits more
        #[arg(long, requires = "host")]
        allow_email: Vec<String>,
    },
    /// Confirm new machines
    Confirm {
        machines: Vec<String>,
        /// Confirm all new machines
        #[arg(long)]
        all: bool,
    },
    /// Sign a setting of the mesh. An empty value removes it.
    /// `names` = the name ending, for example home.internal.
    /// `allow.<label>` = `<from> <to> <ports>`, for example `tag:desk nas 22,443`
    Set { name: String, value: String },
    /// The names, the local addresses and the open ports of the machines
    Names,
    /// HTTPS with the mesh CA. `mush set https.<machine> <local port>` then ends HTTPS on
    /// port 443 of that machine.
    #[cfg(feature = "names")]
    #[command(subcommand)]
    Ca(Ca),
    /// Give a machine a new name
    Name {
        machine: String,
        #[arg(value_parser = name)]
        new: String,
    },
    /// Remove a machine or a control device. It can never return with the same key
    Rm {
        device: String,
        /// Do not ask. All statements that the device signed until now stay good
        #[arg(long)]
        yes: bool,
    },
    /// Control devices
    #[command(subcommand)]
    Device(Device),
    /// Passkeys of browsers that use the portal as a control device
    #[command(subcommand)]
    Passkey(Passkey),
    /// Install mush on this computer, in the PATH. With an invite, the computer also becomes a machine. As administrator
    Install {
        /// With no invite, mush installs only the program. Use this on a computer of the owner
        invite: Option<String>,
        /// The name of this machine. The default is the name of the computer
        #[arg(long, value_parser = name, requires = "invite")]
        name: Option<String>,
        /// The account for sessions with no account name. The default is the person who runs the installer
        #[arg(long, conflicts_with = "no_user", requires = "invite")]
        user: Option<String>,
        /// No default account: each session must name one, and needs the right `root`
        #[arg(long, requires = "invite")]
        no_user: bool,
    },
    /// Remove the services and the data of this machine. As administrator
    Uninstall {
        /// Keep the key and the roster, so an installation later is the same machine
        #[arg(long)]
        keep_data: bool,
    },
    /// Versions of mush: approve a release, or see the version of each machine
    #[command(subcommand)]
    Release(Release),
    /// Find the mesh with the 24 words, and make this device a control device
    Recover {
        #[arg(long, value_parser = name)]
        device: Option<String>,
        /// The full key of a member, if the public services have no record
        #[arg(long)]
        member: Vec<String>,
    },
    /// Open a shell on a machine. Enter, ~, . closes it
    Shell {
        machine: String,
        #[command(flatten)]
        who: WhoArgs,
    },
    /// Start a program on one machine or on many
    Exec(control::Exec),
    /// Copy a file or a folder. A path on a machine is `name:path`
    Cp {
        from: String,
        to: String,
        /// Copy a folder and all that it contains
        #[arg(long, short = 'r')]
        recursive: bool,
        #[command(flatten)]
        who: WhoArgs,
    },
    /// Use a TCP port of a machine on this computer
    Forward {
        machine: String,
        port: u16,
        /// A different computer on the network of the machine
        #[arg(long, default_value = "127.0.0.1")]
        host: String,
        /// The port on this computer. The default is the same port
        #[arg(long)]
        local: Option<u16>,
        #[command(flatten)]
        who: WhoArgs,
    },
    /// Streams between programs on two machines, by the policy of the mesh (`svc:` in `allow.*`)
    #[command(subcommand)]
    Service(Service),
    /// Restart a machine
    Reboot { machine: String },
    /// Stop a machine. You must then start it by hand
    Off { machine: String },
    /// Start a machine that sleeps or is off, with Wake-on-LAN from a machine on the same network
    Wake { machine: String },
    /// Do the work of a machine: stay connected, and accept sessions
    Daemon {
        /// The socket of the helper. The default: do the sessions in this process
        #[arg(long)]
        helper: Option<String>,
    },
    /// Start sessions for `mushd`, with administrator rights
    #[command(hide = true)]
    Helper {
        /// The socket or named pipe that mushd connects to
        #[arg(long, required_unless_present = "setup")]
        socket: Option<String>,
        /// Prepare the helper for the mushd that uses this folder
        #[arg(long)]
        setup: Option<PathBuf>,
        /// With --setup: the account for sessions with no account name
        #[arg(long, requires = "setup")]
        user: Option<String>,
    },
    /// Work with files and ports for the helper
    #[command(hide = true)]
    Worker,
}

#[cfg(feature = "names")]
#[derive(Subcommand)]
enum Ca {
    /// Make the mesh CA. Its key stays on this control device. Set the name ending first
    Init,
    /// Sign a CA certificate for each machine (or only the named machines) that gave its TLS key
    Sign { machines: Vec<String> },
    /// Print the mesh CA as PEM, to install on a machine with a browser
    Show,
    /// Install the mesh CA in the trust store of this computer. mush asks first
    Trust {
        /// Remove it from the trust store
        #[arg(long)]
        remove: bool,
    },
}

#[derive(Subcommand)]
enum Release {
    /// Approve a release for all machines of this mesh. The default is the newest release
    Approve { version: Option<String> },
    /// Show the approved version and the version of each machine
    Ls,
    /// For the mush project: make a release key. The file is secret
    #[command(hide = true)]
    Keygen { out: PathBuf },
    /// For the mush project: sign the files `mush-<target>` in a folder
    #[command(hide = true)]
    Sign {
        #[arg(long)]
        key: PathBuf,
        version: String,
        dir: PathBuf,
    },
}

#[derive(Subcommand)]
enum Device {
    /// Show the control devices
    Ls,
    /// On the new device: show a request, and wait for the old device
    Request {
        #[arg(long, value_parser = name)]
        name: Option<String>,
    },
    /// On the old device: give rights to a new device
    Approve {
        request: String,
        /// The rights: view, user, root, manage
        #[arg(long, default_value = "view,user")]
        rights: String,
    },
}

#[derive(Subcommand)]
enum Passkey {
    /// Show the passkeys
    Ls,
    /// Give rights to the passkey of a browser. The portal shows the request
    Approve {
        request: String,
        /// The rights: view, user, root, manage. A session in the browser never has root or manage
        #[arg(long, default_value = "view,user")]
        rights: String,
    },
    /// Remove a passkey. Each machine then refuses its orders
    Rm { passkey: String },
}

fn name(s: &str) -> Result<String, String> {
    if good_name(s) {
        Ok(s.to_owned())
    } else {
        Err("use only a-z, 0-9 and -, and at most 63 characters".into())
    }
}

/// The name of this computer, in the form that mush permits.
fn computer_name() -> String {
    let raw = std::env::var("COMPUTERNAME")
        .or_else(|_| std::fs::read_to_string("/etc/hostname"))
        .or_else(|_| {
            let out = std::process::Command::new("hostname").output()?;
            Ok::<_, std::io::Error>(String::from_utf8_lossy(&out.stdout).into_owned())
        })
        .unwrap_or_default();
    let first = raw.trim().split('.').next().unwrap_or("").to_lowercase();
    let clean: String = first
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .take(58)
        .collect();
    let clean = clean.trim_matches('-');
    if clean.is_empty() {
        "machine".into()
    } else {
        clean.into()
    }
}

impl Place {
    fn path(&self, machine: bool) -> Result<PathBuf> {
        if let Some(d) = &self.dir {
            return Ok(d.clone());
        }
        let base = if cfg!(windows) {
            std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
        } else {
            std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share"))
        };
        let base = base
            .context("cannot find your home folder. Use --dir")?
            .join("mush");
        // One computer can be a machine and a control device. It then has two keys.
        Ok(base.join(if machine { "machine" } else { "control" }))
    }

    fn open(&self, machine: bool) -> Result<Dir> {
        Dir::open(&self.path(machine)?)
    }

    fn net(&self) -> Net {
        if self.lan { Net::Lan } else { Net::Internet }
    }

    fn meeting(&self) -> Meeting {
        if self.lan {
            Meeting::Off
        } else {
            Meeting::Public
        }
    }

    async fn node(&self) -> Result<Node> {
        Node::open(self.open(false)?, self.net(), self.meeting()).await
    }
}

fn main() -> ExitCode {
    // `mush ls | head` closes the pipe early. That is not a fault: stop with no message.
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let text = info
            .payload()
            .downcast_ref::<String>()
            .map(String::as_str)
            .unwrap_or("");
        if text.starts_with("failed printing to stdout") {
            std::process::exit(0);
        }
        default(info);
    }));
    match start() {
        // Windows codes can be larger than 255. Do not change a fault to 0.
        Ok(code) => ExitCode::from(u8::try_from(code).unwrap_or(1)),
        Err(e) => {
            eprintln!("Error: {e:#}");
            ExitCode::FAILURE
        }
    }
}

fn start() -> Result<i32> {
    let program = std::env::args_os().next().map(PathBuf::from);
    let is_daemon = program
        .as_ref()
        .and_then(|p| p.file_stem())
        .is_some_and(|n| n == "mushd");
    let args = std::env::args_os()
        .take(1)
        .chain(is_daemon.then(|| "daemon".into()))
        .chain(std::env::args_os().skip(1));
    let cli = Cli::parse_from(args);
    if matches!(cli.command, Command::Worker) {
        mush_ops::worker::run()?;
        return Ok(0);
    }
    if let Command::Docs { page, search, all } = &cli.command {
        print!("{}", docs::show(page.as_deref(), search, *all)?);
        return Ok(0);
    }
    #[cfg(windows)]
    if let Some(name) = cli.service.clone() {
        // A service has no console, so the messages go to a file in its folder.
        let log = cli.place.dir.clone().map(|d| d.join("log"));
        mush_platform::service::run(&name, move || match body(cli, log) {
            Ok(code) => code,
            Err(e) => {
                tracing::error!("{e:#}");
                1
            }
        })?;
        return Ok(0);
    }
    body(cli, None)
}

fn body(cli: Cli, log: Option<PathBuf>) -> Result<i32> {
    let daemon = matches!(cli.command, Command::Daemon { .. } | Command::Helper { .. });
    let filter = std::env::var("MUSH_LOG").unwrap_or_else(|_| {
        if daemon {
            "mush=info,mush_net=info,mush_ops=info,error"
        } else {
            "off"
        }
        .into()
    });
    let messages = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(false);
    match log {
        Some(path) => {
            if std::fs::metadata(&path).is_ok_and(|m| m.len() > 1024 * 1024) {
                let _ = std::fs::rename(&path, path.with_extension("old"));
            }
            let file = std::fs::OpenOptions::new()
                .append(true)
                .create(true)
                .open(&path)?;
            messages
                .with_ansi(false)
                .with_writer(std::sync::Mutex::new(file))
                .init();
        }
        None => messages.with_writer(std::io::stderr).init(),
    }
    // A daemon does little work, so one thread is sufficient. It uses less memory.
    let threads = if daemon { 1 } else { 4 };
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(threads)
        .enable_all()
        .build()?;
    let result = runtime.block_on(run(cli));
    // Do not wait for a thread that reads the keyboard.
    runtime.shutdown_background();
    result
}

async fn run(cli: Cli) -> Result<i32> {
    let p = &cli.place;
    match cli.command {
        Command::Shell { machine, who } => control::shell(p, &machine, &who).await,
        Command::Exec(e) => control::exec(p, e).await,
        Command::Cp {
            from,
            to,
            recursive,
            who,
        } => control::cp(p, &from, &to, &who, recursive).await,
        Command::Forward {
            machine,
            port,
            host,
            local,
            who,
        } => control::forward(p, &machine, port, &host, local, &who).await,
        Command::Reboot { machine } => control::power(p, &machine, What::Reboot).await,
        Command::Off { machine } => control::power(p, &machine, What::PowerOff).await,
        Command::Wake { machine } => control::wake(p, &machine).await,
        Command::Service(s) => match s {
            Service::Offer { name, port } => svc::cmd_offer(p, &name, port).await,
            Service::Open { machine, name } => svc::cmd_open(p, &machine, &name).await,
            Service::Roster => svc::cmd_roster(p).await,
        }
        .map(|()| 0),
        command => other(p, command).await.map(|()| 0),
    }
}

/// These commands use the service socket of the local `mushd`.
#[derive(clap::Subcommand)]
enum Service {
    /// Offer a service: streams to it go to a local TCP port. Ctrl+C stops the offer
    Offer { name: String, port: u16 },
    /// Open a stream to a service on a machine, with stdin and stdout
    Open { machine: String, name: String },
    /// The roster as JSON, as programs get it
    Roster,
}

async fn other(p: &Place, command: Command) -> Result<()> {
    match command {
        Command::Init {
            name,
            device,
            no_check,
        } => owner::init(
            &p.open(false)?,
            &name,
            &device.unwrap_or_else(computer_name),
            no_check,
        ),
        Command::Join { invite, name } => {
            join(p, &invite, &name.unwrap_or_else(computer_name)).await
        }
        Command::Daemon { helper } => daemon(p, helper).await,
        Command::Install {
            invite,
            name,
            user,
            no_user,
        } => {
            install::install(
                p,
                install::Options {
                    invite,
                    name,
                    user,
                    no_user,
                },
            )
            .await
        }
        Command::Uninstall { keep_data } => install::uninstall(keep_data),
        Command::Helper {
            setup: Some(daemon),
            user,
            ..
        } => sessions::setup(p.open(true)?, &daemon, user),
        Command::Helper { socket, .. } => {
            let socket = socket.context("give --socket")?;
            let result = tokio::select! {
                r = sessions::run_helper(p.open(true)?, &socket) => r,
                r = stop_signal() => r,
            };
            #[cfg(all(feature = "portal", feature = "names"))]
            door::clear();
            result
        }
        Command::Device(Device::Request { name }) => {
            owner::request(
                p.open(false)?,
                &p.net(),
                &name.unwrap_or_else(computer_name),
            )
            .await
        }
        Command::Recover { device, member } => {
            owner::recover(
                p.open(false)?,
                &p.net(),
                &p.meeting(),
                &device.unwrap_or_else(computer_name),
                &member,
            )
            .await
        }
        #[cfg(feature = "portal")]
        Command::Ui {
            port,
            no_open,
            host,
            access_team,
            access_aud,
            allow_email,
        } => {
            let remote = host.map(|host| ui::Remote {
                host,
                team: access_team.unwrap_or_default(),
                aud: access_aud.unwrap_or_default(),
                emails: allow_email,
            });
            ui::run(p, port, !no_open, remote).await
        }
        Command::Release(Release::Keygen { out }) => update::keygen(&out),
        Command::Release(Release::Sign { key, version, dir }) => update::sign(&key, &version, &dir),
        command => {
            let node = p.node().await?;
            let result = match command {
                Command::Invite {
                    uses,
                    hours,
                    tags,
                    wait,
                } => owner::invite(&node, uses, hours, tags, wait).await,
                Command::CloseInvites => owner::close_invites(&node).await,
                Command::Ls => owner::ls(&node).await,
                Command::Facts { machine } => facts::show(&node, machine.as_deref()).await,
                Command::Confirm { machines, all } => owner::confirm(&node, &machines, all).await,
                Command::Name { machine, new } => owner::rename(&node, &machine, new).await,
                Command::Set { name, value } => owner::set(&node, &name, &value).await,
                Command::Names => owner::names(&node).await,
                #[cfg(feature = "names")]
                Command::Ca(Ca::Init) => certs::init(&node).await,
                #[cfg(feature = "names")]
                Command::Ca(Ca::Sign { machines }) => certs::sign(&node, &machines).await,
                #[cfg(feature = "names")]
                Command::Ca(Ca::Show) => certs::show(&node).await,
                #[cfg(feature = "names")]
                Command::Ca(Ca::Trust { remove }) => certs::trust(&node, remove).await,
                Command::Release(Release::Approve { version }) => {
                    update::approve(&node, version).await
                }
                Command::Release(Release::Ls) => update::list(&node).await,
                Command::Rm { device, yes } => owner::rm(&node, &device, yes).await,
                Command::Device(Device::Approve { request, rights }) => {
                    owner::approve(&node, &request, &rights).await
                }
                Command::Device(_) => owner::devices(&node),
                Command::Passkey(Passkey::Ls) => passkeys::list(&node),
                Command::Passkey(Passkey::Approve { request, rights }) => {
                    passkeys::approve(&node, &request, &rights).await
                }
                Command::Passkey(Passkey::Rm { passkey }) => {
                    passkeys::remove(&node, &passkey).await
                }
                _ => unreachable!("the other commands are above"),
            };
            node.close().await;
            result
        }
    }
}

async fn join(p: &Place, invite: &str, name: &str) -> Result<()> {
    let token = InviteToken::parse(invite)?;
    let dir = p.open(true)?;
    join_mesh(&dir, &p.net(), &token, name)
        .await
        .context("this computer is not in the mesh")?;
    let key = dir.key()?.public();
    let store = dir.roster()?.context("the roster is missing")?;
    let name = &store
        .roster()
        .machines
        .get(&key)
        .context("the member did not add this machine")?
        .name;
    println!(
        "This computer is in the mesh \"{}\" with the name \"{name}\".",
        store.roster().name
    );
    println!("Check code: {}", owner::machine_code(&key));
    println!("Start the daemon: mush daemon");
    Ok(())
}

async fn daemon(p: &Place, helper: Option<String>) -> Result<()> {
    // Only for the test of a bad release: such a build never syncs, so the helper must go back.
    if option_env!("MUSH_TEST_BROKEN").is_some() {
        anyhow::bail!("this is a broken test build");
    }
    let node = Node::open_daemon(p.open(true)?, p.net(), p.meeting()).await?;
    node.set_handler(match &helper {
        Some(socket) => sessions::through(socket.clone()),
        None => sessions::alone(&node, &p.path(true)?),
    });
    // Without a helper, this daemon does not update itself.
    node.set_manual(helper.is_none());
    {
        use mush_net::wire::caps;
        let mut list = vec![caps::FACTS, caps::WORKER];
        if cfg!(feature = "portal") {
            list.push(caps::PORTAL);
        }
        if cfg!(feature = "names") {
            list.push(caps::NAMES);
        }
        if helper.is_some() {
            list.push(caps::HELPER);
        }
        node.set_caps(list.into_iter().map(String::from).collect());
    }
    tokio::spawn(facts::run(node.clone()));
    if let Some(socket) = &helper {
        tokio::spawn(update::run_daemon(
            node.clone(),
            p.path(true)?,
            socket.clone(),
        ));
    }
    let r = node.roster();
    eprintln!(
        "mushd {}: mesh \"{}\", key {}",
        env!("CARGO_PKG_VERSION"),
        r.name,
        node.key()
    );
    #[cfg(feature = "names")]
    {
        tokio::spawn(names::run(node.clone()));
        tokio::spawn(dns::run(node.clone()));
        tokio::spawn(certs::run(node.clone()));
    }
    tokio::spawn(wake::run(node.clone()));
    #[cfg(feature = "portal")]
    tokio::spawn(ui::serve_daemon(node.clone()));
    tokio::spawn(svc::serve(node.clone(), p.path(true)?));
    #[cfg(feature = "mailbox")]
    tokio::spawn(mailbox::run(node.clone(), p.path(true)?));
    let result = tokio::select! {
        r = node.start().run() => r,
        r = stop_signal() => r,
    };
    node.close().await;
    result
}

async fn stop_signal() -> Result<()> {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut term = signal(SignalKind::terminate())?;
        tokio::select! {
            r = tokio::signal::ctrl_c() => r?,
            _ = term.recv() => {}
        }
    }
    #[cfg(windows)]
    tokio::select! {
        r = tokio::signal::ctrl_c() => r?,
        _ = mush_platform::service::stopped() => {}
    }
    Ok(())
}
