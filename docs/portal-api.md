# The API of the local portal

`mush ui` serves the portal and this API on `http://127.0.0.1:<port>`. The default port is 7120. If 7120 is busy, it uses a free port. It opens the browser at `http://127.0.0.1:<port>/#token=<token>`.

## Protection

- The page reads the token from the URL fragment, keeps it in `sessionStorage`, and removes the fragment from the address bar.
- Each API request sends `Authorization: Bearer <token>`. A WebSocket cannot send headers, so it sends `?token=<token>` in the URL.
- The server refuses a request with a `Host` header that is not `127.0.0.1:<port>` or `localhost:<port>`, and a request with an `Origin` header that is not `http://127.0.0.1:<port>` or `http://localhost:<port>`.
- The static files (`/`, `/assets/...`) need no token. All paths below `/api/` need it.

## Format

- JSON in and out, UTF-8. A key is 64 hexadecimal characters. A time is milliseconds since 1970.
- An error has an HTTP status of 400 or more and the body `{"error": "text for a person"}`.
- `who` selects the account on the machine: `{"root": false, "user": null}` is the default account, `{"root": true}` is root (Administrator or SYSTEM on Windows), `{"user": "name"}` is a named account.

## Calls

### `GET /api/state`

```json
{
  "version": "0.1.0",
  "mesh": { "name": "home", "id": "hex" },
  "me": { "key": "hex", "name": "laptop", "caps": ["view", "user", "root", "manage"] }
}
```

### `GET /api/machines`

The server dials each machine, 20 at a time, so this can take some seconds. Ask again every 15 s, not more.

With `?quick=1` the server does not dial. It answers at once from the roster, the presence records and the open connections. The page asks with `quick` first, then without it. A machine with an open connection has its path at once. A machine with no news for 10 minutes or more is "not reachable" at once. For the other machines, `reachable` is a guess from the last news and `checked` is `false`.

```json
[
  {
    "key": "hex", "short": "e33183d3f1", "name": "nas", "tags": ["test"],
    "state": "new" | "ok" | "hold",
    "code": "charge-three-29",
    "reachable": true,
    "path": "direct" | "relay" | null,
    "heard": 1797800237000 | null,
    "os": "linux x86_64" | null,
    "version": "0.1.0" | null,
    "checked": true,
    "facts": {
      "at": 1797800237000, "host": "nas", "system": "Debian GNU/Linux 12", "kernel": "6.1.0",
      "arch": "x86_64", "cpu": "Intel Core i3-10100", "cores": 4, "threads": 8,
      "memory": 17179869184, "memory_used": 5368709120, "swap": 0, "swap_used": 0,
      "disks": [{"mount": "/", "fs": "ext4", "total": 1, "free": 1, "removable": false}],
      "boot": 1797000000, "load": [0.4, 0.3, 0.3], "more": {}
    } | null,
    "caps": ["facts", "worker", "helper", "portal", "names"]
  }
]
```

