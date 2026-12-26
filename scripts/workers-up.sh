#!/usr/bin/env bash
# A pinned virtax with TWO workers on one disposable x86-64 Ubuntu server that has nested KVM: the control node runs on this
# host, each worker in a virtual machine with a kernel of its own, and both keep their disks on one NVMe/TCP target here.
#   scripts/workers-up.sh && source .virtax/env
set -euo pipefail
VERSION=${VIRTAX_VERSION:-0.1.21} WORKER_MEMORY=${WORKER_MEMORY:-5G} WORKER_CPUS=${WORKER_CPUS:-4}
base=https://storage.googleapis.com/virtax-releases
image=https://cloud-images.ubuntu.com/releases/resolute/release/ubuntu-26.04-server-cloudimg-amd64.img
dir=$PWD/.virtax here=192.168.77.1 names=(worker-0 worker-1)
die() { echo "workers-up: $*" >&2; exit 1; }
step() { echo "[$SECONDS s] $*"; }
[ -e /dev/kvm ] || die "/dev/kvm is missing"
sudo -n true || die "needs passwordless sudo"
umask 077; mkdir -p "$dir/bin" "$dir/vms"; cd "$dir"

step "programs, the workers' image and the NVMe target's modules"
{ sudo apt-get update -qq; sudo apt-get install -y -qq --no-install-recommends qemu-system-x86 qemu-utils cloud-image-utils ovmf >/dev/null; } &
{ sudo modprobe -a nvmet nvmet-tcp 2>/dev/null; } || touch no-nvmet
for f in virtax-install-linux-x86_64 vx-linux-x86_64.tar.gz SHA256SUMS; do curl -fsSL --retry 3 -o "$f" "$base/releases/$VERSION/$f" & done
curl -fsSL --retry 3 -o vms/base.img "$image" &
wait
if [ -e no-nvmet ]; then sudo apt-get install -y -qq "linux-modules-extra-$(uname -r)" >/dev/null; sudo modprobe -a nvmet nvmet-tcp; fi
grep -E ' \*?(virtax-install-linux-x86_64|vx-linux-x86_64\.tar\.gz)$' SHA256SUMS > wanted.sums
[ "$(wc -l < wanted.sums)" = 2 ] || die "SHA256SUMS does not name both programs"
sha256sum -c wanted.sums
install -m 755 virtax-install-linux-x86_64 bin/virtax-install
tar -xzf vx-linux-x86_64.tar.gz -C bin vx

step "the network between the nodes"
out=$(ip -4 -json route get 1.1.1.1 | jq -r '.[0].dev')
sudo ip link add workers type bridge; sudo ip addr add $here/24 dev workers; sudo ip link set workers up
sudo sysctl -qw net.ipv4.ip_forward=1
sudo iptables -t nat -A POSTROUTING -s 192.168.77.0/24 ! -d 192.168.77.0/24 -o "$out" -j MASQUERADE
sudo iptables -I FORWARD -i workers -j ACCEPT; sudo iptables -I FORWARD -o workers -j ACCEPT

# virtax hands a pool out in pieces of 64 GiB, one to a worker at a time. The file is sparse.
step "one namespace for both workers"
truncate -s 256G pool.img; N=/sys/kernel/config/nvmet; Q=nqn.2026-12.headroom:pool
sudo mount -t configfs none /sys/kernel/config 2>/dev/null || true
sudo sh -ec "mkdir $N/subsystems/$Q; echo 1 > $N/subsystems/$Q/attr_allow_any_host; mkdir $N/subsystems/$Q/namespaces/1; cd $N/subsystems/$Q/namespaces/1
  echo $dir/pool.img > device_path; echo 00000000-0000-4000-8000-0000000000aa > device_nguid; echo 1 > buffered_io; echo 1 > enable
  mkdir $N/ports/1; cd $N/ports/1; echo ipv4 > addr_adrfam; echo tcp > addr_trtype; echo $here > addr_traddr; echo 4420 > addr_trsvcid; ln -s $N/subsystems/$Q subsystems/$Q"

