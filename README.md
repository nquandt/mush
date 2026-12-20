# mush

mush connects the machines that one person owns, and it lets that person control them: Windows, macOS, Linux and Raspberry Pi. Each machine runs one small daemon, `mushd`. The owner uses the `mush` CLI or the portal (`mush ui`).

- Add a machine with one command. It shows as "New" until you confirm it.
- Open a shell, run commands and copy files, as a user or as root.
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

Make the first mesh with `mush init`, and an invite with `mush invite`.

## The portal from far away

`mush ui --host <name> --access-team <team> --access-aud <tag>` serves the portal behind your own Cloudflare Tunnel and Cloudflare Access. See [docs/portal-api.md](docs/portal-api.md).

## Documents

- [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md): the design, the security rules and the build order.
- [docs/portal-api.md](docs/portal-api.md): the API of the portal.

## Build

```
cd web && npm ci && npm run build && cd ..
cargo build --release -p mush
```

## License

[PolyForm Noncommercial 1.0.0](LICENSE.md). You can use, change and share mush for any noncommercial purpose. You cannot sell it or use it to make money.
