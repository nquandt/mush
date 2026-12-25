# How to: one public address with Cloudflare Tunnel

This guide opens the portal of your mesh at one public address, for example `https://mush.example.com`. Two machines of the mesh serve it. When one stops, Cloudflare uses the other.

**This is one pattern, not a part of mush.** mush has no Cloudflare code and does not need a public address. For Tailscale, nginx, Caddy or your LAN, see [doors.md](doors.md).

## What you get

```
browser --> Cloudflare (HTTPS, Access login) --> cloudflared --> mushd, 127.0.0.1:7120
                                                 on machine a or machine b
```

- **Access** keeps strangers away from the page.
- **The passkey** gives the right to act. Each target machine checks it.
- No machine opens a port to the internet. `cloudflared` makes connections only to the outside.

## Before you start

- A domain in your Cloudflare account.
- A control device of the mesh with the right `manage`.
- Two Linux machines with systemd that are always on. They must run the full mush, because `mush-lite` has no portal.

Select machines that you trust. The data of a shell or a copy goes through the machine that serves the page.

In this guide, the machines have the names `box-a` and `box-b`. Do the steps for a machine with both names.

## 1. Set up Cloudflare

Do this in the Cloudflare dashboard, in Zero Trust.

1. Make an **Access application** for `mush.example.com`. Allow only your own login.
2. Make a **tunnel** of the type `cloudflared`.
3. Copy the tunnel token into a file with the name `tunnel.token` on the control device. Only you must be able to read the file.
4. Add the public hostname `mush.example.com` to the tunnel, with the service `http://127.0.0.1:7120`. Do not set `httpHostHeader`.

Make the Access application first. Then the address is never open without a login.

**Caution:** keep the token secret. A person with the token can serve your address. Do not put it in git, in a log, in the roster or on a command line.

## 2. Check the portal

```
mush exec box-a -- curl -s -o /dev/null -w "%{http_code}" http://127.0.0.1:7120/
```

The answer must be `200`.

## 3. Install cloudflared

Get the program from the [cloudflared releases](https://github.com/cloudflare/cloudflared/releases) on the control device. Use the file for the system of the machine, for example `cloudflared-linux-amd64`. Compare its SHA-256 with the release page. Then send it:

```
mush cp --root cloudflared-linux-amd64 box-a:/usr/local/bin/cloudflared
mush exec box-a --root -- chmod 755 /usr/local/bin/cloudflared
```

This program does not update itself. Do this step again for a new version, and then restart the service.

## 4. Send the token

```
mush exec box-a --root -- install -d -m 700 /etc/mush-tunnel
mush cp --root tunnel.token box-a:/etc/mush-tunnel/token
mush exec box-a --root -- chmod 600 /etc/mush-tunnel/token
```

## 5. Start the service

Put this text in the file `mush-tunnel.service` on the control device:

```ini
[Unit]
Description=Cloudflare Tunnel to the mush portal
Wants=network-online.target
After=network-online.target

[Service]
DynamicUser=yes
LoadCredential=token:/etc/mush-tunnel/token
ExecStart=/usr/local/bin/cloudflared tunnel --no-autoupdate run --token-file %d/token
Restart=always
RestartSec=5
NoNewPrivileges=yes
ProtectSystem=strict
ProtectHome=yes

[Install]
WantedBy=multi-user.target
```

The service runs as a temporary account with no rights. systemd gives it the token, so the file stays readable only for root.

```
mush cp --root mush-tunnel.service box-a:/etc/systemd/system/mush-tunnel.service
mush exec box-a --root -- systemctl daemon-reload
mush exec box-a --root -- systemctl enable --now mush-tunnel
mush exec box-a --root -- journalctl -u mush-tunnel -n 20 --no-pager
```

The log must show `Registered tunnel connection`. Do steps 2 to 5 for `box-b`.

## 6. Add your browser

1. Open `https://mush.example.com` and sign in to Access.
2. Select **Add this browser**. The page shows a request and a check code.
3. Run the command that the page shows on the control device. Compare the check code before you approve.

A passkey belongs to one address. A passkey for `localhost` does not work here.

## 7. Test the change to the other machine

1. Stop the service on `box-a`:

   ```
   mush exec box-a --root -- systemctl stop mush-tunnel
   ```

2. Load the page again. It must open through `box-b`.
3. Start the service on `box-a` again.

An open shell closes when the machine that serves it stops. Open it again.

## Problems

| What you see | Cause |
|---|---|
| Error 1033 | No machine runs the tunnel. Look at `systemctl status mush-tunnel` on both machines. |
| Error 502 | The tunnel runs, but the portal does not answer. Do step 2 again, and check `systemctl status mushd`. |
| The page opens, but the sign-in fails | The passkey is for a different address, or a setting changes the `Host` header. |

## Remove it

Do this before you remove a machine from the mesh:

```
mush exec box-a --root -- systemctl disable --now mush-tunnel
mush exec box-a --root -- rm -r /etc/mush-tunnel /etc/systemd/system/mush-tunnel.service /usr/local/bin/cloudflared
mush exec box-a --root -- systemctl daemon-reload
```

If a person can have a copy of the token, make a new token in the Cloudflare dashboard. Then send it to the machines that stay.

## Open the same address with no public door

A computer in the mesh can open `mush.example.com` from its own mushd. See [The public name, on this machine](doors.md#the-public-name-on-this-machine).
