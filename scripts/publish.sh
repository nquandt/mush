#!/bin/sh
# Signs a release and publishes it on GitHub Releases, with the tag v<VERSION>.
#
#   scripts/publish.sh VERSION DIR [--latest]
#
# DIR has the program files `mush-<os>-<cpu>[.exe]`. MUSH_RELEASE_KEY is the file of the release key.
# It needs `gh`, signed in with the right to write releases. The script never prints a key.
# Without `--latest`, the release is a pre-release: install.sh and install.ps1 do not get it.
# The updater installs a version only after the owner approves it with `mush release approve`.
set -eu
version=$1
dir=$2
latest=${3:-}
key=${MUSH_RELEASE_KEY:-$HOME/.mush-release/release.key}
repo=${MUSH_REPO:-nquandt/mush}
here=$(cd "$(dirname "$0")" && pwd)
mush=${MUSH:-mush}

"$mush" release sign --key "$key" "$version" "$dir"
(cd "$dir" && sha256sum mush-* >SHA256SUMS && printf '%s\n' "$version" >latest)
cp "$here/install.sh" "$here/install.ps1" "$dir/"

if [ "$latest" = "--latest" ]; then flag=--latest; else flag=--prerelease; fi
gh release create "v$version" --repo "$repo" --title "mush $version" $flag \
    --notes "Signed with the project key. Machines install it only after the owner approves it." \
    "$dir"/mush-* "$dir/manifest" "$dir/SHA256SUMS" "$dir/latest" "$dir/install.sh" "$dir/install.ps1"
echo "published v$version"
