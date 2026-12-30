#!/bin/sh
# Builds a known template for arm64 with Docker, and boots it in QEMU on a kernel
# of build.sh with the guest program as its first program, so that its init and
# services start as they would in a machine:
#   try-template.sh ubuntu-systemd|mcp-gateway [KERNEL]
# For a Linux machine that is thrown away: it installs Docker and QEMU there.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
top=$here/..
name=$1
kernel=$(realpath "${2:-$here/Image}")
# Not /tmp, which may be memory: the image and the disk take gigabytes.
work=$(mktemp -d -p /var/tmp)
export DEBIAN_FRONTEND=noninteractive
sudo apt-get update -qq
sudo apt-get install -y -qq docker.io qemu-user-binfmt qemu-system-arm e2fsprogs cpio gcc-aarch64-linux-gnu libc6-dev-arm64-cross >/dev/null
# Docker runs the arm64 steps through QEMU; where no service registers that with
# the kernel, it is done here.
[ -e /proc/sys/fs/binfmt_misc/qemu-aarch64 ] ||
  grep -v "^#" /usr/lib/binfmt.d/qemu-aarch64.conf | sudo tee /proc/sys/fs/binfmt_misc/register >/dev/null
sudo systemctl start docker 2>/dev/null || { sudo sh -c 'dockerd >/tmp/dockerd.log 2>&1 &'; sleep 8; }

# The recipe as the program has it, and what it copies in.
mkdir "$work/context" "$work/root" "$work/ram"
"$top/microvm" template "$name" --print >"$work/context/Dockerfile"
tar -czf - --exclude=__pycache__ -C "$top/template" mcp-gateway | base64 >"$work/context/mcp-gateway.b64"
sudo docker build -q --platform linux/arm64 -t "try-$name" "$work/context" >/dev/null
box=$(sudo docker create --platform linux/arm64 "try-$name")
sudo docker export "$box" | sudo tar -x -C "$work/root"
sudo docker rm "$box" >/dev/null
sudo docker system prune -af >/dev/null

# What is asked of the machine once it has started, told on its console.
sudo tee "$work/root/usr/local/bin/microvm-try" >/dev/null <<'T'
#!/bin/sh
exec >/dev/console 2>&1
echo "TRY pid1 $(cat /proc/1/comm)"
if command -v docker >/dev/null; then
  echo "TRY docker $(docker info --format '{{.ServerVersion}} {{.Driver}} cgroup{{.CgroupVersion}}')"
  echo "TRY container $(docker run --rm hello-world 2>&1 | grep -c 'Hello from Docker')"
  export GATEWAY_ACCESS_TOKEN=try-token-0123456789
  # A server of the catalog that needs no secret and nothing outside: the time.
  mcp-gateway --config '{"time":{}}' 2>&1 | tail -12 | sed 's/^/TRY gateway: /'
  url=http://127.0.0.1:50005/mcp
  # post AUTHORIZATION BODY: the status on standard output, the answer in /tmp/said.
  post() {
    curl -s -m 120 -D /tmp/head -o /tmp/said -w '%{http_code}' -H "Authorization: $1" \
      -H 'Content-Type: application/json' -H 'Accept: application/json, text/event-stream' \
      ${session:+-H "Mcp-Session-Id: $session"} -d "$2" $url
  }
  ask='{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"try","version":"1"}}}'
  session=
  echo "TRY mcp $(post "Bearer wrong" "$ask")"
  auth="Bearer $GATEWAY_ACCESS_TOKEN"
  echo "TRY mcp $(post "$auth" "$ask") $(grep -o 'serverInfo' /tmp/said | head -1)"
  session=$(sed -n 's/^[Mm]cp-[Ss]ession-[Ii]d: *//p' /tmp/head | tr -d '\r')
  post "$auth" '{"jsonrpc":"2.0","method":"notifications/initialized"}' >/dev/null
  # The backend is a container that starts after the gateway, slowly when emulated.
  for i in $(seq 1 60); do
    post "$auth" '{"jsonrpc":"2.0","id":2,"method":"tools/list"}' >/dev/null
    ! grep -q get_current_time /tmp/said || break
    sleep 5
  done
  post "$auth" '{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"get_current_time","arguments":{"timezone":"Asia/Tokyo"}}}' >/dev/null
  echo "TRY tool $(grep -o 'Asia/Tokyo' /tmp/said | head -1) $(grep -o '"isError":[a-z]*' /tmp/said | head -1)"
  grep -q Asia/Tokyo /tmp/said || { tail -c 600 /tmp/said; mcp-gateway status; tail -20 /var/log/mcp-gateway/gateway.log; } | sed 's/^/TRY said: /'
fi
echo "TRY end"
poweroff -f
T
sudo chmod +x "$work/root/usr/local/bin/microvm-try"
printf '[Unit]\nAfter=multi-user.target docker.service\n[Service]\nType=idle\nExecStart=/usr/local/bin/microvm-try\n[Install]\nWantedBy=multi-user.target\n' |
  sudo tee "$work/root/etc/systemd/system/microvm-try.service" >/dev/null
sudo mkdir -p "$work/root/etc/systemd/system/multi-user.target.wants"
sudo ln -s ../microvm-try.service "$work/root/etc/systemd/system/multi-user.target.wants/microvm-try.service"
# Room beside what is there for what the machine writes, such as an image it pulls.
sudo mke2fs -q -t ext4 -d "$work/root" "$work/disk.img" "$(($(sudo du -sm "$work/root" | cut -f1) + 2048))M"

aarch64-linux-gnu-gcc -static -O2 -w -o "$work/ram/init" "$top/native/guest.c"
# The user, a disk of its own, and a network.
printf '1000\0own\0net\0' >"$work/ram/setup"
(cd "$work/ram" && find . | cpio -o -H newc 2>/dev/null | gzip) >"$work/initrd.gz"
# The second console is the guest program's line to the host.
sudo timeout 600 qemu-system-aarch64 -M virt -cpu cortex-a72 -smp 4 -m 2048 -nographic -no-reboot \
  -kernel "$kernel" -initrd "$work/initrd.gz" -append "console=ttyAMA0 panic=-1 rdinit=/init" \
  -drive file="$work/disk.img",if=virtio,format=raw \
  -netdev user,id=net -device virtio-net-pci,netdev=net \
  -device virtio-serial-pci -chardev null,id=none -device virtconsole,chardev=none \
  -chardev null,id=line -device virtconsole,chardev=line >"$work/console" 2>&1 || true
grep -a "TRY" "$work/console" || { tail -40 "$work/console"; exit 1; }
# One test per line: `set -e` passes over a failure inside a chain of `&&`.
said() { grep -aq "$1" "$work/console" || { echo "$name: the console never said: $1"; exit 1; }; }
said "TRY pid1 systemd"
said "TRY end"
if [ "$name" = mcp-gateway ]; then
  said "TRY container 1"
  said "TRY mcp 200 serverInfo"
  said "TRY mcp 401"
  # A tool of a real server behind the gateway was called, and answered.
  said 'TRY tool Asia/Tokyo "isError":false'
fi
sudo rm -rf "$work"
echo "ok: $name starts"
