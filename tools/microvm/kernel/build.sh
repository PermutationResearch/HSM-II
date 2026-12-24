#!/bin/sh
# Builds a guest kernel for microvm, on Linux (a container on the Mac will do):
#   build.sh [OUTPUT]     then: MICROVM_KERNEL=OUTPUT
# Needs make, gcc, bc, bison, flex, curl, xz, the headers of libssl and libelf,
# and on a machine that is not arm64 the aarch64-linux-gnu cross compiler.
set -eu
version=6.12.123
sha256=392e4f76ff9c70efabf4dc6d35ed340934b8b8c58e1c02fe8e19c53d842d37d5
here=$(cd "$(dirname "$0")" && pwd)
out=$(realpath -m "${1:-$here/Image}")
work=${KERNEL_WORK:-$(mktemp -d)}
[ "$(uname -m)" = aarch64 ] || export CROSS_COMPILE="${CROSS_COMPILE:-aarch64-linux-gnu-}"
export ARCH=arm64

mkdir -p "$work" && cd "$work"
tar=linux-$version.tar.xz
[ -f "$tar" ] || curl -fsSLo "$tar" "https://cdn.kernel.org/pub/linux/kernel/v6.x/$tar"
echo "$sha256  $tar" | sha256sum -c -
[ -d "linux-$version" ] || tar -xf "$tar"
cd "linux-$version"

make defconfig >/dev/null
# The defaults carry the drivers of every arm64 board; a guest has none of them.
for o in $(sed -n 's/^config \(ARCH_[A-Z0-9_]*\)$/\1/p' arch/arm64/Kconfig.platforms); do
  scripts/config -d "$o"
done
for o in DRM SOUND WLAN WIRELESS BT CAN NFC MEDIA_SUPPORT STAGING INFINIBAND USB_SUPPORT MMC MTD FB; do
  scripts/config -d "$o"
done
scripts/kconfig/merge_config.sh -m .config "$here/microvm.config" >/dev/null
make olddefconfig >/dev/null

missing=0
while read -r line; do
  case $line in
    CONFIG_*=y) grep -qx "$line" .config || { echo "not set: $line" >&2; missing=1; } ;;
    "# CONFIG_"*" is not set") name=${line#\# }; ! grep -q "^${name% is not set}=" .config || { echo "set: ${name% is not set}" >&2; missing=1; } ;;
  esac
done <"$here/microvm.config"
[ "$missing" = 0 ]

make -j"$(nproc)" Image
cp arch/arm64/boot/Image "$out"
echo "built $out"
