#!/usr/bin/env bash
# Two machines in two separate networks on one Linux computer. It needs no root and changes nothing:
# all networks and adapters are in a user namespace and stop with this script.
#   ./run.sh <path of the overlay program> [<delay for each direction, for example 10ms>] [<loss, for example 1%>] [<MTU>]
set -euo pipefail
if [ -z "${IN_NS:-}" ]; then
  exec env IN_NS=1 unshare -Urnm --kill-child --fork --pid --mount-proc "$0" "$@"
fi
bin=$1 delay=${2:-} loss=${3:-0%} mtu=${4:-1500} here=$(cd "$(dirname "$0")" && pwd)
log=$(mktemp -d)
unshare -n sleep 600 & b=$!
sleep 0.3
B() { nsenter -t "$b" -n "$@"; }
ip link add v0 mtu "$mtu" type veth peer name v1 mtu "$mtu"
ip link set v1 netns "$b"
ip addr add 10.9.0.1/24 dev v0; ip link set v0 up; ip link set lo up
B ip addr add 10.9.0.2/24 dev v1; B ip link set v1 up; B ip link set lo up
if [ -n "$delay" ]; then
  tc qdisc add dev v0 root netem delay "$delay" loss "$loss" limit 100000
  B tc qdisc add dev v1 root netem delay "$delay" loss "$loss" limit 100000
fi
B "$bin" 2 1 >"$log/b" 2>&1 &
sleep 0.5
LIAR=1 "$bin" 1 2 10.9.0.2:47000 >"$log/a" 2>&1 &
sleep 6
peer=$(awk '/^peer/{print $2}' "$log/a")
[ -n "$peer" ] || { cat "$log/a" "$log/b"; exit 1; }
B python3 "$here/test.py" server "$peer" 445 &
B python3 "$here/test.py" server 10.9.0.2 446 &
sleep 0.5
echo "== the network with no overlay"; python3 "$here/test.py" client 10.9.0.2 446 4
echo "== through the overlay"; python3 "$here/test.py" client "$peer" 445 4
echo "== a wrong sender address"
ip -6 addr add "${peer%:*}:bad/64" dev mushtest0 nodad
python3 - "$peer" "${peer%:*}:bad" <<'P'
import socket, sys
s = socket.socket(socket.AF_INET6, socket.SOCK_DGRAM)
s.bind((sys.argv[2], 0))
for _ in range(100): s.sendto(b"x", (sys.argv[1], 9))
P
sleep 5.5
for x in a b; do echo "-- $x"; head -4 "$log/$x"; tail -1 "$log/$x"; done
echo "memory: $(awk '/VmRSS/{print $2/1024 " MB"}' /proc/$(pgrep -f "^$bin 1 2")/status)"
