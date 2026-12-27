#!/usr/bin/env bash
# Boot a real, diskless Linux guest with the same keeper used by serve.
# Requires a bzImage with 8250 serial support and a static x86-64 BusyBox.
set -euo pipefail
kernel=$(realpath "$1")
busybox=$(realpath "$2")
cd "$(dirname "$0")/.."
scratch=$(mktemp -d)
export MICROVM_HOME="$scratch/home" MICROVM_KERNEL="$kernel"
export MICROVM_BUSYBOX="$busybox" MICROVM_X86_ACCEL="${MICROVM_X86_ACCEL:-tcg}"
unset MV_GUEST MV_QEMU MICROVM_AGENT VMON_AGENT
cleanup() {
  ./microvm stop kernel-test >/dev/null 2>&1 || true
  rm -rf "$scratch"
}
trap cleanup EXIT
timeout 50 ./microvm start kernel-test --bare --memory 512 --cpus 1 --seconds 90
inside() { timeout 15 ./microvm exec kernel-test --root -- /busybox "$@"; }
inside uname -a
inside cat /proc/cmdline | grep -F microvm_serial=1
inside sh -c 'echo made-in-guest > /tmp/marker; /busybox cat /tmp/marker' | grep -x made-in-guest
./microvm cp --root kernel-test:/tmp/marker "$scratch/returned"
grep -x made-in-guest "$scratch/returned"
./microvm stop kernel-test
echo 'actual Linux keeper boot, commands and file transfer passed'
