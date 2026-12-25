#!/usr/bin/env bash
# Installs a pinned single-node virtax on THIS host, for a disposable x86-64 Linux server with KVM,
# kernel 6.17 or later and passwordless sudo. virtax has no uninstall.
#   scripts/virtax-up.sh && source .virtax/env
set -euo pipefail
VERSION=${VIRTAX_VERSION:-0.1.21}
POOL_SIZE=${POOL_SIZE:-8GiB}
base=https://storage.googleapis.com/virtax-releases
dir=$PWD/.virtax
die() { echo "virtax-up: $*" >&2; exit 1; }
[ -e /dev/kvm ] || die "/dev/kvm is missing"
sudo -n true || die "needs passwordless sudo"
[ "$(printf '%s\n' 6.17 "$(uname -r)" | sort -V | head -n1)" = 6.17 ] || die "kernel $(uname -r) is older than 6.17"
# A worker keeps 20 GiB of its host's disk free. Under that, machines' writes wait, and a machine hangs as it boots.
free=$(df --output=avail -BG / | tail -1 | tr -dc 0-9)
[ "$free" -ge $(( ${POOL_SIZE%GiB} + 24 )) ] || die "only $free GiB free on /: virtax needs 20 GiB beside the $POOL_SIZE pool"
umask 077; mkdir -p "$dir/bin"; cd "$dir"
for f in virtax-install-linux-x86_64 vx-linux-x86_64.tar.gz SHA256SUMS; do
  curl -fsSL --retry 3 -o "$f" "$base/releases/$VERSION/$f" &
done; wait
grep -E ' \*?(virtax-install-linux-x86_64|vx-linux-x86_64\.tar\.gz)$' SHA256SUMS > wanted.sums
[ "$(wc -l < wanted.sums)" = 2 ] || die "SHA256SUMS does not name both programs"
sha256sum -c wanted.sums
install -m 755 virtax-install-linux-x86_64 bin/virtax-install
tar -xzf vx-linux-x86_64.tar.gz -C bin vx
read -r card address < <(ip -4 -json route get 1.1.1.1 | jq -r '.[0]|"\(.dev) \(.prefsrc)"')
mkdir -p ~/.ssh
[ -f ~/.ssh/id_ed25519 ] || ssh-keygen -q -t ed25519 -N '' -f ~/.ssh/id_ed25519
grep -qxFf ~/.ssh/id_ed25519.pub ~/.ssh/authorized_keys 2>/dev/null || cat ~/.ssh/id_ed25519.pub >> ~/.ssh/authorized_keys
chmod go-w ~; sudo systemctl start ssh
ssh-keyscan -H "$address" >> ~/.ssh/known_hosts 2>/dev/null
ssh -o BatchMode=yes "$USER@$address" 'sudo -n true' || die "cannot SSH to $USER@$address"
sudo sysctl -qw net.ipv4.conf.all.rp_filter=2
sudo iptables -I FORWARD -s 10.64.0.0/10 -j ACCEPT
sudo iptables -I FORWARD -d 10.64.0.0/10 -m conntrack --ctstate RELATED,ESTABLISHED -j ACCEPT
cat > cluster.toml <<T
[release]
url = "$base"
version = "$VERSION"
[cluster]
ssh = "$USER@$address"
at = "$address"
name_servers = ["1.1.1.1", "8.8.8.8"]
[[cluster.ranges]]
name = "ports"
use = "ports"
blocks = ["$address/32"]
only = [{ from = 30000, to = 32767 }]
[[cluster.ranges]]
name = "hosts"
use = "hosts"
blocks = ["$address/32"]
[cluster.worker]
outside = "$card"
[[control]]
name = "ctl-0"
[[worker]]
name = "worker-0"
[worker.storage.pools.local]
file = "/var/lib/virtax/pool.img"
size = "$POOL_SIZE"
[[ingress]]
name = "ingress-0"
addresses = ["$address"]
T
bin/virtax-install up cluster.toml
cat > env <<T
export VIRTAX_API=$address
export VIRTAX_API_KEY="\$(cat "$dir/.virtax-state/api-key")"
export PATH="$dir/bin:\$PATH"
T
source ./env; vx node list
