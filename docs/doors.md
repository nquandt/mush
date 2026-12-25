# Doors to the portal

Each mushd serves the portal on `127.0.0.1:7120`. A **door** lets a browser on another computer open it. mush does not select the door: use the tools that you have.

The door only keeps strangers away from the page. It gives no right to act. Only a passkey in the roster can sign orders, and each target machine checks the signature itself. See section 9.1 of [ARCHITECTURE.md](ARCHITECTURE.md).

## Rules for all doors

- **A passkey needs HTTPS.** A browser makes a passkey only on an HTTPS address or on `localhost`. A plain `http://<machine>:7120` from another computer shows the page, but the sign-in cannot work.
- **A passkey belongs to one domain.** A passkey that you make at `mush.example.com` does not work at `lin1.example.ts.net`. Make one passkey for each address that you use. `mush passkey ls` shows the domain of each passkey.
- **Keep the `Host` header.** mush finds the domain of the passkey in the `Host` header, and it compares the `Origin` header with it. A proxy must send the original `Host` to mushd.
- **Two machines or more.** Put the door on two machines or more, if the door can do it. mushd keeps no state for a browser, so any machine accepts the same sign-in. When one machine stops, the page continues on the other.
- **Remove the door with the machine.** When you remove a machine from the mesh, remove its door too. Example: delete its Cloudflare connector. A removed machine can still serve a changed page and ask for passkey taps.
- **Trust the machines of the door.** The data of a shell or a copy goes through the mushd that serves the page. That mushd can read it, but it cannot start a session of its own.

| Door | HTTPS from | One address for many machines | Needs on the browser computer |
|---|---|---|---|
| [This machine](#this-machine) | `localhost` | No | Nothing |
| [Mesh names](#mesh-names-with-the-mesh-ca) | The mesh CA | No | mushd, and the mesh CA |
| [Public name, on this machine](#the-public-name-on-this-machine) | Your certificate | Yes | mushd |
| [Cloudflare Tunnel](#cloudflare-tunnel-and-access) | Cloudflare | Yes | Nothing |
| [Tailscale](#tailscale) | Tailscale | No | Tailscale |
| [Your own proxy](#your-own-proxy) | Your proxy | Yes | Nothing, or your VPN |

## This machine

Open `http://localhost:7120` on a machine of the mesh. This needs no setup. A browser accepts a passkey on `localhost`.

To use a different port, set it for all machines on a control device:

```
mush set portal.listen 127.0.0.1:7130
```

Set `MUSH_PORTAL_LISTEN` in the environment of mushd to change it for one machine. The value `off` stops the portal. mushd reads the address when it starts, so restart mushd after a change.

## Mesh names, with the mesh CA

This door uses the private names of section 10.1: `https://<machine>.<mesh>.internal`. Only a computer that runs mushd can find these names.

1. On a control device, set the names and make the CA, if you did not do it before:

   ```
   mush set names s2.internal
   mush ca init
   mush ca sign lin1
   ```

2. Make `lin1` end HTTPS on port 443 and send the requests to the portal:

   ```
   mush set https.lin1 7120
   ```

3. On the computer with the browser, install the mesh CA. The command asks before it changes the trust store:

   ```
   mush ca trust
   ```

4. Open `https://lin1.s2.internal`, and select **Add this browser**.

Each machine has its own name, so each machine needs its own passkey. Do steps 2 and 4 for a second machine as a spare.

## Cloudflare Tunnel and Access

Use this door to open the portal from anywhere, with your own domain. One name, for example `mush.example.com`, goes to two machines or more. For all steps on Linux machines, with a service that keeps the token safe, see [howto-cloudflare-tunnel.md](howto-cloudflare-tunnel.md).

1. In the Cloudflare dashboard, make a tunnel. Add a public hostname, for example `mush.example.com`, with the service `http://localhost:7120`.
2. Add a Cloudflare Access application for the same hostname. Allow only your own login. Access keeps strangers away from the page.
3. On two machines or more, install `cloudflared` and run the same tunnel:

   ```
   cloudflared service install <tunnel token>
   ```

   Cloudflare sends each request to a connector that works.

4. Open `https://mush.example.com`, sign in to Access, and select **Add this browser**.

**Caution:** do not put the tunnel token in the roster, a script in git or a log. The token lets a computer serve your hostname.

`cloudflared` sends the original `Host` to the service, so the passkey domain is `mush.example.com` on all machines. Do not set `httpHostHeader` in the tunnel settings.

`mush ui --host` with `--access-team` and `--access-aud` is the older form of this door, for a control device. See [portal-api.md](portal-api.md).

## The public name, on this machine

Use this with a public door. A computer in the mesh then opens the same address, for example `https://mush.example.com`, from its own mushd. It does not go through the public door or its login. When mushd stops, the name goes to the public door again after about 10 seconds. The sign-in with a passkey stays the same.

1. Get a certificate for the name from a CA that your browser trusts. Put the chain in `portal.crt` and the private key in `portal.key`, as PEM files, in the folder of mushd:

   | System | Folder |
   |---|---|
   | Linux | `/var/lib/mush/machine` |
   | Windows | `C:\ProgramData\mush\machine` |

   On Linux, the account `mush` must own the two files. mush does not renew this certificate.

2. On a control device, set the name and the machines that use it (`*`, `tag:<tag>` or a machine name):

   ```
   mush set portal.name "mush.example.com tag:desk"
   ```

The helper needs one minute or less to see the setting. It then adds one line to the hosts file of each of these machines. To stop it, run `mush set portal.name ""`.

If the name continues to go to the public door, read the log of mushd. It says if the certificate is missing or not good, or if a different program uses port 443.

## Tailscale

Use this door when your computers are on a tailnet.

1. On a machine of the mesh that is in the tailnet, run:

   ```
   tailscale serve --bg 7120
   ```

2. Open `https://<machine>.<tailnet>.ts.net` from a device on the tailnet, and select **Add this browser**.

Tailscale gives each machine its own name, so each machine needs its own passkey. Do the same on a second machine as a spare.

## Your own proxy

Use nginx, Caddy or a similar proxy in front of one machine or more. The proxy ends HTTPS, and it can add a login, for example OIDC.

The proxy must:

- send the original `Host` header,
- pass WebSocket upgrades for `/api/term`,
- connect to the portal of each machine. The portal listens on `127.0.0.1` by default, so set `portal.listen` or `MUSH_PORTAL_LISTEN` to an address that the proxy can reach.

**Caution:** do not set `portal.listen` to an address that the internet can reach. Keep the portal on a private network, and let only the proxy reach it.

A Caddy example with two machines:

```
mush.example.com {
    reverse_proxy 10.0.0.11:7120 10.0.0.12:7120 {
        lb_policy first
        health_uri /api/b/hello
    }
}
```

Caddy keeps the `Host` header and passes WebSocket upgrades by default.

An nginx example:

```
upstream mush {
    server 10.0.0.11:7120;
    server 10.0.0.12:7120 backup;
}
server {
    listen 443 ssl;
    server_name mush.example.com;
    location / {
        proxy_pass http://mush;
        proxy_set_header Host $host;
        proxy_http_version 1.1;
        proxy_set_header Upgrade $http_upgrade;
        proxy_set_header Connection "upgrade";
    }
}
```

## Check a door

- `GET /api/b/hello` gives the mesh, the machine that answers, the passkey domain (`rp`) and the passkeys for that domain. If `rp` is not the address in the browser, the proxy changed the `Host` header.
- If the page says that it needs HTTPS, the address is not HTTPS and not `localhost`.
- If the sign-in says that the origin is wrong, the passkey was made at a different address.
