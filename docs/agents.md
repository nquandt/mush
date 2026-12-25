# mush for agents and scripts

This page is for a program or an AI agent that uses `mush` with no person at the keyboard. `mush docs` lists all pages, and `mush docs <page>` prints one page as Markdown.

## Before you start

1. Run `mush ls`. It shows the machines, and if you can reach them.
2. If it says that the folder has no mesh, this account has no control key. Ask the owner. Do not run `mush init`: it makes a new mesh.
3. Do not guess names. Use the names from `mush ls`.

The control key gives the same rights to each program of this account. An agent thus has all rights of this device. To give an agent less, use a separate account or computer, run `mush device request` there, and let the owner approve it with `--rights view,user`. A right applies to all machines.

## Commands that are safe to repeat

| Command | Result |
|---|---|
| `mush ls` | The machines, the path and the last contact |
| `mush facts` | The hardware and the system of all machines |
| `mush facts <machine>` | All facts of one machine |
| `mush names` | The names and the open ports |
| `mush device ls` | The control devices and their rights |
| `mush release ls` | The version of each machine |
| `mush docs --search <words>` | The sections that contain all the words |

These commands print text for persons, not JSON. The columns can change between versions. On a machine, a program that can use the service socket gets the roster as JSON with `mush service roster` ([services.md](services.md)).

## Run a command

```
mush exec nas -- df -h
mush exec nas --cd /srv/app -- git status
mush exec nas -- sh -c 'journalctl -n 50 | tail -5'
mush exec win-desk -- powershell -NoProfile -Command "Get-Service mush*"
mush exec --tag pi -- uptime
```

- Put `--` before the program.
- **mush starts the program directly, with no shell.** For a pipe, a variable or `&&`, start a shell yourself, as in the third example.
- With one machine, stdin, stdout and stderr go through, and the exit code is the exit code of the program. A code that does not fit in 0 to 255 becomes 1.
- Exit code 1 can also be a fault of mush. Then stderr starts with `Error:`.
- With `--tag` or `--all`, each line starts with the name of the machine. The output of a machine arrives when its program ends. The exit code is 1 if one machine or more failed.
- `mush exec` has no time limit. Use the time limit of your own tool.
- Do not use `mush shell` in a script. It is for a person.

The program runs as the default account of the machine. `--root` runs it as root or SYSTEM, and `--user <name>` as that account. Both need the right `root`.

## Files and ports

```
mush cp ./site.tar nas:/srv/
mush cp -r nas:/etc/nginx ./nginx
mush forward nas 5432 --local 15432
```

- A path on a machine is `name:path`. A folder needs `-r`.
- `mush forward` runs until you stop it, so start it in the background. It prints the local address on the first line.

## Commands that change something

**CAUTION: Ask the owner before you use these commands.** `reboot` and `off` start immediately and ask no question.

| Command | Effect |
|---|---|
| `mush reboot`, `mush off` | Stops the work on that machine. After `off`, a person can be necessary to start it. |
| `mush rm` | Removes a machine or a device. The same key can never return. |
| `mush set` | Changes a setting for the full mesh. `allow.*` opens ports. |
| `mush confirm`, `mush device approve`, `mush passkey approve` | Gives trust. A person must compare the check code. |
| `mush release approve` | Lets all machines install a new version |
| `mush invite` | Prints a secret. Do not put it in a log, in git or in a chat. |

Never read, print or copy the control folder. It contains the control key.

## Errors

| Message or effect | Reason and answer |
|---|---|
| `a different mush process uses the folder` | `mush ui` or a second command is open. Run commands such as `ls`, `set` and `exec --all` one after the other. `exec` and `cp` for one machine can run at the same time. |
| `no machine has the name` | The name is wrong, or the machine was removed. Run `mush ls`. |
| `cannot start …: No such file or directory` | The program is not on that machine, or the text needs a shell |
| `the machine does not accept this device` | This device was removed, or that machine did not get the news yet |
| `this device does not have the right …` | The owner must give this right. Do not try a different way. |
