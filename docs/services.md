# The service socket

`mushd` has a local socket for other programs on the same machine, for example a future Drover agent. A program uses it to read the roster, to offer a service, and to open a stream to a service on a different machine. mush does not know what the stream contains.

## Where it is

| | Installed machine | `mushd --dir <dir>` |
|---|---|---|
| Linux | `/run/mush/svc/svc.sock` | `<dir>/svc.sock` |
| macOS | `/var/run/mush/svc/svc.sock` | `<dir>/svc.sock` |
| Windows | `\\.\pipe\mush-svc` | `\\.\pipe\mush-svc-<first 12 hex of the machine key>` |

On Linux and macOS, only root and the group of `mushd` can connect. Add the account of your program to the group `mush` (`_mush` on macOS). On Windows, SYSTEM, administrators and services can connect.

## The protocol

Each request is one line of JSON. Each answer is one line of JSON with `"ok": true`, or `"ok": false` and `"error"`.

| Request | Answer |
|---|---|
| `{"op":"roster"}` | `mesh`, `this` (the key of this machine), `machines` (key, name, tags, state, this), `services` (the services offered here) |
| `{"op":"watch"}` | The roster now, then again after each change. The connection stays open. |
| `{"op":"offer","service":"drover.agent","port":9000}` | Streams to `drover.agent` go to TCP port 9000 on this machine. The offer ends when the connection closes. Only one program can offer a name. |
| `{"op":"open","machine":"lin1","service":"drover.agent"}` | After the answer, the connection carries the bytes of the stream. `"port":22` in place of `service` opens a port, as `allow.*` permits. |

`machine` is a name or a full key. When the other side closes the stream, `mushd` closes the connection.

## The policy

All streams are refused by default. The owner permits a service with an item `svc:<name>` in a rule:

```sh
mush set allow.agents "tag:worker tag:worker svc:drover.agent"
```

A machine with the tag `worker` can then open `drover.agent` on each other machine with that tag. `*` in a rule is all ports, but no service. A service name has parts of a-z, 0-9 and `-`, with a dot between them.

The policy names machines, not persons: each program on an allowed machine that can use the socket can open the stream.

## From the command line

```sh
mush service roster                     # the roster as JSON
mush service offer echo.test 9555       # offer a local port until Ctrl+C
echo hi | mush service open lin1 echo.test
```
