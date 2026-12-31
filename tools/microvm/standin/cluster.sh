#!/usr/bin/env bash
# On a Linux machine that is thrown away afterwards: builds the stand-in and
# runs a cluster of several servers on it, see cluster.mjs. It cuts a member off
# with iptables, so it runs as root and only on such a machine.
set -euo pipefail
cd "$(dirname "$0")/.."
top=$PWD
[ -n "${MV_BUILT:-}" ] || standin/build.sh
rm -rf /tmp/cluster-test && mkdir -p /tmp/cluster-test
sudo env MICROVM_BIN="$top/microvm" MV_GUEST="$top/standin/guest" MICROVM_KERNEL=/bin/true \
  "$(command -v node)" "$top/standin/cluster.mjs" | node "$top/../ci/standin.mjs" cluster.mjs || { echo "cluster test failed"; exit 1; }
