#!/usr/bin/env bash
# Records the demo: real runs, kept with their times in results/, for the video to be drawn from.
source "$(dirname "$0")/lib.sh"; network film; mkdir -p results
keep() { local name=$1; shift; python3 e2e/record.py "results/$name.cast" "$@"; }
mark() { say "{\"at\":$(now),\"mark\":\"$1\"}" | tee -a results/marks.jsonl; }
burst() { keep "$1" vx machine exec "$2" --no-terminal -- sh -c "${FILL}1500; code=\$?; echo exit \$code; sleep $3; exit \$code"; }
# The kernel may kill the shell with the program, so what became of it is asked from outside.
alone() { keep alone sh -c 'vx machine exec "$1" --no-terminal -- sh -c "$2"; echo exit $?; vx machine exec "$1" --no-terminal -- sh -c "dmesg | grep \"Killed process\" | tail -1"' - "$1" "${FILL}1500"; }

# One: without Headroom.
A=$(machine web 3G none); mark alone; alone "$A"; mark alone-over; vx machine stop "$A" --force --wait >/dev/null 2>&1

# The controller asks early until it has measured a resize. Let it measure some, as it has on any worker in use.
W=$(machine warm 3G '{"max":"3G"}'); within 15 followed "$W"; inside "$W" "${FILL}900" >/dev/null 2>&1; vx machine stop "$W" --force --wait >/dev/null 2>&1

# Two: with it, on a worker whose whole budget an idle neighbour holds. The memory is held for a while, then let go.
N=$(machine idle 3G '{"max":"3G"}'); within 15 followed "$N"; vx machine resize "$N" --memory 2560M >/dev/null
M=$(machine web 3G '{"max":"3G"}'); within 15 followed "$M"
keep top ./programs/headroom top & sleep 1
mark contended; burst contended "$M" 6; mark contended-over
check "the brake was needed" sh -c "grep -q 'braked *[1-9]' results/top.cast"
check "it survived" grep -q 'exit 0' results/contended.cast
check "it gives the memory back" within 40 at_most mib "$M" 640; mark given-back; sleep 3

# Three: processors.
mark cpus; inside "$M" 'for i in 1 2 3; do timeout 8 sh -c "while :; do :; done" & done; wait'; mark cpus-over
check "it gives the processor back" within 30 at_most cpus "$M" 1; mark cpus-back; sleep 2
pkill -x headroom; sudo cat $LOG > results/controller.jsonl
finish
