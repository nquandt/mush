# Use mush: the parts, the connections and the protection

Read this first. It helps you to select what to install on each computer, how to connect, and how to protect the mesh.

## 1. `mush` and `mushd`

There is one program file. It does two jobs:

| | `mush` | `mushd` |
|---|---|---|
| What it is | A command that you run | A service that always runs |
| What it does | Gives orders to the machines | Keeps the machine in the mesh, and accepts orders |
| Its key | A **control key**, with the rights that the owner gave | A **machine key**, which controls no other machine |
| Runs as | You | An account with no rights. `mush-helper` runs beside it as root or SYSTEM, and checks each order |
| Install | The install command with no invite | The install command with an invite |

A computer with a control key is a **control device**. A computer with `mushd` is a **machine**. One computer can be both, and it then has two keys.

- A control device is not in `mush ls`. Use `mush device ls`.
- Nobody can open a session on a control device that is not also a machine.
- A machine cannot give orders to a different machine. So a stolen machine does not give control of the mesh.

## 2. What does this computer need?

| The computer | Install | Reason |
|---|---|---|
| Your laptop or desktop, from which you control the mesh | `mush` | It gives orders. It needs no service. |
| A server, a NAS or a Raspberry Pi | `mushd` | You want to manage it. `--lite` is sufficient if it needs no portal and no names. |
| Your desktop, which you also want to reach from other places | Both | Read the caution below. |
| A computer that uses names such as `nas.home.internal` | `mushd`, the full build | Only a machine can find the names. |
| A phone, or a computer where you cannot install programs | Nothing | Use the portal in a browser, with a passkey. |

**CAUTION: Think before you make a control device a machine.** Each control device or passkey with the right `root` can then become root on it. A root session can read the control key. So a device with only `root` can get `manage`.

To make a second control device, run `mush device request` on it. Then run `mush device approve` on a device with `manage`.

## 3. The ways to connect

| What you want | Use | Your computer needs | Who permits it |
|---|---|---|---|
| A shell, a command or a file copy | `mush shell`, `mush exec`, `mush cp` | A control key | Your rights |
| The same in a browser, on your control device | `mush ui` | A control key | Your rights |
| The same in a browser, from other places | The portal of a machine, through a door ([doors.md](doors.md)) | A passkey | The rights of the passkey |
| A TCP service, for a short time | `mush forward` ([howto](howto-reach-a-service.md)) | A control key | Your rights |
| A TCP service, always, by name | Names and `allow` rules ([howto](howto-reach-a-service.md)) | To be a machine | The `allow` rules |
| A stream between two programs | The service socket ([services.md](services.md)) | To be a machine | The `allow` rules, with `svc:` |

Two systems of permission exist, and they are independent:

- **Rights** belong to a person's device or passkey: `view`, `user`, `root`, `manage`.
- **`allow` rules** belong to machines. All ports between machines are closed until a rule opens them. Each program and each person on a permitted machine can use the open port, so keep the password of the service.

While `mush ui` is open, commands that read or change the mesh stop with an error, for example `mush ls`, `mush set` and `mush invite`. Do that work in the portal, or close it. `shell`, `exec`, `cp` and `forward` do not have this limit.

### How the data moves

mush makes these connections itself. You open no port in your router.

1. Two devices try a direct path, also on the local network.
2. If a direct path is not possible, the data goes through a relay. The relay cannot read it, but it sees addresses, times and amounts. You can run your own relay ([relay.md](relay.md)).
3. If two machines are never online at the same time, a mailbox can carry the changes of the mesh ([mailbox.md](mailbox.md)).

The option `--lan` uses only the local network.

A browser door is different: the machine that serves the page can read the data of the shells and copies that go through it.

## 4. The rights

| Right | What it permits | Give it to |
|---|---|---|
| `view` | See the machines and their data | A screen that only shows the state |
| `user` | Shells, commands, files and forwards as the default account of each machine | A device for daily work |
| `root` | The same as root or SYSTEM or a named account, and restart and power-off | A device that you trust fully |
| `manage` | Add and remove machines and devices, change settings and rules, approve updates | Two devices, not more than you need |

- The rights apply to all machines. mush has no rights for only one machine.
- If a machine has no default account, each session on it needs `root`.
- A passkey session in a browser never has `manage`. Each root order, restart or power-off needs a new tap.
- `mush device approve` and `mush passkey approve` give `view` and `user` if you do not use `--rights`.

## 5. Protect the mesh

Do these steps for each mesh:

1. **Write the 24 words on paper** when you run `mush init`, and keep the paper away from the computer. mush shows them one time and does not keep them. With no words and no device with `manage`, you must set up each machine again.
2. **Give `manage` to a second device.** `mush ls` shows a warning while there is only one.
3. **Compare the check code** each time that you confirm a machine or approve a device or a passkey. The code shows that nobody is between the two sides.
4. **Encrypt the disk of each control device** with BitLocker, FileVault or LUKS. The control key is a file, and each program that runs as you can read it.
5. **Make invites with a short life,** and run `mush close-invites` when you finish. An invite lets a computer join, but it gives no control.
6. **Write narrow `allow` rules.** Name the machines or use a tag. `*` means each machine, also a new one.
7. **Put a login in front of a public door,** for example Cloudflare Access. Never let the internet reach `portal.listen`.

Keep these secret: the 24 words, the control folder, open invites, and the token of a tunnel or relay. The names, the machine keys and the check codes give no access.

### If something goes wrong

| What occurred | What to do |
|---|---|
| A machine is lost or stolen | `mush rm <machine>` on a device with `manage` |
| A control device is lost | `mush rm <device>` on a different device with `manage` |
| A browser or a phone is lost | `mush passkey ls`, then `mush passkey rm <passkey>` |
| All devices with `manage` are lost | `mush recover` on a new computer, with the 24 words |
| An invite became public | `mush close-invites`, then remove the machines that you do not know |
| Another person knows the 24 words | Make a new mesh. There is no other repair. |

A machine that is offline hears about a removal when it is online again.

## 6. Common setups

**One person at home.** The laptop has `mush` with all rights. A second computer has `mush` with `manage` as the spare. The servers have `mushd`. You need no names, no rules and no door.

**The same, and access from a phone.** Add a door on two machines, with a login in front of it. Add a passkey for the phone, with only the rights that it needs.

**Machines that use services of each other.** Set the names, and add one `allow` rule for each service. The computers that use the names must be machines.

**A computer of your employer.** Obey the rules of your employer first. Do not install `mushd` on it, because each device with `root` could then control it. Do not put a control key on it, because the administrators of that computer could read the key. Use the portal through a door, with a passkey.

## More

- [ARCHITECTURE.md](ARCHITECTURE.md), section 4: the keys, the checks and the threats.
- [howto-cloudflare-tunnel.md](howto-cloudflare-tunnel.md): one public address on two machines.
