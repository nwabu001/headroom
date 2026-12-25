#!/usr/bin/env bash
# A machine with 512 MiB writes 1500 MiB as fast as it can. TRIES tries each:
#   alone      without Headroom, though virtax would let it grow
#   large      without Headroom, but with 3 GiB from the start: how fast it can be at all
#   roomy      with Headroom, and memory free on the worker
#   contended  with Headroom, and all the budget held by an idle neighbour, that has to give it back first
source "$(dirname "$0")/lib.sh"; network burst
case=$1 tries=${TRIES:-3} start=512M survived=0 took=()
config='{"max":"3G"}'; case $case in alone) config=none ;; large) config=none start=3G ;; esac
for try in $(seq "$tries"); do
  if [ "$case" = contended ]; then
    # The neighbour grew to 2.5 GiB once, and uses next to nothing of it now.
    N=$(machine "neighbour-$try" 3G '{"max":"3G"}'); within 15 followed "$N"; vx machine resize "$N" --memory 2560M >/dev/null; sleep 1
  fi
  M=$(machine "m$try" 3G "$config" $start); [ "$config" = none ] || within 15 followed "$M"
  t=$(now); inside "$M" "${FILL}1500" >/dev/null 2>&1; code=$?; t=$(( $(now) - t ))
  say "try $try: exit $code in $t ms, $(mib "$M") MiB, $(inside "$M" 'dmesg | grep -c "Killed process"') killed"
  [ $code = 0 ] && survived=$((survived + 1)); took+=("$t")
  [ "$config" = none ] || events "$M" | tail -8
  [ "$case" = contended ] && { events "$N" | tail -4; vx machine stop "$N" --force --wait >/dev/null 2>&1; }
  vx machine stop "$M" --force --wait >/dev/null 2>&1
done
say "RESULT burst $case brake=${BRAKE:-true}: $survived of $tries survived, ms: ${took[*]}"
if [ "$case" = alone ]; then check "without Headroom the kernel kills it" [ $survived = 0 ]
elif [ "${BRAKE:-true}" = true ]; then check "every burst survives" [ $survived = "$tries" ]; fi
finish
