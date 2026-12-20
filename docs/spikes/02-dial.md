# Spike 2: dial a machine by its ID

Date: 2026-12-19. Code: `spikes/dial`. Crate: `iroh` 1.7.0, `iroh-mdns-address-lookup` 0.6.1.

**Limits of this test.** It used one computer: Windows 11, and Ubuntu in WSL 2 on the same computer. The caller had only the dial ID. The test of two different networks, a Mac and a Raspberry Pi is not done.

## Results

| Test | Result |
|---|---|
| iroh defaults: connect | 0.07 to 0.6 s, first through the relay |
| iroh defaults: move to a direct path | 0.08 to 0.09 s after the connection, in all 6 dials |
| Relay only: connect | 0.07 to 0.2 s, with a round trip of about 60 ms |
| **Relay only: speed** | **125 kB/s, the same in all measurements** |
| LAN only (mDNS, no relay, no n0 service), Windows to Windows | 0.5 to 0.7 s |
| LAN only, Windows to Ubuntu | 0.04 to 2 s |
| **LAN only, Ubuntu to Windows** | **No connection in 30 s** |
| Program size | 11.1 MB on Windows, 12.8 MB on Linux |
| Idle memory on Windows | 25 to 27 MB working set, 4 to 6 MB private |

The LAN test turned off the relay and the n0 lookup in the program. The computer still had internet.

## The public relay is slow, and a copy blocks a shell

A copy of 1 GB through the public relay needs about 2.3 hours. This limit applies only when no direct path is possible.

| On the relay, during a copy | Copy speed | Small request, middle | Small request, slowest |
|---|---|---|---|
| One large stream | 125 kB/s | 3 s | 16 to 18 s |
| Pieces of 16 KiB, one at a time | 124 kB/s | 98 ms | 180 ms |

So a copy through a relay must use small pieces. The copy has the same speed, and a shell stays usable.

## The Windows firewall

Windows made two inbound "Block" rules for the test program. This is the probable cause of the failure from Ubuntu to Windows. A test with an "Allow" rule needs administrator rights, so it is not done. With the iroh defaults, the direct path worked with the same block rules.

So the Windows installer must add an inbound "Allow" rule for `mushd`.
