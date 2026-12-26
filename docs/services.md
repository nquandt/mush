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
| `{"op":"offer","service":"drover.agent"}` | A private offer: your program takes each stream itself (see below). |
| `{"op":"accept","call":"<id>"}` | Takes one stream of a private offer. After the answer, the connection carries the bytes of the stream. |
| `{"op":"open","machine":"lin1","service":"drover.agent"}` | After the answer, the connection carries the bytes of the stream. `"port":22` in place of `service` opens a port, as `allow.*` permits. |

`machine` is a name or a full key. When the other side closes the stream, `mushd` closes the connection.

## A private offer

With `port`, your program does not know which machine calls. Also, each other program on the same machine can connect to the port, and the policy does not check it. A private offer has neither problem. It needs a version after 0.1.4. An older `mushd` answers `an offer needs service and port`.

1. Your program sends `{"op":"offer","service":"files.drive"}` and keeps the connection open.
2. For each stream, `mushd` writes one line on that connection:

   ```json
   {"ok":true,"call":"<id>","service":"files.drive","machine":"<full key>","name":"box-a"}
   ```

3. Your program makes a new connection to the socket, and sends `{"op":"accept","call":"<id>"}`.
4. `mushd` answers with `ok`, `service`, `machine` and `name`. After that line, the connection carries the bytes.

- `machine` is the key that the connection between the machines proves. The caller cannot select it. Use the key for rights, because the owner can change the name.
- The program must accept a call in 5 seconds. After that, the caller gets the error `no program offers ...`.
- When the offer ends, the open streams continue.
- On Windows, a named pipe cannot close one direction. If the caller ends its direction, the connection closes. So put lengths in your protocol, and do not use the end of the stream as the end of a request.

## Limits, and the end of a stream

- One machine can have 1024 streams open to one other machine. Up to 0.1.4 the limit was 100, and the next stream waited with no error.
- An idle stream stays open. `mushd` keeps the connection between the machines active.
- All streams between two machines use one connection. They stop when the network is gone for about 15 to 30 seconds, when a computer sleeps, or when `mushd` restarts for an update. Your program must open them again.
- If the owner removes a machine or a rule, the open streams that the policy does not permit now stop with an error. This occurs when the change arrives at the machine that offers the service, normally in some seconds. Up to 0.1.4, open streams continued.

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
