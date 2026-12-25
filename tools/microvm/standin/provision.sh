#!/bin/bash
# Runs the script that makes a pulled image ready (provision.blood) in real
# Debian and Alpine file trees, as root on a Linux that is thrown away after.
set -euo pipefail
cd "$(dirname "$0")/.."
# /tmp may be mounted so that nothing there can be run.
work=$(mktemp -d -p /var/tmp)
sed -n '/r#"set -eu/,/^"#$/p' provision.blood | sed '1s/.*r#"//; $d' >"$work/provision.sh"

check() {
  local root=$1
  rm -f "$root/etc/resolv.conf"
  cp /etc/resolv.conf "$root/etc/resolv.conf"
  # pacman asks which file system its root is on.
  mount --bind "$root" "$root"
  cp "$work/provision.sh" "$root/provision.sh"
  mount --bind /proc "$root/proc"
  mount --bind /dev "$root/dev"
  local failed=0
  chroot "$root" /usr/bin/env -i PATH=/usr/sbin:/usr/bin:/sbin:/bin /bin/sh /provision.sh >"$work/log" 2>&1 || failed=1
  # The second time everything is there.
  [ $failed = 1 ] || chroot "$root" /usr/bin/env -i PATH=/usr/sbin:/usr/bin:/sbin:/bin /bin/sh /provision.sh >>"$work/log" 2>&1 || failed=1
  umount -R "$root" 2>/dev/null || true
  if [ $failed = 1 ]; then
    tail -30 "$work/log"
    return 1
  fi
  for p in sudo git curl jq socat; do chroot "$root" /bin/sh -c "command -v $p" >/dev/null || { echo "no $p"; return 1; }; done
  [ "$(stat -c %a "$root/code")" = 777 ] || { echo "/code is not open"; return 1; }
  grep -q '^PermitRootLogin yes' "$root/etc/ssh/sshd_config" "$root"/etc/ssh/sshd_config.d/* 2>/dev/null || { echo "no ssh settings"; return 1; }
}

command -v debootstrap >/dev/null || apt-get install -y -qq debootstrap >/dev/null
debootstrap --variant=minbase bookworm "$work/debian" http://deb.debian.org/debian >"$work/boot.log" 2>&1
check "$work/debian"
[ -e "$work/debian/etc/systemd/system/sockets.target.wants/ssh.socket" ] || [ -e "$work/debian/etc/systemd/system/multi-user.target.wants/ssh.service" ] || { echo "ssh is not enabled"; exit 1; }
echo "ok   debian is made ready"

mkdir "$work/alpine"
release=https://dl-cdn.alpinelinux.org/alpine/v3.22/releases/$(uname -m)
file=$(curl -fsS "$release/latest-releases.yaml" | sed -n 's/^ *file: \(alpine-minirootfs-.*\)$/\1/p' | head -1)
curl -fsS "$release/$file" -o "$work/$file"
(cd "$work" && curl -fsS "$release/$file.sha256" | sha256sum -c - >/dev/null)
tar -xzf "$work/$file" -C "$work/alpine"
check "$work/alpine"
grep -q '^::wait:/sbin/openrc default' "$work/alpine/etc/inittab"
echo "ok   alpine is made ready"

# The files of an image in a registry, as they are pulled.
tree() {
  local name=$1 root=$2 at=https://mirror.gcr.io/v2/library/${1%:*}
  local types='application/vnd.oci.image.index.v1+json,application/vnd.docker.distribution.manifest.list.v2+json,application/vnd.oci.image.manifest.v1+json,application/vnd.docker.distribution.manifest.v2+json'
  local arch digest layer
  case $(uname -m) in x86_64) arch=amd64 ;; *) arch=arm64 ;; esac
  digest=$(curl -fsSL -H "Accept: $types" "$at/manifests/${name#*:}" |
    jq -r --arg a "$arch" '[.manifests[] | select(.platform.architecture == $a)][0].digest')
  mkdir "$root"
  for layer in $(curl -fsSL -H "Accept: $types" "$at/manifests/$digest" | jq -r '.layers[].digest'); do
    curl -fsSL "$at/blobs/$layer" | tar -xz -C "$root"
  done
}

command -v jq >/dev/null || apt-get install -y -qq jq >/dev/null
for distro in fedora:latest archlinux:latest; do
  root="$work/${distro%:*}"
  tree "$distro" "$root"
  check "$root"
  echo "ok   ${distro%:*} is made ready"
done