step "the workers"
# All their memory at once and in huge pages: a page that a machine in a worker touches first then costs one fault, not two.
echo always | sudo tee /sys/kernel/mm/transparent_hugepage/enabled /sys/kernel/mm/transparent_hugepage/defrag >/dev/null
mkdir -p ~/.ssh; [ -f ~/.ssh/id_ed25519 ] || ssh-keygen -q -t ed25519 -N '' -f ~/.ssh/id_ed25519
grep -qxFf ~/.ssh/id_ed25519.pub ~/.ssh/authorized_keys 2>/dev/null || cat ~/.ssh/id_ed25519.pub >> ~/.ssh/authorized_keys
chmod go-w ~; sudo systemctl start ssh
i=0
for name in "${names[@]}"; do
  at=192.168.77.$((10 + i)) mac=52:54:00:77:00:$((10 + i))
  qemu-img create -q -f qcow2 -F qcow2 -b base.img "vms/$name.qcow2" 48G
  printf '#cloud-config\nhostname: %s\nssh_authorized_keys: ["%s"]\npackage_update: false\n' "$name" "$(cat ~/.ssh/id_ed25519.pub)" > "vms/$name.user"
  printf 'version: 2\nethernets:\n  eth0:\n    match: {macaddress: "%s"}\n    set-name: eth0\n    addresses: [%s/24]\n    routes: [{to: default, via: %s}]\n    nameservers: {addresses: [1.1.1.1, 8.8.8.8]}\n' $mac $at $here > "vms/$name.net"
  cloud-localds -N "vms/$name.net" "vms/$name.seed" "vms/$name.user"
  sudo ip tuntap add "tap$i" mode tap user "$USER"; sudo ip link set "tap$i" master workers up
  sudo qemu-system-x86_64 -name "$name" -machine q35,accel=kvm,memory-backend=ram -object "memory-backend-ram,id=ram,size=$WORKER_MEMORY,prealloc=on,prealloc-threads=4" -cpu host -smp "$WORKER_CPUS" -m "$WORKER_MEMORY" -display none -daemonize \
    -serial "file:$dir/vms/$name.console" -drive "file=vms/$name.qcow2,if=virtio,cache=unsafe" -drive "file=vms/$name.seed,if=virtio,format=raw" \
    -netdev "tap,id=n,ifname=tap$i,script=no,downscript=no,vhost=on" -device "virtio-net-pci,netdev=n,mac=$mac"
  i=$((i + 1))
done
for at in 192.168.77.10 192.168.77.11; do
  for _ in $(seq 120); do ssh-keyscan -T 2 -H $at 2>/dev/null | grep -q . && break; sleep 1; done
  ssh-keyscan -H $at >> ~/.ssh/known_hosts 2>/dev/null
  ssh -o BatchMode=yes ubuntu@$at 'cloud-init status --wait >/dev/null; uname -r; ls -l /dev/kvm' || { tail -20 vms/*.console; die "no worker at $at"; }
done
ssh-keyscan -H $here >> ~/.ssh/known_hosts 2>/dev/null

step "virtax"
cat > cluster.toml <<T
[release]
url = "$base"
version = "$VERSION"
[cluster]
name_servers = ["1.1.1.1", "8.8.8.8"]
[cluster.worker]
outside = "eth0"
[cluster.worker.storage.target]
paths = ["$here:4420"]
subsystem = "$Q"
[cluster.worker.storage.pools.shared]
nguid = "00000000-0000-4000-8000-0000000000aa"
[[control]]
name = "ctl-0"
ssh = "$USER@$here"
at = "$here"
T
i=0
for name in "${names[@]}"; do cat >> cluster.toml <<T; i=$((i + 1)); done
[[worker]]
name = "$name"
ssh = "ubuntu@192.168.77.$((10 + i))"
at = "192.168.77.$((10 + i))"
[worker.storage.target]
host_nqn = "nqn.2026-12.headroom:$name"
host_id = "00000000-0000-4000-8000-00000000000$((i + 1))"
T
bin/virtax-install up cluster.toml
cat > env <<T
export VIRTAX_API=$here
export VIRTAX_API_KEY="\$(cat "$dir/.virtax-state/api-key")"
export WORKERS="ubuntu@192.168.77.10 ubuntu@192.168.77.11"
export PATH="$dir/bin:\$PATH"
T
source ./env; vx node list; step "up"
