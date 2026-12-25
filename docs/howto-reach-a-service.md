# How to: use a service of a machine from your computer

This guide opens a TCP service of a machine on your own computer. Examples are a network drive, a database, a web page or RDP. There are two ways.

## Does this computer need to be a machine?

Usually not. A computer can have two roles, and each role has its own key:

- A **control device** has the `mush` program and a control key. It gives orders to the machines.
- A **machine** also runs the services `mushd` and `mush-helper`. The control devices can manage it, and it can use the names of the mesh.

| What you want | Role | What to use |
|---|---|---|
| Control the machines | Control device | `mush` |
| Use a service when you need it | Control device | `mush forward` |
| Use a service all the time, by name | Machine | Names and an `allow` rule |

**CAUTION: Think before you make your control computer a machine.** Each control device with the right `root` can then open a root session on it. That session can read the control key of the computer.

## Way 1: `mush forward`

1. Open the port on your computer, and keep the terminal open:

   ```
   mush forward box-a 5432
   ```

2. Connect your program to `127.0.0.1:5432`.
3. To stop, press Ctrl+C.

- No `allow` rule is necessary. The rights of your control device decide.
- The connection starts on the machine. So a service that listens only on `127.0.0.1` of the machine also works.
- Read the first line that the command prints. If the port is in use on your computer, mush selects a different one. `--local 15432` selects the port yourself.
- `--host 192.168.1.20` opens a port of a different computer on the network of the machine.
- **While the forward runs, other `mush` commands and `mush ui` with the same control folder stop with an error.**

## Way 2: names and a rule

Both computers must be machines with the full mush. mush-lite has no names.

1. Set the name ending, one time for each mesh:

   ```
   mush set names home.internal
   ```

2. Permit the port. Give access only to the machines that need it:

   ```
   mush set allow.db "my-desk box-a 5432"
   ```

3. See the names and the open ports:

   ```
   mush names
   ```

4. On `my-desk`, connect to `box-a.home.internal:5432`.

An empty value removes the rule: `mush set allow.db ""`.

## Example: a Samba drive on Windows

Windows uses port 445 itself, so the drive needs a different port. For this, Windows 11 24H2 (build 26100) or later is necessary. `winver` shows the build.

1. On `box-a`, let Samba also listen on port 4450. Put this in the `[global]` part of `smb.conf`, then start Samba again:

   ```
   smb ports = 445 4450
   ```

2. On the Windows computer, start the forward and keep the terminal open:

   ```
   mush forward box-a 4450
   ```

3. In a second terminal, connect the drive. Windows asks for the Samba password:

   ```
   net use Z: \\localhost\share /user:NAME /tcpport:4450 /persistent:no
   ```

4. To disconnect, run `net use Z: /delete`. Then stop the forward.

With way 2, use `\\box-a.home.internal\share` in place of `\\localhost\share`.

On the same network as `box-a`, you do not need mush for this. Use the address of `box-a` directly.

Status, 2026-12-25: the Samba server answered through `mush forward` from Windows 11 (build 26300). The full `net use` command and way 2 with Samba have no test yet.

## Faults

| What you see | Cause and repair |
|---|---|
| `this device is not in a mesh yet` | mush uses the wrong control folder. The default is `%LOCALAPPDATA%\mush\control` on Windows, and `~/.local/share/mush/control` on Linux and macOS. For a different folder, use `--dir`, or set the environment variable `MUSH_DIR`. |
| `a different mush process uses the folder` | The portal or a forward is open. Close it. |
| `Name resolution ... failed` | This computer is not a machine, or the mesh has no name ending. Use `mush forward`, or see way 2. |
| Windows does not know `/tcpport` | The Windows version is too old. |
