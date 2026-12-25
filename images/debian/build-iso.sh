#!/usr/bin/env bash
# build-iso.sh - make a Debian 13 install ISO that also installs mush.
# It writes a file only. It does not touch a disk. Write the ISO to a USB drive with Rufus.
# It is based on images/debian/build-iso.sh of Drover.
#
# WARNING: The ISO erases the internal disk of the computer that boots it.
# WARNING: With --invite, the ISO contains the invite. Run "mush close-invites" if you lose it.
set -euo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
MIRROR=https://cdimage.debian.org/debian-cd/current/amd64/iso-cd
RELEASES=https://github.com/nquandt/mush/releases/download

usage() {
    cat <<'USAGE'
Usage: build-iso.sh --version VERSION [options]

  --version VERSION  The mush release to put on the ISO, for example 0.1.3.
  --hostname NAME    The name of the computer. Default: auto = <maker>-<serial number>,
                     or node-<8 characters> when there is no good serial number.
  --user NAME        The login user, with sudo. Default: owner
  --invite FILE      A file with an invite. The install then needs no person: it starts
                     after 5 s, asks nothing, and the first boot joins the mesh.
                     Without it, log in and run: sudo mush-setup
  --ask-password     With --invite: the installer waits for a key and asks for a password.
                     Default with --invite: no password login. Use "mush shell".
  --out FILE         Output file. Default: ./mush-debian.iso
  --cache DIR        Download folder. Default: ~/.cache/mush-iso

Tools: xorriso cpio gzip curl sha256sum
USAGE
}
log() { printf '==> %s\n' "$*"; }
die() { printf 'ERROR: %s\n' "$*" >&2; exit 1; }

VERSION="" NAME=auto LOGIN=owner INVITE="" ASK="" OUT=./mush-debian.iso CACHE="$HOME/.cache/mush-iso"
while [ "$#" -gt 0 ]; do
    case "$1" in
    -h | --help) usage; exit 0 ;;
    --ask-password) ASK=1; shift; continue ;;
    esac
    [ "$#" -ge 2 ] || die "Option $1 needs a value, or it is unknown."
    case "$1" in
    --version) VERSION="$2" ;;
    --hostname) NAME="$2" ;;
    --user) LOGIN="$2" ;;
    --invite) INVITE="$2" ;;
    --out) OUT="$2" ;;
    --cache) CACHE="$2" ;;
    *) usage >&2; die "Unknown option: $1" ;;
    esac
    shift 2
done

for tool in xorriso cpio gzip curl sha256sum; do
    command -v "$tool" >/dev/null || die "Missing tool: $tool"
