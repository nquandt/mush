# mush

mush connects the machines that one person owns, and it lets that person control them: Windows, macOS, Linux and Raspberry Pi. Each machine runs one small daemon, `mushd`. The owner uses the `mush` CLI or the portal (`mush ui`).

- Add a machine with one command. It shows as "New" until you confirm it.
- See what each machine is: system, CPU, memory, disks and uptime (`mush facts`).
- Open a shell, run commands, browse files and copy files between machines, as a user or as root.
- No leader, no server and no cloud account. Machines find each other through public discovery and connect directly, or through a relay.
- Each update is signed by the project and approved by the owner. A machine goes back to the old version if the new one does not work.
- A lost or removed machine cannot connect to the mesh again.

mush does not run jobs or containers. Other programs do that on top of mush.

## Install

On Linux or macOS:

```
curl -fsSL https://github.com/nquandt/mush/releases/latest/download/install.sh | sudo sh -s -- <invite>
```

On Windows, in PowerShell as administrator:

```
& ([scriptblock]::Create((irm https://github.com/nquandt/mush/releases/latest/download/install.ps1))) <invite>
```

**On your own computer,** from which you control the machines, use the same command without `<invite>`. It installs only the program, with no services. Then make the first mesh with `mush init`, and an invite with `mush invite`. To get a newer version there, run the command again.

The installer puts `mush` in the PATH for all accounts. Open a new terminal, then type `mush`.

Add `--lite` (Linux, macOS) or `-Lite` (Windows) to install mush-lite. It is a smaller program with no portal, no private names and no mailbox. It is good for servers and small computers. A machine always updates to the same build.

## The portal from far away

Each mushd serves the portal on `http://localhost:7120`. Sign in with a passkey. To open it from another computer, put a door in front of it: mesh names with the mesh CA, a Cloudflare Tunnel, Tailscale or your own proxy. See [docs/doors.md](docs/doors.md).

## Documents

The documents are also in the program: use `mush docs`, or **Documents** in the portal. They always agree with your version.

- [docs/using-mush.md](docs/using-mush.md): **read this first.** What to install on each computer, the ways to connect, and how to protect the mesh.
- [docs/agents.md](docs/agents.md): mush for AI agents and scripts. In the program: `mush docs agents`.
- [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md): the design, the security rules and the build order.
- [docs/portal-api.md](docs/portal-api.md): the API of the portal.
- [docs/facts.md](docs/facts.md): the inventory: what each machine tells the mesh about itself.
- [docs/doors.md](docs/doors.md): open the portal from other computers: mesh names, Cloudflare Tunnel, Tailscale or your own proxy.
- [docs/howto-reach-a-service.md](docs/howto-reach-a-service.md): use a service of a machine from your computer, for example a network drive.
- [docs/relay.md](docs/relay.md): run your own relay with a token, and stop the public relays.
- [docs/services.md](docs/services.md): the service socket, for programs that use the mesh.
- [docs/mailbox.md](docs/mailbox.md): the optional mailbox in an S3 bucket, for machines that are never online at the same time.

## Build

```
cd web && npm ci && npm run build && cd ..
cargo build --release -p mush                         # mush-full
cargo build --release -p mush --no-default-features   # mush-lite
```

`docs/index.json` lists the documents that go in the program. `npm run site` in `web` makes the same pages as a web site.

## License

[PolyForm Noncommercial 1.0.0](LICENSE.md). You can use, change and share mush for any noncommercial purpose. You cannot sell it or use it to make money.
