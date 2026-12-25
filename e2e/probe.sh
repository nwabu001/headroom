#!/usr/bin/env bash
# What a jump in the need is made of: the guest's meminfo, as fast as a shell reads it.
source "$(dirname "$0")/lib.sh"; network probe; mkdir -p results
M=$(machine web 3G none); N=$(machine second 3G '{"max":"3G"}'); within 15 followed "$N"
for m in "$M" "$N"; do for i in 1 2 3; do vx machine exec "$m" --no-terminal -- true; sleep 3; done & 
inside "$m" 'n=0; while [ $n -lt 900 ]; do n=$((n+1)); read up _ < /proc/uptime; echo "$up" $(awk "/^(MemTotal|MemFree|MemAvailable|Buffers|Cached|AnonPages|Shmem|Slab|SUnreclaim|KernelStack|PageTables|Percpu|VmallocUsed|Balloon)/{printf \"%s%d \", \$1, \$2/1024}" /proc/meminfo); done' > results/$m.txt; done
for f in results/*.txt; do say "== $f"; awk '{split($4,a,":"); if (NR==1||a[2]-p>20||p-a[2]>20) print; p=a[2]}' $f | head -40; wc -l $f; done
finish
