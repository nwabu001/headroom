#!/usr/bin/env bash
# What else a machine goes through: giving memory back, processors, a fork, and a controller that is gone.
source "$(dirname "$0")/lib.sh"; network life
case $1 in
shrink)
  M=$(machine shrinks 3G '{"max":"3G"}'); check "it is followed" within 15 followed "$M"
  inside "$M" "${FILL}900; sleep 20" >/dev/null 2>&1 & check "it grows for 900 MiB" within 15 at_least mib "$M" 1152
  sleep 13; check "it keeps them while they are held, though idle" at_least mib "$M" 1152
  wait; check "it gives memory back" within 40 at_most mib "$M" 640
  check "after a trial" sh -c "sudo grep '\"tries\"' $LOG | grep -q $M"; events "$M" ;;
cpus)
  M=$(machine computes 512M '{}'); check "it is followed" within 15 followed "$M"
  inside "$M" 'for i in 1 2 3; do timeout 12 sh -c "while :; do :; done" & done; wait' & check "it gets a second processor" within 6 at_least cpus "$M" 2
  wait; check "it gives it back" within 30 at_most cpus "$M" 1; events "$M" ;;
fork)
  M=$(machine original 3G '{"max":"3G"}'); check "it is followed" within 15 followed "$M"
  inside "$M" "${FILL}700" >/dev/null 2>&1; P=$(vx machine capture "$M" --json | jq -r .id); vx point wait "$P" >/dev/null 2>&1
  D=$(vx disk copy "$(vx point get "$P" --json | jq -r '.disks[0].disk')" --json | jq -r .id); vx disk wait "$D" >/dev/null 2>&1
  F=$(vx machine create "$D" --point "$P" --name fork --net "eth0=$NET" --wait --json 2>/dev/null | jq -r .id)
  check "the fork is followed on its own" within 15 followed "$F"; was=$(mib "$M")
  inside "$F" "${FILL}1500" >/dev/null 2>&1; check "the fork survives a burst of its own" [ $? = 0 ]
  check "the fork grew" at_least mib "$F" 1664; check "the original did not" at_most mib "$M" "$was"; events "$F" ;;
silent)
  # The controller stops in the middle: the brake must not hold a workload for ever.
  M=$(machine orphan 3G '{"max":"3G"}'); check "it is followed" within 15 followed "$M"
  pid=$(pgrep -f 'headroom-controller' | head -1); sudo kill -STOP "$pid"
  t=$(now); inside "$M" "${FILL}400" >/dev/null 2>&1; code=$?; t=$(( $(now) - t )); sudo kill -CONT "$pid"
  check "what fits the machine is written ($t ms, exit $code)" [ $code = 0 ]; check "the brake held it" [ $t -ge 3000 ]; check "in under 9 s: the lease ran out" [ $t -lt 9000 ]
  check "the controller goes on" within 15 at_least mib "$M" 640; events "$M" ;;
esac
finish
