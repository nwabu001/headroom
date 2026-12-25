#!/usr/bin/env bash
# Which sizes boot here? Each shape is tried for 25 s; one that does not boot shows its console.
set -uo pipefail
grep -m1 'model name' /proc/cpuinfo; nproc
IMG=$(vx disk from-image docker.io/library/busybox:1.37 --name base --json 2>/dev/null | jq -r .id); vx disk wait "$IMG" 2>/dev/null
try() { local n=$1; shift; local d m t; d=$(vx disk copy "$IMG" --name "$n" --json | jq -r .id); vx disk wait "$d" >/dev/null 2>&1
  m=$(vx machine create "$d" --name "$n" "$@" --json -- sleep 1000000 | jq -r .id); t=$(date +%s%3N)
  if timeout 25 bash -c "until vx machine exec $m --no-terminal -- true >/dev/null 2>&1; do sleep 0.2; done"; then echo "BOOTS $n [$*] in $(( $(date +%s%3N)-t )) ms"
  else echo "FAILS $n [$*]"; timeout 4 vx machine console "$m" </dev/null 2>&1 | tail -25 | cut -c1-200; fi
  vx machine stop "$m" --force >/dev/null 2>&1; }
try default
try small --cpus 1 --memory 512M
try mostcpus --cpus 1 --memory 512M --most-cpus 2
try mostmem --cpus 1 --memory 512M --most-memory 3G
try both --cpus 1 --memory 1G --most-cpus 2 --most-memory 3G
