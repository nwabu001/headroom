#!/usr/bin/env bash
# Adds Headroom to the virtax that scripts/virtax-up.sh or scripts/workers-up.sh made: a registry on this host with the two images,
# a secret with the API key, and the two services in cluster.toml.
#   scripts/headroom-up.sh DIRECTORY-WITH-THE-PROGRAMS ['{"budget":"4G"}'-like TOML table: budget = "4G", brake = true]
set -euo pipefail
programs=$(cd "$1" && pwd); config=${2:-}
source .virtax/env
address=$VIRTAX_API registry=$VIRTAX_API:5000
tag=$(cat "$programs/headroom-agent" "$programs/headroom-controller" | sha256sum | cut -c1-12)

docker inspect headroom-registry >/dev/null 2>&1 || docker run -d --restart always --name headroom-registry -p 5000:5000 registry:2 >/dev/null
until curl -sf http://localhost:5000/v2/ >/dev/null; do sleep 0.2; done
for part in agent controller; do
  work=$(mktemp -d); install -m 755 "$programs/headroom-$part" "$work/"
  printf 'FROM scratch\nCOPY headroom-%s /bin/headroom-%s\nENTRYPOINT ["/bin/headroom-%s"]\n' $part $part $part > "$work/Dockerfile"
  docker build -q -t "localhost:5000/headroom/$part:$tag" "$work" >/dev/null
  docker push -q "localhost:5000/headroom/$part:$tag"; rm -r "$work"
done

# virtax fetches images from a private address only where it keeps a credential for that registry.
vx registry-credential list --registry "$registry" --json | jq -e '.credentials|length>0' >/dev/null ||
  printf unused | vx registry-credential create "$registry" --username headroom --password-stdin >/dev/null
store=$(vx secret store list --json | jq -r '[.stores[]|select(.name=="headroom")][0].id // empty')
[ -n "$store" ] || store=$(printf %s "$VIRTAX_API_KEY" | vx secret store create --name headroom --secret VIRTAX_API_KEY=- --json | jq -r .id)

cd .virtax
sed -i '/^# headroom: from here/,$d' cluster.toml
cat >> cluster.toml <<T
# headroom: from here
[[cluster.host_services]]
name = "headroom"
at = "10.64.255.210"
image = "$registry/headroom/controller:$tag"
config = { $config }
variables = { VIRTAX_API = "$address", VIRTAX_API_KEY = { store = "$store", name = "VIRTAX_API_KEY" } }
[[cluster.guest_services]]
name = "headroom"
image = "$registry/headroom/agent:$tag"
command = ["/bin/headroom-agent"]
hooks = ["after-start-from-point", "after-wake"]
T
bin/virtax-install up cluster.toml
log=/var/lib/virtax/services/host/headroom/log
for worker in ${WORKERS:-here}; do
  at() { if [ "$worker" = here ]; then sh -c "$1"; else ssh -n "$worker" "$1"; fi; }
  at "for _ in \$(seq 300); do sudo grep -q starts $log 2>/dev/null && break; sleep 0.2; done; sudo tail -n 5 $log"
done
vx host-service list; vx guest-service list
