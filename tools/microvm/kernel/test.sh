#!/bin/sh
# Boots a kernel of build.sh in QEMU with the guest program as its first program,
# and checks the compressed swap that a machine with a balloon gets:
#   test.sh [KERNEL]
# Needs qemu-system-aarch64, cpio and an arm64 C compiler with a static C library.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
kernel=$(realpath "${1:-$here/Image}")
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir "$work/root"
cc=${CC:-aarch64-linux-gnu-gcc}
"$cc" -static -O2 -w -o "$work/root/init" "$here/../native/guest.c"
# What the host tells the guest: the user, no disk and no network.
printf '1000\0\0\0' >"$work/root/setup"
(cd "$work/root" && find . | cpio -o -H newc 2>/dev/null | gzip) >"$work/initrd.gz"
boot() {
  timeout 60 qemu-system-aarch64 -M virt -cpu cortex-a72 -m 512 -nographic -no-reboot \
    -kernel "$kernel" -initrd "$work/initrd.gz" -append "console=ttyAMA0 panic=-1 rdinit=/init $1" 2>&1 || true
}
boot microvm.zram=1 >"$work/with"
boot "" >"$work/without"
grep -a "swap on /dev/zram0" "$work/with"
grep -aq "microvm: compressed swap is on" "$work/with" || { tail -30 "$work/with"; echo "FAIL: no compressed swap" >&2; exit 1; }
if grep -aq "swap on /dev/zram0" "$work/without"; then echo "FAIL: swap without being asked" >&2; exit 1; fi
grep -aq "Run /init" "$work/without" || { echo "FAIL: the guest did not start" >&2; exit 1; }
echo "ok: compressed swap only when asked for"
