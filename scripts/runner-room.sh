#!/usr/bin/env bash
# Makes room on a GitHub-hosted runner, whose disk is mostly toolchains this repository does not use.
set -euo pipefail
[ "${GITHUB_ACTIONS:-}" = true ] && [ "${RUNNER_ENVIRONMENT:-}" = github-hosted ] || { echo "only for a GitHub-hosted runner" >&2; exit 1; }
sudo rm -rf /usr/share/dotnet /usr/local/lib/android /opt/ghc /usr/local/.ghcup /opt/hostedtoolcache/CodeQL /usr/share/swift /usr/local/share/powershell /opt/az &
sudo swapoff -a && sudo rm -f /swapfile /mnt/swapfile &
wait; df -h / | tail -1
