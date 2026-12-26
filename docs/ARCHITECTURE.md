# mush: design and architecture

Status: steps 1, 2 and 4 of section 13 work, the install of step 3 works, and names with HTTPS of step 5 work between Windows and Linux, 2026-12-20. Release 0.1.0 is on GitHub. Section 13 gives the test results and the open parts.

## 1. What mush is

mush connects the machines that one person owns, and it lets that person control them. Each machine runs one small daemon, `mushd`. The owner uses the `mush` CLI or the portal.

mush does these things:

- It registers a machine in a mesh with one command or one USB stick.
- It keeps an inventory of the machines: the roster says which machines are yours, and each machine tells the mesh its system, CPU, memory and disks ([facts.md](facts.md)).
- It lets the owner dial a machine by its key, with no open port and no fixed IP address.
- It gives a shell, commands, file copy, power control and port forward, as a normal user or as root.
- It updates itself on all machines, and it goes back when an update fails.
- It gives other programs a local API to find machines and open streams.

mush does not do these things:

- It does not run jobs, containers, apps or workloads. Other programs do that on top of mush.
- It is not a virtual network by default. Private names and HTTPS are an option for each mesh (section 10.1).
- It has no accounts and no server of its own. Two meshes share nothing. It does use public services to find machines and to relay data: n0 DNS, the BitTorrent DHT and the n0 relays. They have no authority, and the owner can replace the relays.
- It does not lock, erase or locate a lost device. It only blocks the device from the mesh (section 4.7).

## 2. The main decision: no leader and no required cloud

**Recommendation: mush has no leader, no lease, no database and no cloud account by default.**

Drover needs a leader because only one node may give a job to a worker. That rule causes the register, the epochs, the failover, the fencing, the backup copies and the Cloudflare Worker. mush has no jobs, so it does not need the rule.

mush shares only two kinds of data:

| Data | Who writes it | How it merges |
|---|---|---|
| **Roster**: who is in the mesh and what each key may do | The owner, with a signature | A set of signed statements. Two copies merge by union. |
| **Presence**: version, addresses, health | Each machine, about itself, with a signature | The record with the highest number wins. |

A set of signed statements needs no consensus. Any machine can store it and pass it on, and no machine can change it. Thus a lease in blob storage is not necessary, and a compare-and-swap is not necessary.

**mush has a direct mode only.** No managed mode exists, and the design must not add one. No machine, server or account decides who is in the mesh. Each machine with mush-full can serve the portal, and each one gives the same result. A public service can help to find a machine or relay its data, but it has no authority.

### Options that I compared

| Option | Cost | What the user must set up | Result |
|---|---|---|---|
| **A. Machines only** | $0 | Nothing | **Default.** |
| **B. A, plus a mailbox in an S3-compatible bucket** | $0 in the R2 free tier | One bucket and one key | Optional. It helps when two machines are never online at the same time. |
| C. A Cloudflare Worker with a Durable Object | $0 in the free tier | An account, a deploy, and usually a domain | Rejected as a requirement. It works well in Drover, but each user must deploy code. |
| D. An elected leader, as in Drover | $0 | A register for the election | Rejected. It solves a problem that mush does not have. |

### Is this only Tailscale with SSH?

Partly. Tailscale with SSH gives most of the connectivity. MeshCentral gives most of the machine control. The table shows the difference.

| Tool | What it needs | What is missing for this goal |
|---|---|---|
| Tailscale | An account at Tailscale | Machine control, updates of your own tools, a mesh with no third party in control |
| Headscale, NetBird (own server), Nebula | A server that is always on and has a public address | Machine control |
| Tunnet | Nothing in its direct mode, or a control server in its managed mode | In direct mode: separate rights for each device, machine control, updates of your own tools |
| MeshCentral | A server that is always on | A mesh that continues when the server stops |

Tunnet is the nearest one, because it also uses iroh. The table row comes from its source code (version 0.11.0) on 2026-12-24, not from a test. Its direct mode keeps the members in an `iroh-docs` document. All members have the write key of that document, and a coordinator signs the records in it.

mush does not use `iroh-docs` for the roster. A document keeps the newest value of each key, and its write key gives all or nothing. The roster needs rights for each device, and a removal that always wins. `iroh-docs` can be useful later as a shared store for your own programs. Then each document has its own write key, and that key gives no rights in the mesh.

Use Tailscale if you want a virtual network now. mush is useful when you want no server, no account, and a base for your own programs.

## 3. The parts

```
 owner laptop                                    machine
+-----------------------+                      +--------------------------------+
| mush (CLI)            |                      | mushd            (no rights)   |
| mush ui (portal on    |   iroh: QUIC,        |   iroh endpoint, roster, sync  |
|   127.0.0.1)          |<-------------------->|        | local socket or pipe  |
| controller key        |   direct, or through |        v                       |
+-----------------------+   a relay, always    | mushd helper (root or SYSTEM)  |
                            encrypted          |   checks each signature itself |
                                               |   starts sessions, installs    |
                                               +--------------------------------+
```

- **`mush`**: the CLI and the portal server.
- **`mushd`**: the daemon. It talks to the network. It has no admin rights.
- **`mushd helper`**: a small process with admin rights. It does not talk to the network. It checks the signature of the owner for each session.

All three are one binary with different names. The binary comes in two builds from the same code:

| Build | File | Contents |
|---|---|---|
| **mush-full** | `mush-<os>-<cpu>` | All parts. |
| **mush-lite** | `mush-lite-<os>-<cpu>` | Join, roster, presence, facts, the worker, power, wake, forward, the service socket and the updater. No portal, no private names or mesh CA, and no mailbox. |

On Windows x86_64 (0.1.3, release), mush-full is 21.9 MB and mush-lite is 18.6 MB. Most of the size is iroh, its TLS code and the HTTP client, which both builds need. So mush-lite is mainly fewer parts that can fail or be attacked, not a small program. A much smaller program needs a different base, as mush-leaf does.

