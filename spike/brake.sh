#!/usr/bin/env bash
# Question: with resize taking seconds, does a cgroup brake keep a bursting workload alive?
set -uo pipefail
now() { date +%s%3N; }
NET=$(vx network create --name spike --json | jq -r .id)
IMG=$(vx disk from-image docker.io/library/busybox:1.37 --name base --json | jq -r .id); vx disk wait "$IMG"
mk() { local d; d=$(vx disk copy "$IMG" --name "$1" --json | jq -r .id); vx disk wait "$d" >&2
  vx machine create "$d" --name "$1" --cpus 1 --memory 512M --most-cpus 2 --most-memory 3G --net "eth0=$NET" --wait --json -- sleep 1000000 | jq -r .id; }
in_() { local m=$1; shift; vx machine exec "$m" --no-terminal -- sh -c "$*"; }
A=$(mk plain); B=$(mk braked)
echo "== guest"; in_ "$A" 'uname -r; id; ls /proc/pressure 2>&1; mount | grep -i cgroup; grep cgroup /proc/filesystems; cat /proc/sys/vm/overcommit_memory; free -m; ps'
echo "== cgroup2 inside"; in_ "$B" 'mkdir -p /run/cg && mount -t cgroup2 none /run/cg && cat /run/cg/cgroup.controllers && echo "+memory +cpu" > /run/cg/cgroup.subtree_control; mkdir /run/cg/work; ls /run/cg/work | tr "\n" " "'
seen() { in_ "$1" "awk '/MemTotal/{print int(\$2/1024)}' /proc/meminfo"; }
part=${1:?latency or burst}
if [ "$part" = latency ]; then
echo "== resize latency (exec overhead included)"
t=$(now); seen "$A"; echo "exec alone $(( $(now)-t )) ms"
for step in "--memory 1G" "--memory 2G" "--memory 1G" "--memory 512M" "--cpus 2" "--cpus 1"; do
  want=$(vx machine get "$A" --json | jq -c '{cpus,memory}' 2>/dev/null); b=$(in_ "$A" 'echo $(nproc) $(awk "/MemTotal/{print \$2}" /proc/meminfo)')
  t=$(now); vx machine resize "$A" $step >/dev/null; r=$(( $(now)-t ))
  for _ in $(seq 60); do a=$(in_ "$A" 'echo $(nproc) $(awk "/MemTotal/{print \$2}" /proc/meminfo)'); [ "$a" != "$b" ] && break; sleep 0.05; done
  echo "$step: call $r ms, seen $(( $(now)-t )) ms, [$b] -> [$a]"
done
exit 0; fi
burst='mkdir -p /b; mount -t tmpfs -o size=2500m none /b; (dd if=/dev/zero of=/b/x bs=1M count=1500 2>&1; echo "exit $?") | tail -1; ls -l /b/x'
echo "== burst of 1500 MiB into 512 MiB, resize asked 100 ms in, NO brake"
t=$(now); (in_ "$A" "$burst"; echo "burst ended $(( $(now)-t )) ms") & sleep 0.1; vx machine resize "$A" --memory 3G >/dev/null; wait
in_ "$A" 'dmesg | grep -iE "oom|killed process" | tail -5; free -m | head -2'
echo "== same burst WITH brake at memory.high=300M, released once the memory is there"
t=$(now)
( in_ "$B" "echo 300M > /run/cg/work/memory.high; echo \$\$ > /run/cg/work/cgroup.procs; $burst"; echo "burst ended $(( $(now)-t )) ms" ) &
sleep 0.1; vx machine resize "$B" --memory 3G >/dev/null
for _ in $(seq 100); do s=$(seen "$B"); [ "$s" -gt 2500 ] && break; sleep 0.05; done; echo "grown to $s MiB at $(( $(now)-t )) ms"
in_ "$B" 'cat /run/cg/work/memory.current /run/cg/work/memory.events; echo max > /run/cg/work/memory.high'; wait
in_ "$B" 'dmesg | grep -iE "oom|killed process" | tail -5; free -m | head -2; dmesg | grep -i virtio_mem | tail'
echo "== machine json"; vx machine get "$B" --json | head -c 3000
