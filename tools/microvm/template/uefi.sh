#!/bin/sh
# Run as root in a machine from an image: makes its system one that a firmware
# starts, with the guest program as a service. FOLDER/guest is that program, and
# FOLDER/esp.img is made: the EFI system partition, with a boot loader, the
# image's kernel and its initial archive.
set -eu
out=${1:-/mnt/out}
case $(uname -m) in
  aarch64) efi=aa64 boot=BOOTAA64.EFI ;;
  x86_64) efi=x64 boot=BOOTX64.EFI ;;
  *) echo "no firmware start for $(uname -m)" >&2 && exit 1 ;;
esac
loader=/usr/lib/systemd/boot/efi/systemd-boot$efi.efi
[ -f "$loader" ] || { echo "the image has no $loader: install systemd-boot" >&2 && exit 1; }
kernel=$(ls /boot/vmlinuz* 2>/dev/null | sort -V | tail -1)
[ -n "$kernel" ] || { echo "the image has no /boot/vmlinuz: install a kernel" >&2 && exit 1; }
v=${kernel#/boot/vmlinuz-}
initrd=
for i in "/boot/initrd.img-$v" "/boot/initramfs-$v"; do [ ! -f "$i" ] || initrd=$i; done
[ -n "$initrd" ] || { echo "the image has no initial archive for $kernel" >&2 && exit 1; }
command -v mkfs.vfat >/dev/null && command -v mcopy >/dev/null ||
  { echo "the image needs dosfstools and mtools" >&2 && exit 1; }

install -D -m 755 "$out/guest" /usr/local/sbin/microvm-guest
# The line to the host and the shared folders.
mkdir -p /etc/modules-load.d
printf 'virtio_console\nvirtiofs\n' >/etc/modules-load.d/microvm.conf
if [ -d /etc/systemd/system ]; then
  printf '%s\n' '[Unit]' 'Description=microvm guest program' 'After=local-fs.target systemd-modules-load.service' \
    '[Service]' 'ExecStart=/usr/local/sbin/microvm-guest service' 'KillMode=process' 'OOMScoreAdjust=-1000' \
    '[Install]' 'WantedBy=multi-user.target' >/etc/systemd/system/microvm-guest.service
  mkdir -p /etc/systemd/system/multi-user.target.wants
  ln -sf ../microvm-guest.service /etc/systemd/system/multi-user.target.wants/microvm-guest.service
fi
if [ -x /sbin/openrc-run ]; then
  printf '%s\n' '#!/sbin/openrc-run' 'command=/usr/local/sbin/microvm-guest' 'command_args=service' \
    'command_background=true' 'pidfile=/run/microvm-guest.pid' \
    'depend() { need localmount; after modules; }' >/etc/init.d/microvm-guest
  chmod 755 /etc/init.d/microvm-guest
  grep -qx virtio_console /etc/modules 2>/dev/null || printf 'virtio_console\nvirtiofs\n' >>/etc/modules
  # A system fresh from an image starts nothing by itself.
  for level in sysinit:devfs sysinit:dmesg sysinit:mdev sysinit:hwdrivers boot:modules boot:sysctl \
    boot:hostname boot:bootmisc boot:fsck boot:root boot:localmount default:microvm-guest; do
    [ -f "/etc/init.d/${level#*:}" ] || continue
    mkdir -p "/etc/runlevels/${level%:*}"
    ln -sf "/etc/init.d/${level#*:}" "/etc/runlevels/${level%:*}/${level#*:}"
  done
fi
printf '/dev/vda2 / ext4 rw,relatime 0 1\n' >/etc/fstab

# The partition, with room to spare and at least what FAT32 needs.
size=$((($(cat "$loader" "$kernel" "$initrd" | wc -c) / 1048576) + 32))
[ "$size" -ge 64 ] || size=64
rm -f "$out/esp.img"
mkfs.vfat -F 32 -C "$out/esp.img" $((size * 1024)) >/dev/null
export MTOOLS_SKIP_CHECK=1
for d in EFI EFI/BOOT loader loader/entries; do mmd -i "$out/esp.img" "::$d"; done
mcopy -i "$out/esp.img" "$loader" "::EFI/BOOT/$boot"
mcopy -i "$out/esp.img" "$kernel" ::vmlinuz
mcopy -i "$out/esp.img" "$initrd" ::initrd
printf 'default microvm.conf\ntimeout 0\n' >"$out/loader.conf"
printf '%s\n' 'title microvm' 'linux /vmlinuz' 'initrd /initrd' \
  'options root=/dev/vda2 rootfstype=ext4 modules=ext4 rw console=hvc0 net.ifnames=0 panic=-1' >"$out/microvm.conf"
mcopy -i "$out/esp.img" "$out/loader.conf" ::loader/loader.conf
mcopy -i "$out/esp.img" "$out/microvm.conf" ::loader/entries/microvm.conf
rm "$out/loader.conf" "$out/microvm.conf"
sync