done
[[ "$VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || die "Give --version, for example 0.1.3."
[[ "$NAME" =~ ^[a-z0-9]([a-z0-9-]{0,56}[a-z0-9])?$ ]] || die "A wrong --hostname: use a-z, 0-9 and -."
[[ "$LOGIN" =~ ^[a-z][a-z0-9-]{0,30}$ ]] || die "A wrong --user: use a-z, 0-9 and -."
[ ! -e "$OUT" ] || die "The output file exists: $OUT"
TOKEN=""
if [ -n "$INVITE" ]; then
    # The file can have the full output of "mush invite".
    [[ "$(cat "$INVITE")" =~ mush1_[A-Za-z0-9_-]+ ]] || die "No invite in $INVITE."
    TOKEN="${BASH_REMATCH[0]}"
else
    ASK=1
fi
# No person: start after 5 s, and lock the password ("!" is not a valid hash).
if [ -n "$ASK" ]; then
    WAIT=-1 BIOS_WAIT=0 PASSWORD="# The installer asks for the password."
else
    WAIT=5 BIOS_WAIT=50 PASSWORD="d-i passwd/user-password-crypted password !"
fi

mkdir -p "$CACHE/$VERSION"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
fetch() { curl -fL -sS --proto '=https' --tlsv1.2 -o "$2.part" "$1" && mv "$2.part" "$2"; }
# check FILE SUMS: compare the SHA-256 of FILE with the line in SUMS.
check() {
    local want
    want="$(awk -v n="$(basename "$1")" '$2 == n || $2 == "*" n { print $1 }' "$2")"
    [ -n "$want" ] && [ "$want" = "$(sha256sum "$1" | awk '{ print $1 }')" ]
}

fetch "$MIRROR/SHA256SUMS" "$CACHE/SHA256SUMS"
iso="$(sed -n -E 's/^[0-9a-f]{64}  (debian-13\.[0-9.]+-amd64-netinst\.iso)$/\1/p' "$CACHE/SHA256SUMS" | head -1)"
[ -n "$iso" ] || die "No Debian 13 netinst ISO in SHA256SUMS."
[ -s "$CACHE/$iso" ] || { log "Downloading $iso (about 700 MB)"; fetch "$MIRROR/$iso" "$CACHE/$iso"; }
check "$CACHE/$iso" "$CACHE/SHA256SUMS" || die "The SHA-256 is wrong. Delete $CACHE/$iso and try again."
log "The SHA-256 of $iso is correct"

bin="$CACHE/$VERSION/mush-linux-x86_64"
fetch "$RELEASES/v$VERSION/SHA256SUMS" "$CACHE/$VERSION/SHA256SUMS"
[ -s "$bin" ] || fetch "$RELEASES/v$VERSION/mush-linux-x86_64" "$bin"
check "$bin" "$CACHE/$VERSION/SHA256SUMS" || die "The SHA-256 is wrong. Delete $bin and try again."
log "The SHA-256 of mush $VERSION is correct"

# The folder /mush of the ISO.
mkdir "$WORK/mush"
cp "$bin" "$WORK/mush/mush"
cp "$HERE/mush-setup" "$HERE/mush-firstboot.service" "$WORK/mush/"
echo "MUSH_USER=$LOGIN" >"$WORK/mush/setup.conf"
# With "auto", the installer uses the name debian, and mush-name changes it at the end.
[ "$NAME" != auto ] || { cp "$HERE/mush-name" "$WORK/mush/"; NAME=debian; }
if [ -n "$TOKEN" ]; then
    printf '%s\n' "$TOKEN" >"$WORK/mush/invite"
    printf 'mush: the join is not complete. It tries again each 30 s. Check the network cable.\nWhen the invite is too old, make a new USB drive.\n\n' >"$WORK/mush/mush.issue"
else
    printf 'mush: this computer is not in a mesh. Log in and run: sudo mush-setup\n\n' >"$WORK/mush/mush.issue"
fi

# The preseed goes at the end of the installer initrd. The kernel reads both archives.
xorriso -osirrox on -indev "$CACHE/$iso" -extract /install.amd/initrd.gz "$WORK/initrd.orig.gz" 2>/dev/null ||
    die "The ISO has no /install.amd/initrd.gz."
sed -e "s/@HOSTNAME@/$NAME/g" -e "s/@USER@/$LOGIN/g" -e "s|^@PASSWORD@\$|$PASSWORD|" "$HERE/preseed.cfg" >"$WORK/preseed.cfg"
# No Wi-Fi in the installer, so it never asks for a wireless network. All Wi-Fi drivers need
# cfg80211. The installed system does not get this file.
mkdir -p "$WORK/etc/modprobe.d"
echo "install cfg80211 /bin/false" >"$WORK/etc/modprobe.d/mush-no-wifi.conf"
(
    cd "$WORK"
    { gzip -dc initrd.orig.gz; printf '%s\n' preseed.cfg etc/modprobe.d/mush-no-wifi.conf | cpio -H newc -o --quiet; } | gzip -9 >initrd.new.gz
)

# UEFI (GRUB) and legacy BIOS (isolinux). With --invite, the install starts after 5 s.
cat >"$WORK/grub.cfg" <<GRUB
set timeout=$WAIT
set default=0
menuentry "Install Debian and mush: ERASE the internal disk" {
    linux /install.amd/vmlinuz auto=true priority=high file=/preseed.cfg vga=788 --- quiet
    initrd /install.amd/initrd.gz
}
menuentry "Power off" {
    halt
}
GRUB
cat >"$WORK/isolinux.cfg" <<ISOLINUX
default mush
prompt 1
timeout $BIOS_WAIT
say Press Enter to install Debian and mush. This ERASES the internal disk.
label mush
    kernel /install.amd/vmlinuz
    append auto=true priority=high file=/preseed.cfg vga=788 initrd=/install.amd/initrd.gz --- quiet
ISOLINUX

log "Writing $OUT"
xorriso -indev "$CACHE/$iso" -outdev "$OUT" -boot_image any replay \
    -map "$WORK/initrd.new.gz" /install.amd/initrd.gz \
    -map "$WORK/grub.cfg" /boot/grub/grub.cfg \
    -map "$WORK/isolinux.cfg" /isolinux/isolinux.cfg \
    -map "$WORK/mush" /mush \
    -commit 2>"$WORK/xorriso.log" || { cat "$WORK/xorriso.log" >&2; rm -f "$OUT"; die "xorriso failed."; }
sha256sum "$OUT"
