#!/bin/sh
# Boots an image of a -uefi template for arm64 in QEMU with a firmware (AAVMF),
# and runs a command and reads a file in it through microvm itself:
#   try-uefi.sh [debian-uefi|alpine-uefi]
# The stand-in of standin/build.sh is the server; its machine is QEMU. The image
# is made with Docker, by the same template/uefi.sh that a machine on the Mac
# runs. For a Linux machine that is thrown away: it installs Docker and QEMU.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
top=$here/..
name=${1:-debian-uefi}
case $name in
  debian-uefi) system=trixie init=systemd ;;
  alpine-uefi) system=alpine init=init ;;
  *) echo "debian-uefi or alpine-uefi" >&2 && exit 1 ;;
esac
work=$(mktemp -d -p /var/tmp)
export DEBIAN_FRONTEND=noninteractive
sudo apt-get update -qq
sudo apt-get install -y -qq docker.io qemu-user-binfmt qemu-system-arm qemu-efi-aarch64 e2fsprogs gcc-aarch64-linux-gnu libc6-dev-arm64-cross >/dev/null
[ -e /proc/sys/fs/binfmt_misc/qemu-aarch64 ] ||
  grep -v "^#" /usr/lib/binfmt.d/qemu-aarch64.conf | sudo tee /proc/sys/fs/binfmt_misc/register >/dev/null
sudo systemctl start docker 2>/dev/null || { sudo sh -c 'dockerd >/tmp/dockerd.log 2>&1 &'; sleep 8; }
"$top/standin/build.sh" >/dev/null

mkdir "$work/context" "$work/root" "$work/out" "$work/home"
"$top/microvm" template "$name" --print >"$work/context/Dockerfile"
sudo docker build -q --platform linux/arm64 -t try-uefi "$work/context" >/dev/null
aarch64-linux-gnu-gcc -static -O2 -w -o "$work/out/guest" "$top/native/guest.c"
cp "$top/template/uefi.sh" "$work/out/uefi.sh"
sudo docker run --name try-uefi --user root --platform linux/arm64 -v "$work/out:/mnt/out" try-uefi sh /mnt/out/uefi.sh
sudo docker export try-uefi | sudo tar -x -C "$work/root"
sudo docker rm try-uefi >/dev/null
sudo docker system prune -af >/dev/null
rm -f "$work/root/.dockerenv"
sudo mke2fs -q -t ext4 -d "$work/root" "$work/root.img" "$(($(sudo du -sm "$work/root" | cut -f1) + 768))M"
sudo rm -rf "$work/root"

export MICROVM_HOME="$work/home" MICROVM_KERNEL=/bin/true MV_GUEST="$top/standin/guest" MV_QEMU="$work/qemu"
mkdir -p "$MICROVM_HOME/images/booted"
"$top/microvm" uefi-disk "$work/root.img" "$work/out/esp.img" "$MICROVM_HOME/images/booted/disk"
rm "$work/root.img"
echo '{"uefi":true,"user":"user","folder":"/home/user"}' >"$MICROVM_HOME/images/booted/about.json"
cat >"$work/qemu" <<Q
#!/bin/sh
exec qemu-system-aarch64 -M virt -cpu cortex-a72 -smp 4 -m 1536 -display none -monitor none -no-reboot \\
  -bios /usr/share/qemu-efi-aarch64/QEMU_EFI.fd -serial file:$work/firmware.log \\
  -drive file="\$1",if=virtio,format=raw -netdev user,id=net -device virtio-net-pci,netdev=net \\
  -device virtio-serial-pci -chardev file,id=console,path=$work/console -device virtconsole,chardev=console \\
  -chardev socket,id=line,path="\$2",logfile=$work/line.log -device virtconsole,chardev=line >$work/qemu.log 2>&1
Q
chmod +x "$work/qemu"

"$top/microvm" serve --port 4977 >"$work/server.log" 2>&1 &
server=$!
show() {
  echo "--- server"; tail -5 "$work/server.log"
  echo "--- firmware"; tail -c 1500 "$work/firmware.log" 2>/dev/null
  echo "--- console"; tail -c 3000 "$work/console" 2>/dev/null
  echo "--- qemu"; tail -5 "$work/qemu.log" 2>/dev/null
  echo "--- line"; head -c 200 "$work/line.log" 2>/dev/null | od -c | head -8
  echo "--- service"; grep -a "microvm" "$work/console" | tail -5
}
trap 'kill $server 2>/dev/null || true' EXIT
sleep 2
made=$(curl -s -m 600 -H "X-API-KEY: $("$top/microvm" key)" -d '{"templateID":"booted","timeout":900}' http://127.0.0.1:4977/sandboxes)
id=$(echo "$made" | grep -o 'sbx-[0-9a-f]*' | head -1)
[ -n "$id" ] || { echo "no sandbox: $made"; show; exit 1; }
failed() { echo "uefi: $1"; show; "$top/microvm" stop "$id" || true; exit 1; }
os=$("$top/microvm" exec "$id" -- cat /etc/os-release) || failed "no command ran"
case $os in *"$system"*) echo "ok: a command ran in the disk's own system" ;; *) failed "what system is it: $os" ;; esac
first=$("$top/microvm" exec "$id" -- cat /proc/1/comm)
[ "$first" = "$init" ] || failed "the first process is $first"
echo "ok: $first is the first process, and the guest program its service"
"$top/microvm" exec "$id" -- test -d /sys/firmware/efi || failed "no firmware started it"
echo "ok: it was started by a firmware"
head -c 300000 /dev/urandom >"$work/sent"
"$top/microvm" cp "$work/sent" "$id:/home/user/sent" || failed "the file was not written"
"$top/microvm" cp "$id:/home/user/sent" "$work/back" || failed "the file was not read"
cmp "$work/sent" "$work/back" || failed "the file came back changed"
echo "ok: a file is written and read"
"$top/microvm" stop "$id"
sudo rm -rf "$work"
echo "ok: $name boots from a firmware"
