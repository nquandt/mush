# Debian ISO with mush

`build-iso.sh` makes a Debian 13 install ISO that also installs mush. It is based on the node ISO of Drover.

**WARNING: The install erases the internal disk. With one internal disk, it does not ask. With two or more, it asks which disk to use, and then it erases that disk with no second question.**

## Build

Run this in PowerShell, in the root of the repository. It needs Docker.

```
docker run --rm -v "${PWD}/images/debian:/src:ro" -v "C:/repos/drovertomush/iso:/out" debian:trixie-slim sh -c "apt-get update -qq && apt-get install -y -qq --no-install-recommends xorriso cpio gzip curl ca-certificates >/dev/null && bash /src/build-iso.sh --version 0.1.3 --hostname m920q --cache /out/cache --out /out/mush-debian.iso"
```

To join the mesh at the first boot, put an invite in a file in the output folder and add `--invite /out/invite.txt`. The ISO then contains the invite. Run `mush close-invites` after the join, or if you lose the USB drive.

## Install

1. Write the ISO to a USB drive with Rufus. Select "DD Image mode".
2. Connect a network cable. Boot the USB drive in UEFI mode. Secure Boot can stay on.
3. Press Enter in the menu. Enter a password for the user (`owner`) when the installer asks.
4. The computer powers off at the end. Remove the USB drive and start the computer.
5. With an invite on the ISO, the computer joins the mesh. It tries again each 30 s. Without one, log in and run `sudo mush-setup`.

The login screen shows the state of the join and the check code.
