# A private relay

A relay forwards the packets of two machines that cannot connect directly. mush uses the public relays of n0 by default. They are free, but they have rate limits and no uptime promise. A relay never sees the content: each connection is end-to-end encrypted.

Use your own relay when:

- you copy large files between machines that cannot connect directly;
- you do not want n0 to see the IP addresses, the times and the data amounts;
- you want the mesh to work when the public relays do not.

## What you need

- A server with a public address. A small cloud server or a machine at home with port forwarding is sufficient.
- A DNS name for it, for example `relay.example.com`, for the TLS certificate.
- The open ports: TCP 80 and 443, and UDP 7842 for QUIC address discovery.

## 1. Install `iroh-relay`

Use the same version as mush (1.7.0):

```sh
cargo install iroh-relay --version 1.7.0 --features server --locked
```

## 2. Configure it with a token

**Caution:** do not run a relay without an access check. An open relay serves everybody on the internet, with your bandwidth.

Make a long random token, for example with `openssl rand -hex 32`. Write `/etc/iroh-relay.toml`:

```toml
enable_relay = true
http_bind_addr = "[::]:80"
enable_quic_addr_discovery = true

[tls]
cert_mode = "LetsEncrypt"
hostname = "relay.example.com"
prod_tls = true

[access]
shared_token = ["<token>"]
```

You can also keep the token out of the file: set the environment variable `IROH_RELAY_ACCESS_TOKEN`.

Start it as a service:

```sh
iroh-relay --config-path /etc/iroh-relay.toml
```

## 3. Give the relay to the mesh

On a control device with the right `manage`:

```sh
mush set relay.home "https://relay.example.com <token>"
```

Each machine gets the setting with the next sync, and adds the relay. It does not restart. The command does not print the token.

To use only your relays, stop the public relays:

```sh
mush set relay.public off
```

**Caution:** do this only after each machine shows the new relay as its home relay. A machine that cannot reach your relay and has no public relay can connect only on its LAN.

To remove a relay, set an empty value: `mush set relay.home ""`. To use the public relays again: `mush set relay.public on`.

## The token and removed machines

Each member can read the settings, so each member has the token. A removed machine still knows the token. It can use your relay, but it cannot connect to the mesh: each machine refuses it.

If you do not trust a removed machine, change the token:

1. Add the new token to the relay: `shared_token = ["<old>", "<new>"]`, and restart it.
2. `mush set relay.home "https://relay.example.com <new>"`.
3. When all machines have synced, remove the old token from the relay.

## More than one relay

Each `relay.<label>` adds one relay. A machine selects the relay with the lowest latency as its home relay. Two relays in two regions give a fallback.

## Check it

```sh
mush ls
```

The column `CONTACT` shows `reachable now, direct` or `reachable now, relay` for each machine. The log of `mushd` with `MUSH_LOG=mush_net=debug` shows `own relay: https://relay.example.com/` after the sync.
