# Spike 6: a virtual network in iroh datagrams

Date: 2026-12-25. Code: `spikes/overlay`. Crates: `iroh` 1.7.0, `tun-rs` 2.8.

**Limits of this test.** It used two isolated networks on one Linux computer (Ubuntu in WSL 2). The program compiles on Windows, but it did not run there. A real network, a Mac, the relay and Samba are not tested.

## Answer

Yes. Two machines exchange normal IPv6 packets through iroh, and each program sees a normal network. The other machine can use each port, also 445. But a stream such as `mush forward` is up to about 3 times faster on a fast network.

## Speed

Each value is one run of about 4 seconds, so small differences have no meaning.

| Network | TCP, no overlay | One iroh stream | TCP through the overlay |
|---|---|---|---|
| No delay | 3150 MB/s | 192 MB/s | 57 MB/s |
| 1 ms each direction, packet size 1280 | 1280 MB/s | 157 MB/s | 52 MB/s |
| 10 ms each direction | 137 MB/s | 56 MB/s | 65 MB/s |
| 10 ms each direction, 0.5% loss | 16 MB/s | 5 MB/s | 4 MB/s |

The row with loss changes much between runs: TCP with no overlay gave 4 to 16 MB/s.

| Small request, middle value | No overlay | Overlay | Overlay during a copy |
|---|---|---|---|
| No delay | 0.1 ms | 0.8 ms | 9 ms |
| 10 ms each direction | 20.2 ms | 20.8 ms | 23 ms |

The program used about 22 MB of memory. A gigabit network carries about 118 MB/s, so on such a network the overlay is the limit, not the cable. This program sends one packet at a time. Larger groups of packets (offload) are the first thing to try for more speed.

## What the test shows for a design

- **The address comes from the key.** `fd`, 40 bits from the mesh and 64 bits from the machine key make a private IPv6 address. No list of used addresses is necessary.
- **The receiver checks the sender.** A packet must have the address of the machine that sent it. One machine sent 100 packets with a wrong address, and the other machine refused all 100.
- **Packets need a split.** IPv6 needs packets of 1280 bytes. At the start of a connection, or on a network with small packets, one iroh datagram holds only 1162 bytes. The program then sends a packet in two parts.
- **No tunnel in the tunnel.** iroh must not use the overlay address as a path. This program listens on IPv4 only and drops its own iroh packets, so the test did not cause this fault. The design must handle it.
- **The adapter needs root or an administrator.** On Windows it also needs the Wintun driver.

## Run it

`spikes/overlay/run.sh` needs no root. It makes the networks in a user namespace, and they stop with the script.

```sh
cd spikes/overlay
cargo build --release
./run.sh target/release/overlay 10ms 0.5%
```
