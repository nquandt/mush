#!/bin/bash
# Installs a program file on this computer, checks it, and removes it again. For the build
# computers of GitHub: do not run it on a computer that is a machine of a mesh.
#
#   scripts/test-install.sh PROGRAM
set -euo pipefail
[ "${CI:-}" = true ] || { echo "only for a build computer" >&2; exit 1; }
program=$(cd "$(dirname "$1")" && pwd)/$(basename "$1")
chmod +x "$program"
tmp=$(mktemp -d)
control=$tmp/control
case $(uname -s) in
    MINGW* | MSYS*)
        windows=true
        control=$(cygpath -w "$control")
        admin() { "$@"; }
        installed='/c/Program Files/mush/mush.exe'
        in_path() { powershell -NoProfile -Command "if (([Environment]::GetEnvironmentVariable('Path','Machine') -split ';') -contains \"\$env:ProgramFiles\\mush\") { exit 0 } else { exit 1 }"; }
        ;;
    *)
        windows=false
        admin() { sudo "$@"; }
        installed=/usr/local/bin/mush
        in_path() { [ -x /usr/local/bin/mush ]; }
        ;;
esac
# The mesh of this test is temporary, so its logs have no secret of a person.
logs() {
    [ $? -ne 0 ] || return 0
    echo "== logs"
    if $windows; then tail -n 40 /c/ProgramData/mush/*/log
    elif [ "$(uname -s)" = Darwin ]; then
        sudo tail -n 60 /Library/Logs/mush/helper.log /Library/Logs/mush/mushd.log
        sudo launchctl print system/dev.mush.helper | awk '/state|last exit|runs|pid/'
        ls -la /var/run/mush /usr/local/lib/mush
        ls -t ~/Library/Logs/DiagnosticReports /Library/Logs/DiagnosticReports | head
    else sudo journalctl -n 60 --no-pager -u mushd -u mush-helper; fi
}
trap logs EXIT
step() { echo "== $*"; }
fail() { echo "FAILED: $*" >&2; exit 1; }
# Tries a command each 3 s, for a time in seconds.
try() {
    local end=$((SECONDS + $1)); shift
    until "$@" >/dev/null 2>&1; do [ $SECONDS -lt $end ] || return 1; sleep 3; done
}

step "only the program"
admin "$program" install
in_path || fail "not in the PATH"
"$installed" --version
"$installed" docs agents | head -1

step "a machine of a mesh for this test"
"$program" --dir "$control" init --name ci --device control --no-check >/dev/null
"$program" --dir "$control" invite --wait >"$tmp/invite" 2>&1 &
wait_for=$!
for _ in $(seq 30); do invite=$(awk '/mush join/ { print $3 }' "$tmp/invite"); [ -n "$invite" ] && break; sleep 2; done
[ -n "$invite" ] || fail "no invite"
# The first call to the control device can be too early for the public services.
for i in 1 2 3; do
    admin "$program" install "$invite" --name box && break
    [ "$i" -lt 3 ] || fail "the install with an invite"
    sleep 5
done
wait $wait_for || fail "the control device did not see the machine"
"$program" --dir "$control" confirm --all

step "a command through the mesh"
try 60 "$program" --dir "$control" exec box -- hostname || true
"$program" --dir "$control" exec box -- hostname

if $windows; then
    step "the services, the firewall rule and a private name"
    powershell -NoProfile -Command 'Get-Service mushd, mush-helper | Format-Table -Auto Name, Status, DisplayName; Get-NetFirewallRule | Where-Object DisplayName -like "*mush*" | ForEach-Object { "$($_.DisplayName): $(($_ | Get-NetFirewallPortFilter).Protocol)" }'
    "$program" --dir "$control" set names ci.internal
    if [[ $program != *lite* ]]; then
        try 120 powershell -NoProfile -Command 'Resolve-DnsName box.ci.internal -Type A -ErrorAction Stop' ||
            { powershell -NoProfile -Command 'Get-DnsClientNrptRule'; cat /c/ProgramData/mush/*/log | tail -30; fail "the name box.ci.internal"; }
        powershell -NoProfile -Command 'Resolve-DnsName box.ci.internal -Type A | Format-Table -Auto Name, IPAddress'
    fi
fi

step "uninstall"
admin "$program" uninstall
if in_path; then fail "still in the PATH"; fi
if $windows; then
    [ -z "$(powershell -NoProfile -Command 'Get-DnsClientNrptRule | Where-Object Namespace -like "*ci.internal" | ForEach-Object Namespace')" ] || fail "the DNS rule stays"
fi
echo "all good"
