#!/usr/bin/env bash
# Two workers, made by scripts/workers-up.sh: a controller on each, and machines that move from one to the other.
#   apart    a burst on each worker at once: each controller sizes its own machines, and only those
#   moves    a machine that moves is followed by the other controller, and grows there
#   mid      a move in the middle of a burst: nothing is killed
#   full     a move to a worker whose budget an idle neighbour holds, then a burst
#   lost     a controller restarts, and finds its machines and its worker again
source "$(dirname "$0")/lib.sh"; network workers
A=worker-0 B=worker-1
made() { [ -n "$1" ] || { say "FAIL  a machine could not be made"; exit 1; }; }
move() { vx machine move "$1" --to "$2" --wait --json >/dev/null 2>&1; }
on() { vx machine get "$1" --json | jq -r .on; }
followed_on() { on_worker "$1" sudo grep '"follows"' $LOG | grep -q "$2"; }
follows() { on_worker "$1" sudo cat $LOG | grep '"follows"' | grep -c "$2"; }
killed() { inside "$1" 'dmesg | grep -c "Killed process"'; }
# begins MACHINE MIB [THEN]: a burst that lives in the machine alone, as a move ends every session of vx. ended waits for its exit code.
begins() { inside "$1" "rm -f /code; setsid sh -c '{ ${FILL}$2; echo \$? > /code; ${3:-:}; } >/dev/null 2>&1' >/dev/null 2>&1 &"; }
ended() { local code; for _ in $(seq 300); do code=$(inside "$1" 'cat /code 2>/dev/null' 2>/dev/null); [ -n "$code" ] && { echo "$code"; return; }; sleep 1; done; echo none; }
burst() { inside "$1" "${FILL}$2" >/dev/null 2>&1; }
timeline() { say "-- $1"; for w in $A $B; do on_worker $w sudo cat $LOG | jq -c --arg m "$2" --arg w $w 'select(.machine==$m)|{w:$w}+del(.machine)'; done | jq -sc 'sort_by(.at_ms)[]' | tail -${3:-24}; }
case $1 in
apart)
  M=$(machine left 2G '{"max":"2G"}' 512M $A); made "$M"; N=$(machine right 2G '{"max":"2G"}' 512M $B); made "$N"
  check "each is followed on its own worker" within 20 followed_on $A "$M"; check "and the other too" within 20 followed_on $B "$N"
  t=$(now); burst "$M" 1000 & one=$!; burst "$N" 1000 & two=$!
  wait $one; check "the burst on $A survives" [ $? = 0 ]; wait $two; check "the burst on $B survives" [ $? = 0 ]
  say "both wrote 1000 MiB in $(( $(now) - t )) ms"
  check "nobody follows another worker's machine" [ "$(follows $A "$N")$(follows $B "$M")" = 00 ]
  timeline left "$M" 8; timeline right "$N" 8 ;;
moves)
  M=$(machine goes 2G '{"max":"2G"}' 512M $A); made "$M"; check "it is followed on $A" within 20 followed_on $A "$M"
  # One program holds 500 MiB through the move, and writes 600 more when told to.
  begins "$M" 500 'until [ -e /go ]; do sleep 1; done; rm /code; dd if=/dev/zero of=/b/y bs=1M count=600; echo $? > /code; until [ -e /end ]; do sleep 1; done'
  check "it holds 500 MiB" [ "$(ended "$M")" = 0 ]; check "and grew for it" at_least mib "$M" 640; was=$(mib "$M")
  t=$(now); check "it moves" move "$M" $B; say "moved in $(( $(now) - t )) ms"; check "it is on $B" [ "$(on "$M")" = $B ]
  check "it is followed on $B" within 15 followed_on $B "$M"; check "it kept its size" at_least mib "$M" "$was"
  inside "$M" 'touch /go; sleep 2'; check "a burst there survives" [ "$(ended "$M")" = 0 ]; check "it grew there" at_least mib "$M" 1280
  check "nothing was killed" [ "$(killed "$M")" = 0 ]
  check "and back, with 1100 MiB in use" move "$M" $A; check "it is on $A" [ "$(on "$M")" = $A ]; check "it kept what it needs" at_least mib "$M" 1280
  inside "$M" 'touch /end'; check "$A takes the memory back once it is free" within 60 at_most mib "$M" 640; timeline goes "$M" ;;
mid)
  survived=0 tries=${TRIES:-5}
  for try in $(seq "$tries"); do
    from=$A to=$B; [ $((try % 2)) = 0 ] && from=$B to=$A
    M=$(machine "mid$try" 2G '{"max":"2G"}' 512M $from); made "$M"; within 20 followed_on $from "$M"
    s=$(now); begins "$M" 1000; sleep "$try"; t=$(now); move "$M" $to; moved=$? t=$(( $(now) - t )); code=$(ended "$M")
    say "try $try: write exit $code after $(( $(now) - s )) ms, move exit $moved in $t ms, on $(on "$M"), $(mib "$M") MiB, $(killed "$M") killed"
    [ "$code" = 0 ] && survived=$((survived + 1)); timeline "mid$try" "$M" 14; vx machine stop "$M" --force --wait >/dev/null 2>&1
  done
  say "RESULT mid-move: $survived of $tries survived"; check "every burst survives its move" [ $survived = "$tries" ] ;;
full)
  N=$(machine neighbour 2G '{"max":"2G"}' 512M $B); made "$N"; within 20 followed_on $B "$N"; vx machine resize "$N" --memory 1920M >/dev/null; sleep 2
  M=$(machine arrives 2G '{"max":"2G"}' 512M $A); made "$M"; check "it is followed on $A" within 20 followed_on $A "$M"
  check "it moves to the full worker" move "$M" $B; check "it is followed there" within 15 followed_on $B "$M"
  burst "$M" 1000; check "a burst there survives" [ $? = 0 ]; check "the neighbour gave memory back" at_most mib "$N" 1408
  timeline arrives "$M"; timeline neighbour "$N" 6 ;;
lost)
  M=$(machine stays 2G '{"max":"2G"}' 512M $A); made "$M"; N=$(machine other 2G '{"max":"2G"}' 512M $B); made "$N"; within 20 followed_on $A "$M"; within 20 followed_on $B "$N"
  was=$(follows $A "$M"); on_worker $A sudo pkill -KILL -x headroom-contro; begins "$M" 700
  again() { [ "$(follows $A "$M")" -gt "$was" ]; }
  check "the controller comes back and finds it" within 30 again; check "a burst begun without a controller survives" [ "$(ended "$M")" = 0 ]
  inside "$M" "rm /b/x"; burst "$M" 1000; check "a burst with it survives" [ $? = 0 ]; check "it follows nothing of $B" [ "$(follows $A "$N")" = 0 ]; timeline stays "$M" ;;
esac
finish
