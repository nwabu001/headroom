# Sourced by the scenarios. Each makes its own machines, on a cluster that is up with Headroom.
set -uo pipefail
source .virtax/env
LOG=/var/lib/virtax/services/host/headroom/log
FAILED=0
now() { date +%s%3N; }
say() { printf '%s\n' "$*"; }
check() { local what=$1; shift; if "$@"; then say "ok    $what"; else say "FAIL  $what"; FAILED=1; fi; }
network() { NET=$(vx network create --name "$1" --json | jq -r .id); IMG=$(vx disk from-image docker.io/library/busybox:1.37 --name base --json | jq -r .id); vx disk wait "$IMG" >/dev/null 2>&1; }
# machine NAME MOST-MEMORY [CONFIG|none] [START-MEMORY]: prints its id once it runs.
machine() {
  local disk service=(); disk=$(vx disk copy "$IMG" --name "$1" --json | jq -r .id); vx disk wait "$disk" >/dev/null 2>&1
  [ "${3:-}" = none ] || service=(--service headroom --config "headroom=${3:-null}")
  vx machine create "$disk" --name "$1" --cpus 1 --memory "${4:-512M}" --most-cpus 2 --most-memory "$2" --net "eth0=$NET" \
    "${service[@]}" --wait --json -- sleep 1000000 2>/dev/null | jq -r .id
}
inside() { local m=$1; shift; vx machine exec "$m" --no-terminal -- sh -c "$*"; }
mib() { echo $(( $(vx machine get "$1" --json | jq .shape.memory) >> 20 )); }
cpus() { vx machine get "$1" --json | jq .shape.cpus; }
# within SECONDS COMMAND…: until the command holds.
within() { local end=$(( $(now) + $1 * 1000 )); shift; until "$@"; do [ "$(now)" -lt "$end" ] || return 1; sleep 0.1; done; }
at_least() { [ "$($1 "$2")" -ge "$3" ]; }
at_most() { [ "$($1 "$2")" -le "$3" ]; }
followed() { sudo grep '"follows"' $LOG | grep -q "$1"; }
events() { sudo cat $LOG | jq -c --arg m "$1" 'select(.machine==$m)'; }
# fill MACHINE MIB: writes that much to memory that cannot be reclaimed, as fast as it goes.
FILL='mkdir -p /b; mount -t tmpfs -o size=16g none /b; exec dd if=/dev/zero of=/b/x bs=1M count='
finish() { say "-- headroom"; bin=$(ls programs/headroom 2>/dev/null) && ./programs/headroom top --once; [ $FAILED = 0 ] && say PASSED || say FAILED; exit $FAILED; }
