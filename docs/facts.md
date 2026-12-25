# Facts: the inventory of the machines

Each machine tells the mesh what it is: its system, its CPU, its memory, its disks and how long it is up. So the roster says which machines are yours, and the facts say what each machine is. Together they are the inventory.

## What a machine sends

`mushd` collects the facts with the `sysinfo` crate when it starts, then each 15 minutes. It signs them as one record:

| Field | Example |
|---|---|
| `host` | The name that the system gives itself, for example `DESKTOP-1A2B3C4`. The name in the mesh can be different. |
| `system`, `kernel`, `arch` | `Ubuntu 24.04.1 LTS`, `6.8.0`, `x86_64` |
| `cpu`, `cores`, `threads` | `AMD Ryzen 5 3600 6-Core Processor`, 6, 12 |
| `memory`, `memory_used`, `swap`, `swap_used` | Bytes |
| `disks` | Mount point, file system, size, free space, and removable or not. At most 16 disks. The collector skips `squashfs`, `overlay`, `tmpfs` and other file systems that are not real disks. |
| `boot` | Seconds since 1970 |
| `load` | The load average of 1, 5 and 15 minutes. Windows has none, so it is zero. |
| `more` | Names and values for later versions. An old version shows them as text. |
| `number` | The time of the collection, in ms. The highest number wins. |

The record is postcard data with an Ed25519 signature of the machine key. The prefix of the signed bytes is `mush facts v1\0`. A record is at most 4 KB. If a record is too large, `sign` removes items from `more` and then disks from the end of the list.

## How the facts travel

The facts use the same path as the presence records (ARCHITECTURE.md, section 5.2), but in their own messages, because they are larger and change less often:

- `Msg::Facts(list)` carries at most 200 records, each with the seconds since the sender got it.
- `Msg::AskFacts` asks a neighbor for all records that it knows. The answer is one or more `Facts` messages.
- A new record goes to all neighbors. A neighbor passes on only records that are new to it.
- When two machines connect, each gives its own record to the other and asks for all records.

A machine sends these messages only to a neighbor whose presence record has the capability `facts` (see below). An older version does not know the messages. It would only close that one stream, but the check keeps its log clean.

Each machine keeps the records in the file `facts` in its folder. It accepts a record only from a member of the mesh, with a correct signature, and with a higher number than the record that it has. A removed machine is not shown.

## Capabilities

From 0.1.3, the presence record also has a list of what the `mushd` can do. A program ignores a name that it does not know. The list is in `mush_net::wire::caps`:

| Name | Meaning |
|---|---|
| `facts` | It sends and reads facts records. |
| `worker` | It runs shells, commands and file operations. |
| `helper` | It has a helper with admin rights: root sessions, power, wake and updates. |
| `portal` | It serves the portal. |
| `names` | Private names, the mesh CA and port forward. |

The portal shows the list as **Can do** in the detail of a machine. It disables the root shell for a machine without `helper`. A machine before 0.1.3 sends no list, and the portal then shows all actions. Later, the builds mush-lite and mush-full send different lists.

## Where you see the facts

- `mush facts` shows a table of all machines: system, CPU, memory, the free space of the system disk, the uptime, and the age of the record.
- `mush facts <machine>` shows all facts of one machine and a table of its disks.
- The portal shows the column **Hardware** ("6 cores, 32 GB") in the list of machines, and the section **Hardware** in the detail of a machine. A bar shows how full the memory and each disk are. The bar is red above 90%.
- `GET /api/machines` gives the record in the field `facts` of each machine, or `null` ([portal-api.md](portal-api.md)).

The facts come from the machine. They are correct when the machine sent them. A machine that is off shows the facts from its last record, with the age of that record.

## Limits

- The record is the opinion of the machine about itself. A machine that a stranger controls can send false facts. The signature shows only which machine sent them.
- 15 minutes is a long time for memory and load. The facts are an inventory, not a monitor.
- Later: the facts of `mush-leaf` boards.
