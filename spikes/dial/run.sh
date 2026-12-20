#!/usr/bin/env bash
# Dials between Windows and Ubuntu (WSL) in each mode, one dial at a time.
W=E:/mush-spike-target/win/release/dial.exe
export MSYS_NO_PATHCONV=1
win(){ "$W" "$@"; }
lin(){ wsl.exe -d Ubuntu -- /mnt/e/mush-spike-target/linux/release/dial "$@"; }
for pair in "${PAIRS[@]:-win lin}"; do set -- $pair
 for mode in n0 relay lan; do
  echo "=== $1 dials $2, $mode"
  out=$(mktemp); $2 listen $mode > "$out" 2>/dev/null & pid=$!
  id=; for _ in $(seq 150); do id=$(sed -n 's/^ID \([0-9a-f]\{64\}\).*/\1/p' "$out"); [ -n "$id" ] && break; kill -0 $pid 2>/dev/null || break; sleep 0.2; done
  if [ -z "$id" ]; then echo "no listener:"; cat "$out"
  else for n in 1 2; do timeout 75 bash -c "$(declare -f win lin); W=$W; $1 to $mode $id 2" 2>&1 | tr -d '\r\0'; done
   [ "$2 $mode" = "win n0" ] && powershell.exe -NoProfile -Command "Get-Process dial | % { 'listener memory {0:n1} MB private, {1:n1} MB working set' -f (\$_.PrivateMemorySize64/1MB), (\$_.WorkingSet64/1MB) }"
   [ "$2 $mode" = "lin n0" ] && wsl.exe -d Ubuntu -- bash -c 'for p in $(pidof dial); do sed -n "/^VmRSS\|^RssAnon/p" /proc/$p/status; done'
  fi
  # stop only the listener of this run
  [ "$2" = lin ] && wsl.exe -d Ubuntu -- bash -c 'for p in $(pidof dial); do [ "$(readlink /proc/$p/exe)" = /mnt/e/mush-spike-target/linux/release/dial ] && kill $p; done'
  [ "$2" = win ] && powershell.exe -NoProfile -Command "Get-Process dial -EA 0 | ? Path -eq 'E:\\mush-spike-target\\win\\release\\dial.exe' | Stop-Process"
  kill $pid 2>/dev/null; wait $pid 2>/dev/null; rm -f "$out"
 done
done