Cargo features make the builds: `portal`, `names` and `mailbox` are on by default, and `--no-default-features` gives mush-lite. A machine always updates to the same build. The capabilities in its presence record tell the portal what it can do ([facts.md](facts.md#capabilities)). Install mush-lite with `--lite` (`install.sh`) or `-Lite` (`install.ps1`). Drover has three large binaries of 31 to 36 MiB that contain the same iroh and TLS code.

| Budget | Target | Drover agent, idle, measured 2026-11-12 |
|---|---|---|
| Binary size | 25 MB or less | 35.3 MiB |
| Idle memory, `mushd` | 25 MB or less | 24 to 27 MB |
| Idle memory, helper | 5 MB or less | - |

CI measures the budgets on each pull request. The targets are not proven.

### Systems

| System | Build | Service |
|---|---|---|
| Linux x86_64, aarch64, armv7 (static, musl) | One file for all distributions, and for a Raspberry Pi 2 or later | systemd |
| macOS aarch64, x86_64 | One file for each CPU | launchd daemons |
| Windows x86_64, aarch64 | One file for each CPU | Windows services |

A Raspberry Pi 1 or Zero (armv6) is not in the plan.

## 4. Identity and ownership

iroh proves that the other side holds a private key. It does not say if that key is welcome. mush adds that part.

### 4.1 Four kinds of key

| Key | Where it lives | What it can do |
|---|---|---|
| **Root key** | 24 words on paper or in a password manager. Not on a machine. | Everything. It can also cancel each other key. |
| **Controller key** | One for each owner device: laptop, desktop, phone | The capabilities that the owner gave it |
| **Invite key** | In an invite. Short life, limited uses. | Add machines to the mesh. Nothing else. |
| **Machine key** | One for each machine, made on that machine | Identify the machine. **It controls no other machine.** |
| **Passkey** | In the secure chip of a phone or laptop, synced by Apple, Google or Microsoft | The same as a controller key, for the portal in a browser (section 9) |

The last rule is the most important one. A stolen Raspberry Pi can read the list of machines, but it cannot open a session on one.

The screens and the guides say "control device" for a device that holds a controller key. One computer can be a machine and a control device. It then has two keys.

All keys are Ed25519. The machine key and the controller key are also the iroh endpoint keys, so the dial ID is the identity.

### 4.2 The mesh ID

`mush init` makes the root key and the first statement, the **genesis**. The mesh ID is the hash of the genesis. Each machine stores the genesis at install, in a file that only root can write. All trust starts there.

Two people who run `mush init` get two root keys and two mesh IDs. There is no shared name, server or registry, so the two meshes are independent.

### 4.3 Capabilities of a controller

| Capability | Lets a device |
|---|---|
| `view` | See machines, facts and activity |
| `user` | Open a shell, run commands and copy files as a normal user |
| `root` | Do the same as root or SYSTEM, and restart or shut down a machine |
| `manage` | Make invites, remove machines, approve updates, add and remove controllers |

The first laptop gets all four. A good default for a phone is `view` and `user`.

#### Add or replace a control device

**With a control device that works and has `manage`:**

1. Install mush on the new device and run `mush device request`. It makes its own key and shows a request, which contains its public key. It also shows a check code of two words and a number.
2. On the old device, run `mush device approve <request>`, or paste the request in the Trust screen. Compare the check code on both screens, and select the rights. mush calculates the check code from the keys of both devices and the mesh ID.
3. The old device signs `controller.add`. It then dials the new device and gives it the roster. The owner does not copy an answer back. No private key of a device moves between the devices.

**With no control device:** install mush on a new laptop and run `mush recover`.

1. The owner types the 24 words. mush makes the root key from them, in memory only.
2. mush finds the mesh through the meeting record (section 5.1) and gets the roster from a machine that is online.
3. The laptop makes a new controller key. The root key signs `controller.add` for it with all four rights.
4. mush shows the old control devices and asks which ones to remove. Then it deletes the root key from memory.

**With no control device and no words,** nobody can control the mesh again. The owner must go to each machine, sign in as its administrator, and add it to a new mesh. So `mush init` asks the owner to type some of the words again, and the portal shows a warning while there is only one control device.

### 4.4 Statements

The roster contains only these statements:

| Statement | Signer | Effect |
|---|---|---|
| `genesis` | root | Makes the mesh |
| `controller.add`, `controller.remove` | root or `manage` | Gives or removes a device |
| `invite.open`, `invite.close` | `manage` | Opens or closes an invite |
| `machine.join` | the invite key and the machine key | Adds a machine |
| `machine.confirm`, `machine.remove` | `manage` | Confirms or removes a machine |
| `machine.label` | `manage` | Sets the name and the tags |
| `setting` | `manage` | Sets relays, the mailbox and the update policy |
| `meeting.next` | `manage`, or root for a new block | Gives the number of the meeting key in use, and a check value. A member uses the check value to refuse a wrong key. |
| `release.approve` | `manage` | Approves one mush version for this mesh |

Rules that make the merge safe:

1. Each signer numbers its statements, and each statement contains the hash of the one before it.
2. A removal wins against an addition. A removed key never returns. The machine must join again with a new key.
3. For a name, a tag or a setting, the highest logical clock wins. The signer ID decides a tie.
4. A removal of a controller names the last good statement of that controller. All its later statements have no effect. So a thief cannot sign an old-dated statement.
5. A statement from the root key wins against all other statements.
6. A machine keeps and passes on a statement of an unknown kind. If that statement has the flag `critical`, the machine refuses new sessions until it gets an update.
7. Two control devices can remove each other, for example the owner's phone and a stolen laptop. No date shows which one is correct, because a thief can sign with any date. So both lose their rights until the root key decides. The machines stay in the mesh.
8. A control device that the owner restores from an old backup can use a statement number again. Then its chain has two ends, and both have an effect. A removal of that device can name only one end. So the device that removes it first signs the removals, confirmations and invites of the other end again. It does not do this for rights, settings and approved versions: `mush rm` shows them, and the owner decides. If the owner does not trust the newest statement, it signs nothing again.

### 4.5 How a machine checks a connection

| The caller is | The machine allows |
|---|---|
| Unknown | Only `mush/join/1`, with a valid invite and a rate limit |
| A machine in the roster | Only `mush/sync/1`, and services that the policy allows |
| A controller in the roster | `mush/op/1`, with a ticket, within its capabilities |
| Removed | Nothing. Open connections close. |

`mushd` does this check after the handshake and before a protocol starts. A dial ID is public, and a list of dial IDs gives no access.

**Tickets.** A network key can work in only one process. If each command used the key of the control device, two commands at the same time could not work. So each command makes a temporary network key. The control key signs a ticket for it: `"mush op ticket v1\0" ‖ mesh ‖ machine ‖ temporary key`. The machine reads the ticket on the first stream and then accepts more streams on that connection. A ticket only opens streams: the helper still checks a signature for each request (section 4.6). When the roster takes the rights away, the machine closes the connection.

### 4.6 How a session starts

`mushd` talks to the network, so the design assumes that it can have a fault. Thus the helper trusts only a signature, and `mushd` sees only encrypted bytes.

1. The helper sends `Hello`: a new X25519 key.
2. The controller sends `Ask`: its key, its own new X25519 key, and the encrypted request. The request has a signature over `"mush op v1\0" ‖ mesh ‖ machine ‖ hello key ‖ ask key ‖ blake3(request)`.
3. The helper checks the signature, its own copy of the roster, and the capability. Then it starts the session, and it writes a line in its activity record.
4. Each later message uses ChaCha20-Poly1305 with keys from the two X25519 keys, a key for each direction, and a counter.

The X25519 key of the helper is new for each session, so an old request does not work again. This needs no clock. That is important, because most Raspberry Pi models have no battery clock. It replaces the Drover grant, which had a life of 60 s and a file of used numbers. A changed byte stops the session, and a request for a different machine has no effect. Tests check both.

The rights:

| Request | Capability |
|---|---|
| The default account | `user`, but `root` if the session would get administrator rights (see below) |
| `--root`, or a named account | `root` |
| `reboot`, `off` | `root` |

The helper has two forms:

- **In `mushd`** (`mush daemon` with no `--helper`): sessions run as the account of `mushd`. `--root` works only if that account is root or an administrator. A named account works only if it is the same account.
- **A separate helper** (`mush helper`, as root or SYSTEM): `mushd` copies the bytes to it through a Unix socket (owner root, the group of `mushd`, mode 0660) or a named pipe (SYSTEM, administrators and services). The helper keeps its own roster file. It reads new statements from `mushd` and adds the valid ones. So a faulty `mushd` can hide a new statement, but it cannot make one or take one back. The installer runs `mush helper --setup` after the join. It writes the machine key, the folder of `mushd`, and the default account.

**The default account** is the person who ran the installer. If no default account is set and the helper has administrator rights, a session as the default account would have administrator rights. Then it needs `root`.

**Files and ports** use a worker process (`mush worker`) as the selected account. The helper and the worker use typed messages on stdin and stdout. So the checks of the operating system apply to each file. The worker writes a copy to `.NAME.HASH.mush-part`, checks the BLAKE3 hash, and then renames it. A copy continues after a break.

### 4.7 Threats

| Event | Effect | Answer |
|---|---|---|
| A dial ID becomes public | A stranger can connect and gets a refusal | The check in 4.5 and a rate limit |
| An invite leaks | A stranger can add a machine to the list. It gets no control of other machines. | A short life, a use limit, and a "new" mark until the owner confirms it |
| A machine is stolen | The thief can read the roster and the data on that disk | `mush rm <machine>` (see "A lost device" below). Use disk encryption if the data is important. |
| A laptop with a controller key is stolen | The thief has the capabilities of that laptop, if the key is unlocked | Remove it from another controller or with the root key |
| All controllers are lost | No control | `mush recover` with the 24 words |
| The root key leaks | The thief owns the mesh | Make a new mesh. There is no other answer. |
| A relay operator is curious | The operator sees IP addresses, times and data amounts. It cannot read the content. | A private relay |
| The mush release account is stolen | A bad version is published | No machine installs a version that the owner did not approve (section 8) |
| A fault in `mushd` | The attacker gets an account with no rights | The helper checks each signature itself |

**A lost device.** `mush rm <device>` is one action that blocks the device fully:

1. It removes the machine key. If the device is also a controller, it removes the controller key in the same step.
2. If the device was a controller, it shows the statements that the device signed last. The owner selects the last good one (rule 4 in section 4.4).
3. It closes each open invite that the device made or used. If not, a thief could join again with an invite that is still on the disk.
4. The online machines close their connections to the device and refuse new ones. The device gets no more roster changes.
5. It changes to the next meeting key (section 5.1). If the device had `manage`, it asks for the 24 words.
6. If the device had the mailbox key or a DNS token, mush tells the owner to replace it.

The device keeps its old copy of the roster. A remote lock, a remote erase and a location search are not in the scope of mush.

**A known limit.** A machine that did not hear about a removal still accepts the removed key. To make this time short, a machine syncs before it accepts a session after each start, and new removals go to all online machines at once. A machine that can reach nobody accepts sessions with its last roster, so that the owner can repair it on a LAN.

**A second known limit.** The Apple Secure Enclave does not support Ed25519. So a controller key is a file, not a key in hardware. Now only the rights of the folder protect this file. **Not made yet:** protection by the system key store, and a question for Touch ID or Windows Hello before a root or `manage` operation.

## 5. The network

### 5.1 How a dial works

`mush shell nas` finds the key of `nas` in the local roster. Then iroh tries these ways at the same time:

1. The last known addresses, from the presence record.
2. mDNS on the local network.
3. The signed address record in the n0 DNS service.
4. The BitTorrent DHT, as a fallback. `mushd` uses it only when it reached no neighbor for 10 minutes. The owner can turn it off. **Not made yet.** Now mush uses the DHT only for the meeting record below.

The connection can start on a relay and then move to a direct path. In the Drover tests, the move took less than 2 s. If a direct path is not possible, the relay stays in use.

A machine that is online and has internet stays connected to its relay. So a controller can dial it at any time.

#### When all addresses change

The dial ID is the key, and the key is on the disk. A restart, a new IP address or a new router does not change it. Each machine also has the full roster on its disk, so it knows the keys of all other machines.

| What occurs | How the machines find each other | Work for the owner |
|---|---|---|
| All machines restart, and all IP addresses change | Each machine publishes its new relay under its own key. The others look up that key. | None |
| The internet is down | mDNS on the same LAN | None |
| The n0 DNS service is down | The last known relay of each key, then mDNS, the DHT and the mailbox | None |
| One machine loses its disk | It has no key, so it is a new machine | One new invite. The portal offers to replace the old one. |
| All machines lose their disks | The laptop still has the roster with the names and tags | One invite for all machines, then the install |
| All controllers are lost | The 24 words and the meeting record (below) | Type the words on a new laptop |
| A machine was off for a year, and all its known neighbors are gone | The meeting record, if no removal occurred in that time | None, or one new invite |

**The meeting record.** The roster alone does not help an owner who has only the 24 words, because the words contain no machine keys. So the mesh has meeting keys with the numbers 0, 1, 2 and so on. mush derives them from the root key. Only one number is in use at a time, and each member has a copy of that key.

1. Members publish a small record under the meeting key, in the n0 DNS service and in the DHT. It contains the dial IDs of up to 20 members that are online. It is encrypted with a second key that mush also derives from the root key and the number, so the 24 words are sufficient to find the record and to read it. Members write the record again at regular times, because the public services delete old records. They read it after each write, because the services can answer "OK" and not use the record.
2. A machine or an owner that finds no member reads this record and dials those members.
3. The record gives no trust. All roster data still needs its signatures. A stolen machine can write a wrong record, but it cannot join a false machine to the mesh. The last known addresses and the DHT lookup of each key still work.

**Why the keys have numbers.** A lost device has the meeting key. It can write one record with a date far in the future, and then both services refuse all correct records. A test showed this ([spike 1](spikes/01-meeting-record.md)). So each removal changes to the next number:

1. Each control device with `manage` holds a block of 32 meeting keys. All other devices hold only the key in use.
2. `mush rm` signs a statement with the next number. The key goes from member to member on a checked connection, and never to the removed device. It is not in the roster.
3. If the lost device had `manage`, it knows the full block. Then mush asks for the 24 words, to make the next block. Until then, the mesh works, but the lost device can block the meeting record.
4. `mush recover` reads all numbers of the first four blocks, dials the members from all records that it can read, and merges their rosters. One false record thus has no effect. One block takes about 1 s on n0 DNS and 5 s on the DHT.

A known limit: a machine can be off during a removal and then find none of its known neighbors. It cannot read the new record, so it needs a new invite.

`mush export` also writes the roster to a file. It contains no private key. This file is necessary only when all machines and all controllers are lost, and the owner wants the old names and tags again.

### 5.2 How machines stay in sync

- Each `mushd` selects 2 or 3 neighbors from the roster, and 4 above 100 machines. It will prefer one on another network (not made yet). Others select it too. It replaces one neighbor with a random one each hour, so no group of machines stays separate.
- Each minute it compares the roster hash with a neighbor. If the hashes differ, the two exchange the missing statements.
- A new statement goes to all neighbors immediately. They pass it on.
- Each new connection starts with a sync. So "reachable now" means that the other machine answered and accepted this device.
- A presence record is new each 5 minutes, or immediately after an important change. The neighbors pass it on one time.

**A member that the other side does not know yet.** A new machine can dial a member that has an old roster. That member must not refuse a correct machine, and it must not give data to a stranger. So the unknown device sends its statements first:

1. The unknown device gets only the hashes of the roster parts. It gets no statement.
2. It sends its statements. The limits are 4 MB, 60 s, and 16 unknown devices at the same time.
3. The member merges them in memory. It accepts the device only if the result makes the device a member.
4. Then the two machines do a normal sync.

A removed device stays out, because a removal wins against an addition. A copy of the roster gives a stranger nothing. One rare case stays: if two machines do not know each other, both refuse. A sync of each of them with another member corrects this.

There is no connection from each machine to each other machine. For 50 machines and a record of 200 bytes, presence uses about 86 MB each month in each direction for each machine. This is a calculation, not a measurement.

**Idle cost, measured on 2026-12-20** with 3 machines on one computer, the public relays, and samples of 5 minutes:

| Item | Value |
|---|---|
| Memory of `mushd` | 5 to 6 MB private, 20 to 27 MB total |
| Processor time of `mushd` | About 0.07 s each minute |
| Relay reports of iroh | About 1.3 GB each month. It was 4.5 GB before the change below. |
| Connection to the home relay | 450 to 650 MB each month |
| Each neighbor connection | 140 to 400 MB each month |

So an idle machine uses about 2 to 3 GB each month. Most of it is not mush data. iroh opens new connections to each relay in its list every 20 to 26 s ([iroh issue 4715](https://github.com/n0-computer/iroh/issues/4715), open). To decrease this, `mushd` keeps only its home relay in the list when the connection is stable. It puts all relays back after 30 s with no good connection, and each 6 hours. On a link with a data limit, this traffic can be too much. Measure again after each iroh update. On the LAN, `mushd` searches with mDNS each 30 s.

The sync protocol is our own, and it is small. `iroh-gossip` is the alternative. It is at 0.103 and is not stable yet, and a union of sets does not need it.

**The portal does not trust gossip for "online".** When it opens, it dials the machines directly. It shows "reachable now" or "last heard 4 minutes ago", and not one word for both.

#### 100 and 1,000 machines

The design target for the first version is 100 machines. The rules below make 1,000 possible with no change of the protocol. The simulation in `crates/mush-core/tests/merge.rs` confirms the connections, the steps and the roster size: 8 connections on average and 16 at most, 5 steps, and 676 KB for 1,000 machines. One new statement needs 2.6 KB between two machines. The other numbers are calculations.

| Part | 100 machines | 1,000 machines |
|---|---|---|
| Connections of each machine | About 5 | About 8. The number does not grow with the mesh. |
| Steps for a new statement to reach all | About 4 | About 5 |
| Roster size (3 statements for each machine, 300 bytes each) | 90 KB | 900 KB |
| Presence traffic for each machine, with a record each 5 minutes | 170 MB each month | 1.7 GB each month, which is too much for some links |
| The same, with rule 2 below | 170 MB | 170 MB |
| An update of one machine after the other, 1 minute each | 1.7 hours | 17 hours, which is too slow |
| The same, with rule 3 below | About 15 minutes | About 30 minutes |

Rules for a large mesh:

1. The minute check compares only the roster. It splits the roster into 256 parts, so two machines exchange only the parts that differ.
2. Above 100 machines, the time between presence records grows with the size. At 1,000 machines it is 50 minutes. An important change and a failed update still go out immediately.
3. An update goes in waves: the test machines, then 5%, 25% and all. If more than 2 machines in a wave fail, the next wave does not start. A machine in an active update reports immediately, so rule 2 does not delay a wave.
4. The portal dials only the machines on the screen, 20 at a time. For the others it shows the last contact. A dial of one machine does not become slower in a large mesh.
5. The owner can confirm all machines of one invite with one signature.

Limits outside mush for a large mesh:

- **Relays.** Your own relays are optional at all sizes. The relay limit applies to each connection, and direct data does not use the relay. Each machine keeps one idle connection to its relay. n0 says that one managed relay holds 60,000 connections, so 1,000 is a small number. In our test, a public relay gave 125 kB/s to one connection ([spike 2](spikes/02-dial.md)). n0 does not publish this limit, gives no uptime promise, and supports them for development and hobby use only. Add your own relay for uptime, or if many machines have no direct path ([rate limits](https://docs.iroh.computer/relays/rate-limiting), [public relays](https://docs.iroh.computer/iroh-services/relays/public)).
- **Mailbox.** The R2 free tier is sufficient for about 115 machines that all use the mailbox at the same time.
- **Let's Encrypt.** New certificates are limited to 50 each week for one domain. Request them only for machines that share a service, or use the mesh CA.

Above some thousands of machines, a full roster on each machine is the wrong design. mush does not plan for that size.

### 5.3 Relays

| Choice | Cost | Use it when |
|---|---|---|
| **n0 public relays** (default) | $0 | You start, or you have a home mesh |
| **Your own `iroh-relay`** | The cost of a small server, or $0 on a machine with a public address | You move large files over a relay, or you want privacy |
| **A hosted relay from n0** | A paid plan. See the n0 price page. | You want no server to manage |

**Caution.** n0 says that its public relays have rate limits and no uptime promise, and it recommends them for development and tests. If they stop, machines on the same LAN still connect, and machines with a known public address can still connect. Other dials fail.

**Speed.** At 125 kB/s, a copy of 1 GB needs about 2.3 hours. The portal and the CLI show "relay" and the expected time before a large copy starts.

To change the relay, the owner signs one `setting` statement: `mush relay add https://relay.example.com`. Both relays stay active until each machine uses the new one. Then the owner removes the old one. The guide for a private relay must include its access check, because an open relay serves everybody. [relay.md](relay.md) is that guide: `mush set relay.<label> "<url> <token>"`, and `mush set relay.public off`.

### 5.4 The optional mailbox

Two machines that are never online at the same time cannot sync. One machine that is always on fixes this. A Raspberry Pi is sufficient. A mailbox is the alternative.

- It is a bucket with an S3 API, for example Cloudflare R2.
- Each statement is one object, and its name is its hash. No object changes, so no lock is necessary.
- mush encrypts all objects with a mesh key. The bucket provider sees only sizes and times.
- A machine uses the mailbox only when it reaches no neighbor.

In the worst case, each machine does one list and one write each 10 minutes. That is 8,640 operations each month. The R2 free tier has 1 million of these operations each month, which is sufficient for about 115 machines.

**Limit.** Each machine has the bucket key. A stolen machine cannot change a statement, but it can delete objects. The machines still have their copies.

### 5.5 Protocols

| ALPN | Purpose | Who can call it |
|---|---|---|
| `mush/join/1` | Join with an invite | Anybody, with a rate limit |
| `mush/sync/1` | Roster, presence and facts | Machines and controllers |
| `mush/op/1` | Shell, exec, files, ports, power | Controllers with `user` or `root`, with a ticket |
| `mush/blob/1` | Get a release file by its hash | Machines |
| `mush/svc/1` | Streams of other programs (section 10) | By policy |

Each file operation is a typed message. mush never sends a script to a machine to copy a file. Drover did that first, and it failed on Windows (ADR 090).

## 6. Add a machine

### 6.1 The invite

`mush invite` opens an invite and prints one command for each system. The default is one machine and one hour.

```
# Linux and macOS
curl -fsSL https://github.com/nquandt/mush/releases/latest/download/install.sh | sudo sh -s -- mush1_4kQ9...

# Windows, in PowerShell as administrator
& ([scriptblock]::Create((irm https://github.com/nquandt/mush/releases/latest/download/install.ps1))) mush1_4kQ9...
```

Without an invite, the same commands install only the program, with no services and no join. This is for a computer of the owner. The updater does not update it, so the owner runs the command again.

The invite contains the mesh ID, the invite key, and the dial IDs of members. It is 136 to 200 characters. It does not contain the root public key, because the mesh ID is the hash of the genesis, and the genesis contains that key.

If no machine is online, `mush invite` accepts the new machine itself. Keep its window open until the machine is in the mesh.

### 6.2 What occurs on the new machine

1. The script selects the file for the system and the CPU, and checks its SHA-256 sum. This finds a damaged download. It does not protect from a changed release page, because the sum and the script come from the same page. The first install trusts HTTPS and GitHub. Later updates check two signatures (section 8).
2. The installer puts `mush` in the PATH: a link in `/usr/local/bin` on Linux and macOS, and the PATH of all accounts on Windows. It makes the account, the folders and the two services. On Windows, it also adds an inbound firewall rule for `mushd`, only for UDP. Without the rule, Windows can refuse a connection from the same LAN.
3. `mushd` makes the machine key. The key never leaves the machine.
4. `mushd` signs a `machine.join` statement with the invite key and the machine key.
5. `mushd` dials a member from the invite. If no member is online, it tries again until the invite ends.
6. The member checks the statement and sends the roster. The machine is now in the mesh, and the portal shows it as "new".

The installer and the portal show the same short check code, which comes from the machine key. The owner can compare the two codes and confirm the machine.

No approval step stops the machine. This is safe because a machine key controls nothing.

If more machines than the limit use one invite, mush cannot know which one is correct. So all unconfirmed machines of that invite go on hold, and the portal asks the owner.

### 6.3 USB

`mush usb E:` writes a folder to a USB stick: the files for all systems, an invite for 10 machines and 30 days, and one starter for each system. It works with no internet for the install. The join occurs when the machine is online.

`mush usb E: --first-boot` also writes files for an install with no keyboard:

- Raspberry Pi OS and Ubuntu: cloud-init.
- Windows: `autounattend.xml`.
- Debian: a preseed part.

Windows and macOS do not start a program from a USB stick automatically. Without `--first-boot`, a person must start the file one time.

**Caution.** The stick contains an invite. If you lose it, run `mush invite close`.

### 6.4 Special cases

| Case | Behavior |
|---|---|
| Two machines have the same name | The second gets `-2`. The key is the identity, not the name. |
| A disk is copied to a second machine | `mushd` sees a different hardware ID, makes a new key, and needs a new invite |
| A machine is installed again | It joins as a new machine. The portal offers to replace the old one. |
| A machine is asleep | `mush wake nas` asks a neighbor on the same LAN to send a Wake-on-LAN packet |

## 7. Control a machine

```
mush ls                                   all machines, the path and the last contact
mush shell nas                            a shell as the default user
mush shell nas --root                     a shell as root or SYSTEM
mush exec nas -- df -h                    one command, with its exit code
mush exec --tag pi -- uptime              the same command on many machines
mush cp ./site.tar nas:/srv/              copy to a machine
mush cp nas:/srv/db.bak mini:/backup/     copy from one machine to another
mush forward win-desk 3389                use RDP on localhost
mush reboot pi-garage

mush init                                 make a mesh and its 24 words
mush invite                               print the install command for a new machine
mush rm old-nas                           block a machine or a lost device
mush device request                       on a new laptop: ask to control the mesh
mush device approve <request>             on a control device: permit it
mush recover                              on a new laptop: use the 24 words
mush ui                                   open the portal
```

- **The default user** is the person who ran the installer. `--user NAME` selects another.
- **Copy between two machines**: in the first version, the bytes go through the laptop. A later version sends them directly: the controller signs one request for each side.
- **A forward** opens a port on `127.0.0.1` of the laptop. Each TCP connection is a new session of the worker. If the local port is in use (for example 3389 on Windows), mush selects a free port and shows it.
- **Many machines**: `exec --tag` and `exec --all` work on 20 machines at the same time and put the name of the machine before each line.
- **A copy can continue** after a break. The target file appears only after the hash is correct.
- **A copy does not block a shell.** On a relay, mush sends pieces of 16 KiB, one at a time. In the test, the copy had the same speed, and the slowest small request changed from 16 s to 0.2 s.
- **Activity**: each machine writes a record of each session: the key, the time, the kind and the program. Only root can write it. The record does not contain arguments, because they can contain secrets.

### Limits of the systems

| System | Limit |
|---|---|
| macOS | A daemon cannot read Desktop, Documents and some other folders until the owner gives it Full Disk Access one time, at the screen |
| macOS | With FileVault on, a restarted Mac stays offline until a person unlocks it |
| Windows | A session as a user who is not signed in uses S4U, with no password. It cannot open network shares or files with user encryption. It gets its own desktop. A session as a signed-in user uses the token of that user and the desktop `winsta0\default`. |
| Windows | `--root` and a different account need SYSTEM or `Administrators`. An elevated service account that is not in `Administrators` gets no root session. |
| Windows | mush links the C runtime statically, because a clean Windows has no Visual C++ runtime. |

## 8. Updates

### 8.1 Two signatures

A machine installs a version only if both are true:

1. The mush project signed the release.
2. The owner of the mesh approved that exact release, by hash.

So a stolen project account cannot reach a machine, and a stolen controller cannot install a program of its own through the updater. An owner can select `auto`, which approves a new release after 7 days. It is off by default.

### 8.2 A rollout with no leader

The `release.approve` statement contains the order: first the test machines, then all others. Each machine decides for itself from the presence records:

1. The machines sort themselves by group and then by ID. Below 20 machines, they update one after the other. Above that, they update in waves (section 5.2).
2. A machine starts when the machine or the wave before it reports "healthy on the new version".
3. It skips a machine that was not heard for 10 minutes. That machine updates when it returns. It also skips a `mushd` that runs with no helper (the flag `manual` in its presence record), because that `mushd` cannot install an update.
4. If a machine reports a failure, all later machines stop. In waves, the limit is 2 failures. The portal shows the cause.

The release file comes from a neighbor or from GitHub. The hash must be correct in both cases.

### 8.3 Install and go back

1. `mushd` downloads the file. The helper copies it to its own folder and checks both signatures again.
2. The helper runs the new file with `--version`. A file for the wrong CPU stops here.
3. The helper keeps the old version, changes to the new one, and starts `mushd`.
4. The new `mushd` has 5 minutes to sync with one member. If it cannot, the helper goes back and reports the failure.
5. The helper changes its own file last, after a good trial.

Open sessions hold an update for a maximum of 1 hour.

### 8.4 The files and the commands

- The project key: `PROJECT_KEY` in `mush-core/src/release.rs`. Its private part is in a file on the computer of the maintainer, never in the repository.
- A release: `releases/<version>/manifest`, `SHA256SUMS`, and one file `mush-<os>-<cpu>[.exe]` for each target, for example `mush-linux-x86_64`. `releases/latest` holds the newest version. The default place is GitHub Releases: `https://github.com/nquandt/mush/releases/download/v<version>/<file>`, and `releases/latest/download/latest`. GitHub sends the files from `release-assets.githubusercontent.com`; the updater permits only that redirect. The setting `release.url` in the roster changes the place; a different place uses `<url>/<version>/<file>`.
- The manifest is postcard data with the version, the time and a BLAKE3 hash and a size for each file, then an Ed25519 signature of the project key. The owner approves the BLAKE3 hash of the full manifest file.
- `mush release approve [VERSION]` downloads and checks the manifest, then signs `release.approve`. `mush release ls` shows the version of each machine.
- `scripts/publish.sh VERSION DIR --latest` signs the files of a folder and makes a GitHub release with them, their sums and the install scripts.
- `install.sh` and `install.ps1` download `latest`, check the SHA-256 sum, and run `mush install`. They trust HTTPS. The updater trusts only the two signatures.

What a machine does:

1. Every 60 s, `mushd` looks for an approved version that is newer than its own and that did not fail before.
2. The order is: the machines with the tag `test`, then all others, sorted by key. A machine waits while a machine before it was heard in the last 10 minutes and has an older version. A machine that failed stays on its old version, so all machines after it wait. That is the stop.
3. `mushd` downloads the manifest and the file, and checks the approval, the signature, the size and the hash. It writes the file to `update/` in its folder and asks the helper.
4. The helper checks all of it again with its own roster, runs the new file with `--version`, keeps the old file as `mush.old`, and starts `mushd` again.
5. The new `mushd` tells the helper "healthy" after its first sync. The helper then removes the trial and starts again from the new file. Without "healthy" in 5 minutes, the helper puts the old file back and starts `mushd` again. That `mushd` sees the failure and does not try that version again.

## 9. The portal

The [design canvas](https://claude.ai/artifact/PJ7WkKGYts3EPYfAUwXV6J) shows the screens. This section gives the architecture.

### 9.1 Where it runs: in each mushd

**Changed on 2026-12-20, after the first test of mush.femur.dev.** Before, only `mush ui` on a control device served the portal, because the portal signed with a controller key in a folder. So the site stopped when that one computer stopped. Now each mushd serves the portal, and the **browser** holds the key, as a passkey. No machine is special, and any machine can be the door.

| Form | How |
|---|---|
| **Portal in each mushd** | Each mushd serves the pages on `127.0.0.1:7120`. The setting `portal.listen` changes the address for all machines (`off` stops it), and the environment variable `MUSH_PORTAL_LISTEN` changes it for one machine. The owner signs in with a passkey. |
| **`mush ui`** | The same pages from a control device folder, with no passkey. For the first setup, and for a computer with no browser login. |

**The trust rule stays the same.** A machine key controls no machine, also when its mushd serves the portal. The mushd that serves the page only forwards commands that the browser signed. Each target machine checks the signature itself.

#### How a browser signs in

1. The browser makes a **session key** (Ed25519, WebCrypto, not extractable) for this tab.
2. One passkey tap signs a **session grant**: the session key, the rights, the mesh ID and an end time of at most 12 hours.
3. For each command, the session key signs an **order**: the operation, the target machine key, the time and a random number. The mushd that serves the page sends the grant and the order with the operation.
4. The target machine checks the chain: the passkey is in the roster and not removed, the passkey signed the grant, the grant is current and has the rights, and the session key signed this order for this machine. It refuses an order older than 2 minutes, and it keeps the random numbers of that time to refuse a copy.
5. **Root needs a new tap.** For `root`, a reboot or a power-off, the passkey signs the order itself. A session key cannot do it.

The page of the portal uses the same grant for `view`. The mushd that serves it checks the grant before it shows the list.

#### Why passkeys and not a passphrase

- Each machine has the roster. A key from a passphrase puts its public half there, so a thief with one machine can try passphrases offline with no limit. A passkey is random and stays in the chip.
- Each mushd serves the page, so a changed machine can serve a changed page. That page can steal a passphrase, and then the attacker has the key forever. With a passkey the page can only ask for signatures, while the tab is open, and only `root` needs a new tap.
- The 24 words already cover the loss of all devices.

#### Add a passkey

1. Open the portal on any machine, and select **Add this browser**. The browser makes a passkey and shows a request with a check code.
2. Approve the request on a control device with `manage`: `mush passkey approve <request>`, and compare the check code. The control device signs `passkey.add` with the rights. A passkey session cannot do this, because it never has `manage`: a passkey cannot sign statements of the roster.

`mush passkey ls` shows the passkeys. `mush passkey rm <name>` removes one, and the portal of each machine refuses its grant when the roster arrives.

#### How the page and mushd talk

- The sign-in has two calls: `/api/b/grant/start` gives the grant to sign, and `/api/b/grant/finish` checks the passkey signature and gives a token. The page sends the token in the header `x-mush-grant`.
- When a request needs a session on a machine, mushd answers `428` with the orders to sign. The page signs them, and sends the same request again with `x-mush-orders`. A request to many machines, or a copy between two machines, starts only when all its orders are signed, so no machine runs a command two times.
- A terminal sends the grant and its order in the first message of the WebSocket, because a browser cannot set headers there. `/api/term/need` gives the order to sign first.
- mushd has no state for a browser. Any mushd accepts the same token, so a door can send the requests of one page to different machines.

A passkey is bound to one domain. A passkey made at `mush.example.com` does not work at a Tailscale name. Add one passkey for each address that you use. `passkey.add` stores the domain and the allowed origins.

#### Reach the portal from outside

mush does not select the door. The owner selects one. [doors.md](doors.md) gives the steps for each door.

| Door | What to do |
|---|---|
| LAN only | Set `portal.listen` to the LAN address, and open `http://<machine>:7120`. A passkey needs HTTPS or `localhost`, so use the mesh CA (section 10.1). |
| Cloudflare Tunnel and Access | Run `cloudflared` with the same tunnel on two or more machines. Cloudflare uses a connector that works. |
| Tailscale | `tailscale serve 7120` on one or more machines. |
| An own proxy | nginx or Caddy with OIDC, to the port of one or more machines |

The door only keeps strangers away from the page. It gives no right to act. Only a passkey in the roster can do that.

**Caution:** remove the door of a machine when you remove the machine. Example: delete its Cloudflare connector. A removed machine with a door can still serve a changed page and ask for taps.

**What the serving mushd can see.** The data of a shell or a copy goes through the mushd that serves the page. That mushd can read it, but it cannot start a session of its own. Use the portal through machines that you trust as much as the browser.

**Older versions.** `passkey.add` is a statement that 0.1 does not know, and it is not critical. A machine on 0.1 ignores it, so it refuses orders from a browser but keeps all else.

#### Before 2026-12-20

The plan was a static page with iroh in WebAssembly ([spike 5](spikes/05-browser.md)). The passkey design replaces it. A browser cannot dial iroh directly, so a mushd must forward anyway, and a static host that can change the page has the same risk as a changed mushd.

### 9.2 Ideas behind the screens

1. **The machines are the home page.** There is no dashboard of charts. The question is always "can I reach it, and what do I want to do there?"
2. **The path is always visible**: local, direct or relay. It explains why a machine is slow.
3. **Select machines, then act.** One command can run on many machines. The portal groups machines that give the same answer, so a different one is easy to see.
4. **Files is a file explorer for one machine.** The page **Transfer** has two sides, like an SFTP program: a machine on each side, arrows or drag between them, and a queue of the copies.
5. **Detail opens beside the list.** A corner arrow opens the full page. This is your Drover rule.
6. **Trust has its own page.** It shows each key, what it can do, and who added it.
7. **Root looks different.** The title of a root session is orange, and the prompt shows `root@`. The frame stays neutral.
8. **Light and dark are equal.** The portal follows the system setting. The owner can select light or dark, and the browser keeps that choice. All colors come from one token file, and each text color has a contrast of 4.5:1 or more in both themes.

## 10. The base for other programs

`mushd` has a local socket (a named pipe on Windows). A program such as a future Drover can use it to:

- read the roster and watch for changes;
- offer a service by name, for example `drover.agent`, and learn which machine opens each stream;
- open a stream to a service on another machine.

All streams between machines are refused by default. The owner signs a policy, for example "machines with the tag `worker` can reach `drover.agent` on machines with the tag `worker`". mush does not know what the stream contains. The target checks the policy again after each change of the roster, and stops the streams that it does not permit now.

[services.md](services.md) gives the socket paths, the protocol and the policy items `svc:<name>`.

This is the line between the two projects: **mush knows which machines exist and how to reach them. Other programs decide what runs there.**

### 10.1 Option: private names and HTTPS

Status: the owner agreed on 2026-12-19 to names and TCP first, with support for `.internal` and for an owned domain. It is off by default. The owner sets it on with one signed `setting` statement.

With this option, `https://nas.home.internal` opens a service on `nas` from any machine that the policy allows. The name is `<machine>.<mesh>.internal`.

**The name ending.** `.internal` is the default, because ICANN reserved it permanently for private use. Do not use `.home`: RFC 8375 replaced it with `home.arpa`, because `.home` queries leak to the public DNS. An owner can also use a domain that they own, for example `mesh.example.com`.

**The names come from the roster.** Each `mushd` answers DNS queries for its own mesh only, and only from the same machine. The helper tells the system to send only that name ending to `mushd`: NRPT on Windows, `/etc/resolver` on macOS, and systemd-resolved on Linux. All other DNS queries stay as they are. No DNS server is necessary. Linux without systemd-resolved needs a different method.

**Two levels of network:**

| | Level 1: names and ports | Level 2: virtual network |
|---|---|---|
| How | Each remote machine gets a local address in `127.0.0.0/8`. `mushd` sends each TCP connection through iroh. | A virtual network adapter, and a private IPv6 address for each machine |
| Works for | TCP: web, SSH, databases, RDP, file shares on a free port | All IP traffic: also UDP and ping |
| Needs | The helper, to set the resolver, the local addresses and the low ports | A network driver on Windows, and a packet path with admin rights on all systems |
| Conflicts | A program that already listens on the same port on all addresses | Other VPN programs, routes and packet sizes |
| Cost to build | Small. It uses `mush/fwd/1`. | Large. It is the main work of Tailscale and Nebula. |

**Decision: level 1.** The owner does not need UDP or real IP addresses now. Build level 2 only if a real program needs them. Names, policy and certificates are the same for both levels, so level 1 is not lost work.

**Level 2, if we build it.** A test program works on Linux ([spike 6](spikes/06-overlay.md)). It is slower than a stream on a fast network. The first real reason is a Windows file share: Windows itself uses port 445 on all addresses, so level 1 needs a different port. These are the rules for the design:

- It is optional and off by default. The owner sets it on with one signed setting, and only machines of the mesh can use it.
- Each machine has a private IPv6 address that comes from its key. The names of level 1 then give this address, and a reverse lookup gives the name.
- The rules for services stay the same, and the default is no access. An address does not give access.
- The receiver refuses a packet if its sender address is not the address of the machine that sent it.
- iroh never uses an overlay address as a path.
- The adapter belongs to the helper, because `mushd` has no rights. On Windows it uses the Wintun driver.

**Access.** A name does not give access. Today a machine key controls no other machine, and that rule must stay. So the owner signs a policy for each service, for example "machines with the tag `desk` can reach port 443 on `nas`". The default is no access. The policy identifies the machine, not the person: each local user and program on an allowed machine can use the connection.

**HTTPS.** iroh already encrypts all traffic between machines. HTTPS is necessary because browsers and many programs require it. `mushd` can end the HTTPS connection and send the request to a local port.

#### Two independent settings

The owner selects a name ending and a certificate source. Each one is a signed setting.

- **Name ending:** `<mesh>.internal`, or a domain that the owner has, for example `mesh.example.com`.
- **Certificate source:** none, mesh CA, public CA, or own files.

| Deployment | Name ending | Certificates | What the owner must do |
|---|---|---|---|
| **1. Connect only** (default) | None | None | Nothing |
| **2. Private** | `.internal` | Mesh CA | Approve the CA on each machine that opens the sites |
| **3. Own domain, automatic** | Own domain | Public CA with DNS-01 | Give one DNS token to one machine |
| **4. Own domain, private** | Own domain | Mesh CA | Same as 2. No name goes into a public log. |
| **5. Own files** | Either | Files from the owner, for example from a company CA | Give new files before the old ones end |
| **6. Names only** | Either | None | Nothing. For SSH, databases and HTTP. |

A public CA with `.internal` is not possible, and the setup refuses it. The owner can change from one deployment to another later. During the change, both names work.

With an owned domain, the machine names do not need public address records. `mushd` answers them in the mesh. The public DNS contains only the validation records.

#### Mesh CA

1. A controller makes the CA key. The key never goes to a machine.
2. The CA has a name constraint for the mesh name ending. This limits the damage of a stolen key, if the program checks the constraint. A spike must test each system.
3. The controller signs a CA certificate for each machine that is valid only for the name of that machine. The machine then renews its own short certificates, so no online CA is necessary.
4. The install of the CA is a separate choice on each machine. mush never installs it without a question.
5. Firefox, Java and containers can use their own list of CAs. The portal shows this limit.
6. The removal of a machine also stops its name and its access.

#### Public CA

Let's Encrypt is the first one. The validation is DNS-01, because the machines have no public address.

1. The owner selects one machine that is always on. It holds the DNS token and requests the certificates.
2. Each machine makes its own private key and sends only a certificate request. No machine shares a key.
3. The default is one certificate for each machine name, so the name goes into a public log. The portal says this before the first request. Let's Encrypt permits 50 new certificates each week for one domain, and renewals with ARI do not count.
4. Renewal uses ARI and not a fixed date. Let's Encrypt reduces the certificate life from 90 to 45 days by 2028.
5. DNS providers are small plugins. Cloudflare is the first. A general method is a CNAME from `_acme-challenge` to a different DNS zone, so the token cannot change the main zone.
6. Plan for DNS-PERSIST-01. It uses one permanent TXT record, so **no DNS token is necessary**. It will work with each DNS provider. On 2026-11-16 it was not in production at Let's Encrypt, so the first version cannot depend on it.

#### What Cloudflare can and cannot do

| Cloudflare product | Use in mush |
|---|---|
| **DNS** | Yes. It is the first DNS plugin for Let's Encrypt. The free plan is sufficient. |
| **Origin CA certificates** | No. Only Cloudflare trusts them. A browser that connects directly shows an error. |
| **Edge certificates (Universal SSL)** | No. Cloudflare keeps the private key, so the certificate works only on Cloudflare servers. |
| **Tunnel** | Not part of mush. Use `cloudflared` when a service must be public. An Origin CA certificate can help there. |

#### Limits to test

- A browser with its own secure DNS can ignore the system setting. Then the names do not work until the owner changes the browser setting.
- A program that listens on all addresses of a machine can block the local address for the same port.

### 10.2 Option: the public name of the portal, on the same computer

Status: part 1 works on Linux with a real install, and on Windows with a helper that an administrator started by hand (2026-12-23). Off by default. Part 2, the certificate from Let's Encrypt with DNS-01, is not made yet.

A public door gives the portal one name, for example `mush.example.com`. With this option, a computer in the mesh opens the same name from its own `mushd`, and does not use the public door. Other computers continue to use the public door.

- **The setting** is `portal.name` = `<name> <who>`, for example `mush.example.com tag:desk`. `<who>` is `*`, `tag:<tag>` or a machine name.
- **mushd** ends HTTPS on `127.63.255.54:443`. Only programs on the same computer can reach this address. The certificate and its key are the files `portal.crt` and `portal.key` (PEM) in the folder of mushd. mushd listens only while the certificate is good for the name, and it reads the files again each 10 seconds.
- **The helper** asks `https://<name>/api/b/hello` at that address each 3 seconds. While the mushd of this mesh answers, the hosts file has one line for the name. After two bad checks, the helper removes the line, and the name goes to the public door. The helper also removes the line when it stops, and `mush uninstall` removes it.

**Why the hosts file and not the names of section 10.1.** A browser with its own secure DNS can ignore a DNS rule, but Chrome, Edge and Firefox read the hosts file also with secure DNS forced on (test on Windows, 2026-12-23). The hosts file changes one exact name, so the other names of the domain stay public.

**The hosts file.** mush changes only the line that ends with `# mush: the portal of this computer`. All other bytes stay. If a different line has the name, mush changes nothing and writes a warning.

**The name gives no right.** The passkey and the checks of each target machine stay the same. The passkey domain is the same on both paths, so one passkey is for both.

Tests that passed: in a Debian container with systemd, the public site came back 5.9 s after a stop of mushd, and the local portal 2.9 s after the start. A killed mushd, a certificate for a wrong name, a tag that the machine does not have, a stop of the helper and `mush uninstall` gave the correct hosts file. On Windows, with the real hosts file, the line went away 9.8 s after a stop of mushd and came back 2.6 s after the start. Chrome and Edge were open all the time. They changed from the public site to the local portal in 0.3 s, a WebSocket started, and after the stop they changed to the public site in 0.3 s.

**Limit:** after mushd came back, the open browsers stayed on the public site for more than 40 s (the test then stopped). The probable cause is that a browser keeps its open connection to the public door. A restart of mushd that takes only some seconds does not remove the line, so it does not cause this.

Open: the time until an open browser goes back to the local portal, the helper as a Windows service, a Windows computer with IPv6 (the hosts file has only an IPv4 address, and the public name can also have an IPv6 address), a real passkey on both paths, and macOS. On macOS, `mushd` has no administrator rights, and the system can refuse port 443 on one address. Then the name stays public.

## 11. What Drover taught us

| Drover experience | Rule in mush |
|---|---|
| The leader, register, failover and fencing needed more than 15 ADRs | No leader. The shared data merges without one. |
| `drover cp` sent scripts and failed on Windows (ADR 090, doc 46) | Typed operations in Rust, on all systems, from the first version |
| Admin rights came late and differ on each system (ADR 012, 081, 108) | One helper model on Linux, macOS and Windows, from the first version |
| A grant needed a clock and a file of used numbers (ADR 081) | A random number from the helper |
| The shell ran as the account `drover`, not as the owner's user | Sessions run as a real user |
| A header limit of 4096 bytes broke long commands (doc 46, item 6) | One limit for each message type, in one shared file, with tests |
| The first update on the Mac failed on an exec bit (ADR 108) | CI does a real install, update and rollback on each system |
| An update of the leader lost data (ADR 042) | No machine is special, so the order does not matter for data |
| Cloudflare Access, tunnels and DNS were many manual steps (ADR 032) | Zero cloud setup |
| Signed releases with a trial and a rollback worked well (ADR 024, 035) | Keep the idea |
| iroh by key, with no open port, worked well (ADR 005, 008) | Keep the idea |
| The agent used 80 to 100 MB after load, because of malloc arenas (doc 43) | musl builds, few threads, and a memory check in CI |

Drover pins iroh 1.4.1. mush starts with 1.7.0, the current version. mush copies ideas and some tested code from Drover, for example the pseudo console on Windows. It does not depend on a Drover crate.

## 12. Repository

```
mush/
  crates/
    mush-core      statements, roster rules, capabilities. No I/O. Builds for wasm.
    mush-net       all iroh code: endpoint, join, sync, streams
    mush-ops       typed operations: shell, exec, files, power, facts
    mush-platform  the code for each system. The only crate with unsafe code.
    mush           the binary: CLI, mushd, helper, portal server
  web/             the portal (React, TypeScript)
  install/         install.sh, install.ps1, first-boot files
  docs/
```

`mush-core` is the most important part to test. Property tests must prove that each order of statements gives the same roster.

**The repository must be public, or the release files must be on a public host.** `curl` cannot download a release file from a private GitHub repository without a token.

**The name.** The crate name `mush` on crates.io belongs to another project. `mushd` is free. Debian had an old mail program with the name `mush`, so a Debian package could need a different name. The GitHub name `nquandt/mush` is free (checked 2026-12-19).

### License

The owner decided on 2026-12-19: the repository is public. Other people can use and fork mush, but they cannot make money from it.

| License | Own use at home | A company uses it on its own machines | Fork and share | Sell it or sell a service with it |
|---|---|---|---|---|
| **PolyForm Noncommercial 1.0.0** (selected) | Yes | No, only with permission of the owner | Yes, for noncommercial purposes | No |
| **Apache-2.0 with Commons Clause** | Yes | Yes | Yes | No. This includes paid hosting and paid support. |
| **PolyForm Shield 1.0.0** | Yes | Yes | Yes | Yes, if the product does not compete with mush |
| **AGPL-3.0** | Yes | Yes | Yes, with the source code | Yes |

Start with PolyForm Noncommercial. It is the closest to the decision, and it is easy to give more rights later. Rights that a person already has for an old version cannot be taken back.

Effects of this choice:

- mush is "source available" and not "open source", because an open source license must permit commercial use. Do not use the words "open source".
- Free programs for open source projects can refuse mush. For example, SignPath gives free Windows code signatures only to projects with an OSI license.
- The owner keeps all rights and can sell a commercial license. For this, each contributor must agree that the owner can license the contribution again. Add a short contributor agreement before the first outside pull request.
- `cargo deny` must check that each dependency permits this use.

This is not legal advice. The license text decides, not this table.

## 13. Build order

| Step | Content | It is complete when |
|---|---|---|
| 0. Spikes | Items 1 to 5 below. Do item 1 first. | Each has a written result |
| 1. Trust and sync | `mush init`, `invite`, `join`, `ls`, `rm`, `device`, `recover`, the meeting record | Five real machines show one roster after random restarts, network breaks and new addresses. A new laptop with only the 24 words finds the mesh. A removed device cannot connect, also with an old invite. A simulation of 1,000 nodes meets the numbers in section 5.2. |
| 2. Control | The helper, `shell`, `exec`, `cp`, `reboot`, as user and root | The same test set passes on Linux, macOS and Windows |
| 3. Install and update | The scripts, the services, the updater, USB | A bad release goes back by itself on each system |
| 4. Portal | `mush ui`, from the canvas | You do not need the CLI for a normal day |
| 5. Names | Level 1 of section 10.1: names, service policy, then HTTPS | A browser on one machine opens `https://nas.home.internal` on another, on all three systems |
| 6. More | `forward`, `wake`, the service socket, the mailbox, the private relay guide | Each one separately |
| 7. Portal in each mushd | Section 9.1: the pages in mushd, `passkey.add`, the session grant, orders that each target checks, the guides for each door | Two machines serve mush.femur.dev. One stops, and the portal still works. A removed passkey cannot act. |

**Step 1 is made, but it is not complete (2026-12-20).** These parts work with Windows and Linux programs on one computer, on the public relays and records:

- `init`, `invite`, `join`, `ls`, `name`, `confirm`, `rm` and `device`. A command takes about 1 s.
- `recover` with only the 24 words. It took 25 s. It removed the two old control devices, and the machines then refused the old laptop.
- LAN only, between two Linux programs.

These parts are open:

- Five real machines, two networks, a Mac and a Raspberry Pi.
- LAN only between Windows and Linux. The test between Windows and WSL failed. The WSL network and the Windows firewall are the probable causes, but no test confirms this. Step 3 adds the firewall rule.
- The return of the full relay list after a failure of the home relay.
- The DHT lookup of each machine key, and the neighbor on another network.
- `mush export` and tags.

**Step 2 works (2026-12-20).** These tests passed, through the public relays:

- Unit and network tests on Windows and Linux: the handshake, the rights, a changed byte, a request for a different machine, files, ports, and the ticket.
- On a Linux node, a Windows node, WSL and this PC: `exec` with exit codes, `shell` with input, `cp` of a 3 MB file in about 1 s with the same hash, `cp -r`, `exec --all`, `forward` to a web page, and `--root` refused where mush has no administrator rights.
- In WSL, a root helper behind a Unix socket and `mushd` as a normal user: the default account, `--root` and `--user nobody` each got the correct account. The helper used 10 MB, `mushd` 21 MB.

- On the Mac (macOS 26, arm64): all unit and network tests, `exec`, `cp` in the two directions, `exec --all`, and `--root` refused for a normal account.

Open in step 2: a session for a signed-in Windows user, and a direct copy between two machines.

**The install of step 3 works (2026-12-20).** `mush install <invite>` and `mush uninstall` passed on one node of each system. Each test removed all of its files after the test.

| | Linux (Debian 13, systemd) | macOS 26 (launchd) | Windows (services) |
|---|---|---|---|
| Account of `mushd` | `mush`, a system account | `_mush`, UID 499 | `NT AUTHORITY\LocalService` |
| Default account | `--user drover` | none (`--no-user`) | none: the installer was SYSTEM |
| Tested sessions | default, `--root`, `--user nobody`, `cp` | default, `--root`, `--user _drover`, `cp` | `--root` (SYSTEM), `--user drover` (S4U), `cp`, exit code |
| Memory: helper, `mushd` | 10 MB, 23 MB | 10 MB, 25 MB | 25 MB, 29 MB (working set) |
| Services after a restart | Good | Good | Good |

Faults that the tests found and that are now repaired:

- launchd did not start `mushd` (EX_CONFIG) because `_mush` cannot make its log file. The installer now makes the file.
- `uninstall` left `/run/mush`, and on Windows the program file. Windows now removes the file at the next restart.
- macOS refused the removal of the account `_mush` to the Drover agent (error -14120), probably because of a privacy rule. `uninstall` now gives a warning and continues. A new install uses the account again.

Release 0.1.0 is on GitHub (2026-12-20), for linux-x86_64, macos-aarch64 and windows-x86_64. The downloads work without a login, and `mush release approve 0.1.0` checked the manifest from GitHub.

**The updater works on the cluster (2026-12-20).** Seven machines (four Linux, one Mac, two Windows) went from 0.1.0 to 0.1.1, and then to 0.1.2, with no help and no rollback. Each step took about 5 minutes for all machines. The tests found these faults, which are now repaired:

- Two test daemons with no helper stayed on the old version and stopped the rollout for all later machines for 10 minutes. Now a `mushd` with no helper sets `manual` in its presence record, and the others skip it.
- On the Mac, `mushd` started before the helper made the folder of the service socket, so the socket was missing. Now `mushd` tries again: each 5 s for one minute, then each 60 s.

CI also builds `mush-linux-arm` (armv7, static, musl) with `cross`, for a Raspberry Pi 2 or later. It is not in a signed release yet.

Open in step 3: a bad release on purpose, USB, tests on real aarch64 Linux and macos-x86_64 machines, and a Windows helper below the 25 MB budget.

Step 4, the local portal, works (2026-12-20). `mush ui` serves the pages from `web/` (React, TypeScript, Vite) and the API in [portal-api.md](portal-api.md) on 127.0.0.1. The pages are inside the program. A test on the mesh s2 passed: the list of machines with the path, `exec` on Linux and Windows, all file calls with a 3 MB file and a copy from Linux to Windows (same hash), a shell for the default account and for root on Linux and in PowerShell on Windows, the change of the window size, rename, tags, confirm, invite, and close invites. Requests without the token, with a wrong `Host` or with a wrong `Origin` get 401 or 403.

**Remote mode (2026-12-20).** `mush ui --host <name> --access-team <team> --access-aud <aud>` serves the portal behind a Cloudflare Tunnel with Cloudflare Access. Each request needs a valid Access login token (RS256, the keys of the team, `aud`, `iss`, and the time). The pages also need it. The owner uses `mush.femur.dev` for their own mesh; each other owner makes their own tunnel. A test through the tunnel passed: the list of machines and a shell on Linux. [portal-api.md](portal-api.md) gives the setup.

**Changes on 2026-12-21:**

- **Files and Transfer.** Files is now one explorer for one machine, with upload by drag from the computer. The new page Transfer has two explorers, arrows and drag between them, and a queue that copies one file at a time. Each side can use a different account. Folders are not copied yet.
- **A faster list of machines.** The page asks `?quick=1` first ([portal-api.md](portal-api.md)). Machines with an open connection and machines with no news for 10 minutes show their state at once. Only the others show "Checking".
- **Facts.** Each machine sends its hardware and system to the mesh ([facts.md](facts.md)). The list has the column Hardware, and the detail has the section Hardware. `mush facts` shows the same in the CLI.

Open in step 4: the activity log, a change of the rights of a control device, results of `exec` that arrive one machine at a time, a copy of a folder, and the browser portal for a phone.

**Step 5 works between Windows and Linux (2026-12-20).** The settings and commands:

- `mush set names s2.internal` sets the name ending. `mush set allow.<label> "<from> <to> <ports>"` adds a rule; `from` and `to` are `*`, `tag:x` or a machine name. `mush names` shows the names, the local addresses and the open ports.
- Each machine gets a local address in `127.64.0.0/10` from the hash of its key. `mushd` listens there on the allowed ports and sends each TCP connection over `mush/fwd/1`. The other machine checks the policy again.
- `mushd` answers DNS for the name ending on `127.63.255.53:53`. The helper sets the system: an NRPT rule on Windows, `/etc/resolver/<ending>` and `lo0` aliases on macOS, and a dummy link `mush0` with the routing domain `~<ending>` in systemd-resolved on Linux. The systemd unit gives `mushd` `CAP_NET_BIND_SERVICE`.
- `mush ca init` makes the mesh CA with a name constraint for the ending. Its key stays on the control device. Each machine makes a P-256 TLS key and gives the public part in its presence record. `mush ca sign` signs a CA certificate for each machine that is valid only for its own name. The machine makes its own 7-day server certificate each day. `mush set https.<machine> <port>` makes that machine end HTTPS on port 443 and send the requests to the local port. `mush ca trust` installs the CA in the trust store of a computer after a question; `mush ca show` prints it.

Tests that passed:

- win1 (Windows) opened a web page on lin1 (Linux) by its local address in 7 ms. After a change of the rule, win1 got no connection, and after the change back it got the page again.
- `nslookup lin1.s2.internal 127.63.255.53` gave the address. An unknown machine got NXDOMAIN, and a name outside the ending got REFUSED. On Linux, systemd-resolved sent only the ending to `mushd`, and other names still worked.
- HTTPS from win1 to `lin1.s2.internal` with only the mesh CA as root: TLS 1.3 and the page. The name `win1.s2.internal` at the same address was refused. A unit test with rustls showed that a machine key cannot make a certificate for a different machine, and that the CA key cannot make one outside the ending.
- In a Debian container, `update-ca-certificates` with the mesh CA made the chain of lin1 valid for its name only.

Open in step 5: the NRPT rule on a Windows machine with the real helper (the Drover test account has no administrator rights), the macOS part (the Mac was off), a test in a real browser, a check of the name constraints in Chrome, Edge, Firefox and Safari, the public CA with DNS-01, and Linux without systemd-resolved.

**Step 6: `forward` and `wake` work (2026-12-20).** `forward` came with step 2. For `wake`, each machine gives the MAC and the IPv4 network of each private card in its presence record. `mush wake nas` selects a machine with recent news on the same network, and its helper sends the magic packet to the broadcast address of that network and to 255.255.255.255, on ports 9 and 7. A test passed: win1 sent the packet for lin1 over the WSL network, and lin1 got 102 correct bytes. Open: a real sleeping machine on the LAN of the cluster.

**Step 6: own relays work (2026-12-20).** `mush set relay.<label> "<url> <token>"` adds a relay, and `mush set relay.public off` stops the public relays. Each machine changes its relays when the setting arrives, with no restart. [relay.md](relay.md) is the guide. A test with `iroh-relay` 1.7.0 and `shared_token` access in WSL passed:

- With a wrong token, the relay refused win1 and lin1 ("not authorized").
- With the correct token, the relay accepted win1, lin1 and the control device.
- After `relay.public off`, win1 removed the n0 relays. After `relay.public on`, it used them again.
- A fault that the test found and that is now repaired: a new token was used only after about 35 s. Now the machine closes the connection with the old token at once.

**Step 6: the service socket works (2026-12-20).** A rule item `svc:<name>` permits a service, and a service stream uses `mush/fwd/1` with port 0 and the name. Tests that passed:

- A network test: no rule refuses the stream, the rule opens it, a different name is refused, only one program can offer a name, and after the end of the offer nothing answers.
- Live: lin1 (Linux socket, mode 0660) offered `echo.test`. win1 (named pipe) read the roster, and `mush service open lin1 echo.test` got the answer of lin1 in 0.08 s. An unknown service got the policy error, and an unknown machine got its error.
- A fault that the test found and that is now repaired: a named pipe cannot close one direction, so the stream did not end. Now `mushd` closes the connection when the other side ends.

The optional mailbox is done ([mailbox.md](mailbox.md)): encrypted statements in an S3 bucket, tested with a local RustFS. Open in step 6: wake with a real sleeping machine.

**Step 7 works on one computer (2026-12-20).** Each mushd serves the portal, and a browser signs in with a passkey. Tests on win1 (Windows) and lin1 (WSL), with a test authenticator in Chrome that makes real P-256 WebAuthn signatures:

- **Add this browser** made a passkey and a request. `mush passkey approve` on a control device showed the same check code as the page.
- One tap gave a session. A shell, the file list and `exec` then needed no tap. A root shell asked for a new tap with user verification, and ran as root.
- The session stayed good after a restart of the mushd that served it, because mushd keeps no state for a browser.
- A test door in front of win1 and lin1: after the stop of win1, the same session continued through lin1 with no new sign-in.
- After `mush passkey rm`, the next request went back to the sign-in screen.
- Faults that the tests found and that are now repaired: the page accepted a browser name that the roster refuses, the page hid the root shell because a session never has `root`, and a mushd could not open a session to its own machine (iroh refuses a dial to its own endpoint; a temporary endpoint now does it).

Open in step 7: a real passkey on a phone and on a laptop at mush.femur.dev, with `cloudflared` on two machines, and the cluster machines on the new version.

### Next steps (decided 2026-12-21)

mush is a personal inventory of compute devices, and a way to reach and manage each of them. Install mush on a new computer, and you can manage it from anywhere. The order:

1. **Facts.** Done in 0.1.3 ([facts.md](facts.md)).
2. **Builds and capabilities.** Done in 0.1.3 (section 3, and [facts.md](facts.md#capabilities)). Cargo features divide one code base into two builds. **mush-lite** has join, roster, presence, facts, the worker, power and the updater. **mush-full** adds the portal, passkeys, the Access check, the mesh CA and names, the mailbox and `forward`. Each machine puts a short list of its capabilities in its presence record, for example `facts`, `worker` or `portal`. The portal and the CLI then show only the actions that a machine supports, and do not compare version numbers.
3. **`mush install <package> --tag ...`** installs other software through the package manager of each system: winget, apt or brew. Later the portal of mush-full can be such a package.
4. **Proof of membership.** A device carries its own signed chain, and each machine keeps the removal list and the root key. Then a small device does not need the full roster.
5. **mush-leaf.** Separate firmware for an ESP32-S3 with PSRAM or an RP2350. It shares the wire formats and the signed records of `mush-core`. It joins, sends its facts, and does rescue work for a computer beside it: wake, a power or reset relay, and a serial console. The portal flashes it through WebSerial.
6. **Small apps on the leaf**, as WebAssembly.

Drover stays as it is for now. Later it does only the work on the machines, and mush manages the machines.

Do step 3 before you install mush on all machines. After that, each change can arrive as an update.

Spikes for step 0:

1. The meeting record in the n0 DNS service and in the DHT: size, rate limits, and two machines that write at the same time. **Done:** it works, and the keys now have numbers ([result](spikes/01-meeting-record.md)). Open: how long the services keep a record.
2. iroh 1.7.0 on a Raspberry Pi, a Mac, Windows and Linux: direct, relay only, and LAN only with no internet. **Partly done** on one computer with Windows and Linux ([result](spikes/02-dial.md)). Open: two networks, a Mac, a Raspberry Pi, and the firewall rule.
3. Windows: a session for a user with no password, from a SYSTEM service.
4. macOS: what a root daemon can read with and without Full Disk Access.
5. A browser that dials `mushd` with iroh 1.7.0 as WebAssembly. **Done** in Edge ([result](spikes/05-browser.md)). Open: a phone, Safari and Firefox.
6. A virtual network in iroh datagrams. **Partly done** on Linux ([result](spikes/06-overlay.md)). Open: Windows, a Mac, a real network and Samba.
7. Before step 5: the resolver setting, local addresses and CA name constraints on each system. **Partly done:** Windows and Linux work (see step 5). Open: macOS and the browsers.

## 14. Decisions for the owner

| # | Question | Recommendation |
|---|---|---|
| 1 | Does the default need a cloud account? | **Decided:** no leader and no cloud account. The mailbox is optional. |
| 2 | How do you own the mesh? | A root key on paper, and one key for each device |
| 3 | Does a new machine wait for approval? | **Decided:** no. It joins immediately and shows as "new". |
| 4 | Where does the portal run? | **Decided:** on your laptop first. The phone browser comes later. |
| 5 | Who approves an update? | You, one time for each version. `auto` is an option. |
| 6 | Is the repository public? | **Decided:** public, and nobody else can make money from it. A company needs permission, also for its own machines. The license is PolyForm Noncommercial 1.0.0. |
| 7 | Does mush give private names and HTTPS? | **Decided:** yes, off by default, with TCP only. It supports `.internal` with a mesh CA, and an owned domain with a public CA. |
| 8 | Does mush lock, erase or find a lost device? | **Decided:** no. `mush rm` blocks it from the mesh. |
| 9 | Does mush get a managed mode? | **Decided:** no. Direct mode only, and each full machine can serve the portal. |

## 15. Sources and confidence

Checked on 2026-12-19:

- iroh 1.7.0 (2026-12-10) is the latest release: [iroh releases](https://github.com/n0-computer/iroh/releases).
- Limits of the public relays, endpoint hooks, mDNS, DHT and the browser: [iroh documentation](https://docs.iroh.computer/llms-full.txt).
- The R2 free tier: [R2 pricing](https://developers.cloudflare.com/r2/pricing/). Conditional writes: [R2 conditional operations](https://developers.cloudflare.com/r2/api/s3/conditional-operations/).
- The Durable Object free tier: [Durable Objects pricing](https://developers.cloudflare.com/durable-objects/platform/pricing/).
- The idea of signed membership that the server cannot change: [Tailnet Lock white paper](https://tailscale.com/docs/concepts/tailnet-lock-whitepaper).
- Drover facts: the ADRs and documents in `nquandt/drover` at commit `45c349e`.

- The name endings: [ICANN resolution on .internal](https://www.icann.org/en/board-activities-and-meetings/materials/approved-resolutions-special-meeting-of-the-icann-board-29-07-2024-en) and [RFC 8375](https://www.rfc-editor.org/rfc/rfc8375.txt).
- Cloudflare certificates: [Origin CA](https://developers.cloudflare.com/ssl/origin-configuration/origin-ca/). The statement about the private key of Universal SSL is general knowledge.
- Certificate life and limits: [45-day certificates](https://letsencrypt.org/2025/12/02/from-90-to-45), [rate limits](https://letsencrypt.org/docs/rate-limits/).
- DNS-PERSIST-01: [the method](https://letsencrypt.org/2026/02/18/dns-persist-01.html). Its status comes from a secondary source: [CertGuard](https://www.certguard.app/blog/dns-persist-01).
- Discovery by key: [address lookup](https://docs.iroh.computer/concepts/discovery), [DNS](https://docs.iroh.computer/connecting/dns-discovery), [DHT](https://docs.iroh.computer/connecting/dht-discovery).
- Licenses: [PolyForm Noncommercial](https://polyformproject.org/licenses/noncommercial/1.0.0), [PolyForm Shield](https://polyformproject.org/licenses/shield/1.0.0), [Commons Clause](https://commonsclause.com/), [SignPath conditions](https://signpath.org/terms.html).
- The DNS-01 check and wildcards: [Let's Encrypt challenge types](https://letsencrypt.org/docs/challenge-types/).

From general knowledge, not checked in this work: the resolver methods and CA behavior in section 10.1, the Secure Enclave limit, the macOS access rules, the Windows session limits, the USB start rules, cloud-init on Raspberry Pi OS, and the feature comparison with other tools. The spikes check the items that can change the design.
