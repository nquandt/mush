#!/bin/sh
# Installs mush on Linux or macOS, and adds this computer to a mesh.
#
#   curl -fsSL https://github.com/nquandt/mush/releases/latest/download/install.sh | sudo sh -s -- <invite> [--lite] [--name NAME] [--user USER]
#
# --lite installs mush-lite: no portal, no private names and no mailbox. The other arguments go to `mush install`. Without an invite, the script only installs the program.
set -eu

URL=${MUSH_URL:-https://github.com/nquandt/mush/releases}

# GitHub keeps each version under the tag v<version>. Other sites use <url>/<version>/<file>.
at() {
    case $URL in
        https://github.com/*) if [ "$1" = latest ]; then echo "$URL/latest/download/latest"; else echo "$URL/download/v$1/$2"; fi ;;
        *) if [ "$1" = latest ]; then echo "$URL/latest"; else echo "$URL/$1/$2"; fi ;;
    esac
}

fail() { echo "mush: $*" >&2; exit 1; }

build=""
for a do
    shift
    if [ "$a" = --lite ]; then build="lite-"; else set -- "$@" "$a"; fi
done

case $(uname -s) in
    Linux) os=linux ;;
    Darwin) os=macos ;;
    *) fail "this system is not supported: $(uname -s)" ;;
esac
case $(uname -m) in
    x86_64 | amd64) arch=x86_64 ;;
    aarch64 | arm64) arch=aarch64 ;;
    armv7l | armv6l) arch=arm ;;
    *) fail "this CPU is not supported: $(uname -m)" ;;
esac

if command -v curl >/dev/null 2>&1; then
    get() { curl -fsSL --proto '=https' -o "$2" "$1"; }
elif command -v wget >/dev/null 2>&1; then
    get() { wget -q -O "$2" "$1"; }
else
    fail "install curl or wget"
fi

tmp=$(mktemp -d)
trap 'rm -f "$tmp/mush" "$tmp/latest" "$tmp/SHA256SUMS"; rmdir "$tmp"' EXIT

get "$(at latest)" "$tmp/latest" || fail "cannot reach $URL"
version=$(tr -d ' \r\n' <"$tmp/latest")
file="mush-$build$os-$arch"
echo "mush ${build}$version for $os $arch"
get "$(at "$version" "$file")" "$tmp/mush" || fail "no file $file in release $version"
get "$(at "$version" SHA256SUMS)" "$tmp/SHA256SUMS"

want=$(awk -v f="$file" '$2 == f || $2 == "*" f { print $1 }' "$tmp/SHA256SUMS")
if command -v sha256sum >/dev/null 2>&1; then
    have=$(sha256sum "$tmp/mush" | awk '{ print $1 }')
else
    have=$(shasum -a 256 "$tmp/mush" | awk '{ print $1 }')
fi
[ -n "$want" ] && [ "$want" = "$have" ] || fail "the download is damaged"
chmod 755 "$tmp/mush"

if [ $# -eq 0 ]; then
    echo "No invite: the program is in $tmp/mush only."
    echo "Run again with an invite: sh -s -- <invite>"
    exit 0
fi

if [ "$(id -u)" -eq 0 ]; then
    "$tmp/mush" install "$@"
else
    # sudo sets SUDO_USER: it becomes the default account of sessions.
    sudo "$tmp/mush" install "$@"
fi