`caps` is what the machine can do ([facts.md](facts.md#capabilities)). It is empty before version 0.1.3. `facts` is the last facts record of the machine ([facts.md](facts.md)). It is `null` before version 0.1.3.

`code` is the check code. The owner compares it with the code that the machine printed at its install, then confirms the machine.

### Machine changes (need `manage`)

- `POST /api/machines/confirm` `{"keys": ["hex", ...]}` gives `{"confirmed": 2}`.
- `POST /api/machines/rename` `{"key": "hex", "name": "nas2"}`.
- `POST /api/machines/tags` `{"key": "hex", "tags": ["test", "lab"]}`.
- `POST /api/machines/remove` `{"key": "hex"}`. The machine can never return with the same key.
- `POST /api/invite` `{"uses": 1, "hours": 1, "tags": []}` gives `{"invite": "text", "linux": "curl ... | sh -s -- <invite>", "windows": "& ([scriptblock]::Create(...)) <invite>", "expires": 1797800237000}`.
- `POST /api/invites/close` closes all open invites.

### `GET /api/trust`

```json
{
  "root": "hex",
  "controllers": [{ "key": "hex", "name": "laptop", "caps": ["view", "user"], "removed": false, "me": true }],
  "invites": [{ "key": "hex", "uses": 1, "used": 0, "expires": 1797800237000, "tags": [], "closed": false }]
}
```

### `POST /api/exec`

Runs one command on one or more machines, 20 at a time. It returns when all are done, or after `timeout` seconds (default 60, maximum 600).

Request: `{"keys": ["hex"], "command": "uname -a", "who": {...}, "timeout": 60}`. The command runs in the shell of the machine (`sh -c` on Linux and macOS, `cmd /c` on Windows).

Response:

```json
[{ "key": "hex", "code": 0, "stdout": "text", "stderr": "text", "error": null, "ms": 1080 }]
```

`error` is a text when the machine did not run the command (for example, not reachable or no rights). Then `code` is null.

### Files

All take `key` (the machine), `path`, and `who` as JSON in the query: `&who=%7B%22root%22%3Atrue%7D`. A missing `who` is the default account. `~` is the home folder of the account.

- `GET /api/files/list?key=&path=` gives `{"path": "/full/path", "entries": [{"name": "a.txt", "kind": "file" | "folder" | "link" | "other", "size": 12, "changed": 1797800237000}]}`. Folders first, then by name.
- `GET /api/files/read?key=&path=` gives the bytes, with `Content-Disposition: attachment`.
- `PUT /api/files/write?key=&path=` writes the body to the file. The folder must exist.
- `POST /api/files/mkdir` `{"key", "path", "who"}`.
- `POST /api/files/remove` `{"key", "path", "all": false, "who"}`. `all` removes a folder with its content.
- `POST /api/files/rename` `{"key", "from", "to", "who"}`.
- `POST /api/files/copy` `{"from": {"key", "path"}, "to": {"key", "path"}, "who", "to_who"}` copies a file between two machines. `to.path` is a folder. `who` is the account on the source machine, and `to_who` the account on the target machine. Without `to_who`, the server uses `who` for both. The browser session must permit both accounts.

### `GET /api/term?key=&cols=&rows=&root=&user=&token=` (WebSocket)

Opens a shell on the machine.

- The server sends binary messages with the output of the terminal.
- The page sends binary messages with the keys, and text messages `{"cols": 120, "rows": 30}` when the window changes.
- At the end, the server sends the text message `{"exit": 0}` or `{"error": "text"}`, and closes.

### Releases

- `GET /api/releases` gives `{"approved": "0.1.1" | null, "machines": [{"key", "name", "version"}]}`.
- `POST /api/releases/approve` `{"version": "0.1.1" | null}`. Null is the newest release. Needs `manage`.

## Remote mode: a tunnel with Cloudflare Access

`mush ui --host mush.example.com --access-team <team> --access-aud <aud> [--allow-email a@b.c ...]`

Use this mode to open the portal of your mesh from any place, for example on a phone. Each owner sets up their own tunnel, name and Access application. Mush has no shared service.

1. In Cloudflare Zero Trust, make an Access application for the name. Copy its "Application Audience (AUD) Tag".
2. Make a Cloudflare Tunnel on a control machine. Send the public name to `http://127.0.0.1:<port>`.
3. Run `mush ui --host ... --port <port> --no-open` on that machine, for example as a service.

The changes in remote mode:

- The server needs `Host` = the public name and, if present, `Origin` = `https://<name>`. Requests to `127.0.0.1` get 403.
- All paths (pages and `/api`) need a good Access token: the header `Cf-Access-Jwt-Assertion` or the cookie `CF_Authorization`. The server checks the RS256 signature with the keys at `https://<team>.cloudflareaccess.com/cdn-cgi/access/certs`, the AUD tag, the issuer and the time. With `--allow-email`, it also checks the email.
- There is no `#token=`. A 401 tells the page to load again, so Access signs the person in again.
- The rights are those of the control machine that runs the portal. Give that machine only the rights that you need from far away.
