# Debian ISO with mush

`build-iso.sh` makes a Debian 13 install ISO that also installs mush. It is based on the node ISO of Drover.

**WARNING: The install erases the internal disk. With one internal disk, it does not ask. With an invite on the ISO, it starts by itself: do not leave the USB drive in a computer. With two or more, it asks which disk to use, and then it erases that disk with no second question.**

## Build

Run this in PowerShell, in the root of the repository. It needs Docker.

```
docker run --rm -v "${PWD}/images/debian:/src:ro" -v "C:/repos/drovertomush/iso:/out" debian:trixie-slim sh -c "apt-get update -qq && apt-get install -y -qq --no-install-recommends xorriso cpio gzip curl ca-certificates >/dev/null && bash /src/build-iso.sh --version 0.1.3 --cache /out/cache --out /out/mush-debian.iso"
```

The computer gets the name `<maker>-<serial number>`, for example `lenovo-mj0abcde`. Without a good serial number, it gets `node-<8 characters>`. To select a name, add `--hostname <name>`.

To join the mesh at the first boot, put an invite in a file in the output folder and add `--invite /out/invite.txt`. The install then needs no person:

- It starts 5 s after the boot, with no key.
- It asks nothing. The user `owner` has no password login. Use `mush shell <name>`, or `mush shell --root <name>`.
- The first boot joins the mesh.

Add `--ask-password` if you want a password. The ISO contains the invite. Run `mush close-invites` after the join, or if you lose the USB drive.

## Install

1. Write the ISO to a USB drive with Rufus. Select "DD Image mode".
2. Connect a network cable. The installer does not use Wi-Fi. Boot the USB drive in UEFI mode. Secure Boot can stay on.
3. With an invite on the ISO, wait. Without one, press Enter in the menu, and enter a password for the user (`owner`) when the installer asks.
4. The computer powers off at the end. Remove the USB drive **before** you start the computer. If not, the install can start again and erase the disk again.
5. With an invite on the ISO, the computer joins the mesh. It tries again each 30 s. Without one, log in and run `sudo mush-setup`.

The login screen shows the state of the join and the check code.
