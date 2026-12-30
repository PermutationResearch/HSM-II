#!/usr/bin/env bash
# Builds known templates with Docker, from the recipes as the program prints
# them, and tries what each holds in a container: no virtual machine is started.
# For a Linux machine that is thrown away; it installs Docker there. The
# program is that of `standin/build.sh`.
#
#   standin/templates.sh base|cuda|ubuntu-systemd|mcp-gateway|code-interpreter-v1|desktop...
set -euo pipefail
cd "$(dirname "$0")/.."
command -v docker >/dev/null || { sudo apt-get update -qq && sudo DEBIAN_FRONTEND=noninteractive apt-get install -y -qq docker.io >/dev/null; }
sudo systemctl start docker 2>/dev/null || { sudo sh -c 'dockerd >/tmp/dockerd.log 2>&1 &'; sleep 8; }
work=$(mktemp -d -p /var/tmp)

build() { # NAME
  mkdir -p "$work/$1"
  ./microvm template "$1" --print >"$work/$1/Dockerfile"
  ./microvm built-in 5 >"$work/$1/mcp-gateway.b64"
  if [ "$1" = cuda ]; then ./microvm built-in 9 >"$work/$1/gpu-check.py"; fi
  # The last lines of a build that fails say why.
  sudo DOCKER_BUILDKIT=0 docker build -t "try-$1" "$work/$1" >"$work/$1.log" 2>&1 || { tail -30 "$work/$1.log"; return 1; }
}
inside() { sudo docker exec box bash -c "$1"; }
said() { # WHAT WANTED COMMAND
  local got
  got=$(inside "$3" 2>&1) || true
  if [[ $got == *"$2"* ]]; then echo "ok: $1"; else
    echo "FAIL: $1: ${got:0:600}"
    bad=1
  fi
}
until_said() { # SECONDS COMMAND
  for _ in $(seq "$1"); do inside "$2" >/dev/null 2>&1 && return 0; sleep 1; done
  echo "FAIL: never: $2"
  bad=1
  return 1
}
# systemd as the first program, which a container needs these for. A machine
# starts it as root, whoever the image's user is.
booted() { sudo docker run -d --name box --user root -v /var/lib/docker --privileged --cgroupns=private --tmpfs /run --tmpfs /run/lock --tmpfs /tmp "try-$1" /sbin/init >/dev/null; }
# With as many files as a machine allows: under Docker's own limit of a thousand
# million, x11vnc spends minutes closing them before it answers.
idle() { sudo docker run -d --name box --ulimit nofile=1024:524288 "try-$1" sleep infinity >/dev/null; }

try_base() {
  idle base
  said "it starts as user, at home" "user /home/user" 'echo "$(whoami) $PWD"'
  said "what e2bdev/base has" Python 'python3 --version && node --version && git --version && curl --version'
}
try_cuda() {
  idle cuda
  said "CUDA defaults" "user /home/user 1" 'echo "$(whoami) $PWD $VMON_GPUS"'
  said "CUDA runtime" loaded "python3 -c 'import ctypes; ctypes.CDLL(\"libcudart.so.13\"); print(\"loaded\")'"
  said "GPU check installed" available 'test -x /usr/local/bin/vmon-gpu-check && echo available'
}
try_ubuntu_systemd() {
  booted ubuntu-systemd
  until_said 60 'test -s /run/vmon-probe'
  said "systemd ran the probe unit" ok 'cat /run/vmon-probe'
  inside '/usr/local/bin/vmon-heartbeat >/dev/null 2>&1 &'
  until_said 20 'test "$(cat /tmp/vmon-heartbeat)" -ge 2'
  said "the heartbeat names its process" heartbeat 'tr "\0" " " </proc/$(cat /tmp/vmon-heartbeat.pid)/cmdline'
}
try_mcp_gateway() {
  booted mcp-gateway
  until_said 90 'sudo docker info' || inside 'sudo journalctl -u docker --no-pager | tail -n 15'
  said "Docker runs a container inside" "Hello from Docker" 'sudo docker run --rm hello-world'
  # A made-up value for this run only.
  local token
  token=try-$(head -c 8 /dev/urandom | od -An -tx1 | tr -d ' \n')
  # As E2B's SDK starts it, with a server of the catalog that needs no secret.
  said "the gateway starts" started "sudo GATEWAY_ACCESS_TOKEN=$token mcp-gateway --config '{\"time\":{}}' && echo started"
  local ask='{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"try","version":"1"}}}'
  local post="curl -s -m 60 -o /tmp/said -w '%{http_code}' -H 'Content-Type: application/json' -H 'Accept: application/json, text/event-stream' -d '$ask' http://127.0.0.1:50005/mcp"
  said "a wrong token is refused" 401 "$post -H 'Authorization: Bearer wrong'"
  said "the right one is answered" serverInfo "$post -H 'Authorization: Bearer $token'; cat /tmp/said"
}
run_code() { # LANGUAGE CODE WANTED
  local body
  body=$(python3 -c 'import json,sys; print(json.dumps({"language": sys.argv[1], "code": sys.argv[2]}))' "$1" "$2")
  said "$1 runs" "$3" "curl -s -m 120 -H 'Content-Type: application/json' -d '$body' http://127.0.0.1:49999/execute"
}
try_code_interpreter_v1() {
  idle code-interpreter-v1
  sudo docker exec -d box sudo /opt/microvm/jupyter.sh
  until_said 120 'curl -sf http://127.0.0.1:49999/health' || { inside 'tail -20 /var/log/code-interpreter.log /var/log/jupyter.log'; return 1; }
  run_code python 'import numpy; print(numpy.arange(4).sum())' '6\n'
  # As the server leaves a sandbox's own variables.
  inside 'sudo mkdir -p /run/e2b && echo "{\"MV_GIVEN\":\"yes\"}" | sudo tee /run/e2b/.E2B_ENVS >/dev/null'
  run_code python 'x = 41' 'end_of_execution'
  run_code python 'x + 1' '"42"'
  # A context made after they were given has them.
  said "a new context has the sandbox's variables" yes "id=\$(curl -s -H 'Content-Type: application/json' -d '{\"language\":\"python\"}' http://127.0.0.1:49999/contexts | jq -r .id); curl -s -m 60 -H 'Content-Type: application/json' -d \"{\\\"context_id\\\":\\\"\$id\\\",\\\"code\\\":\\\"import os; print(os.environ.get('MV_GIVEN'))\\\"}\" http://127.0.0.1:49999/execute"
  run_code javascript 'console.log([1,2,3].map(n => n * 2).join())' '2,4,6'
  run_code r 'cat(sum(1:10))' '55'
  run_code bash 'echo $((6 * 7))' '42'
  run_code java 'System.out.println("jdk " + System.getProperty("java.version"));' 'jdk 11'
  run_code python 'import matplotlib.pyplot as plt; plt.plot([1,2]); plt.show()' '"png"'
}
try_desktop() {
  idle desktop
  # As E2B's desktop package does when a sandbox is made.
  sudo docker exec -d box bash -c 'Xvfb :0 -ac -screen 0 1024x768x24 -nolisten tcp >/tmp/xvfb.log 2>&1'
  until_said 30 'DISPLAY=:0 xdpyinfo'
  sudo docker exec -d box bash -c 'DISPLAY=:0 startxfce4 >/tmp/xfce.log 2>&1'
  until_said 60 'DISPLAY=:0 xdotool search --class xfce4-panel'
  echo "ok: XFCE's panel is on the screen"
  # And as its stream does.
  sudo docker exec -d box bash -c 'x11vnc -display :0 -forever -wait 50 -shared -rfbport 5900 -nopw >/tmp/vnc.log 2>&1'
  sudo docker exec -d box bash -c '/opt/noVNC/utils/novnc_proxy --vnc localhost:5900 --listen 6080 --web /opt/noVNC >/tmp/novnc.log 2>&1'
  until_said 60 'curl -sf http://127.0.0.1:6080/vnc.html'
  until_said 60 'bash -c "echo >/dev/tcp/127.0.0.1/5900"'
  said "noVNC's page" noVNC 'curl -s http://127.0.0.1:6080/vnc.html'
  # The websocket by hand: what follows the handshake is what x11vnc says first.
  said "a VNC greeting over its websocket" "RFB 003" 'python3 - <<"PY"
import base64, os, socket
line = socket.create_connection(("127.0.0.1", 6080), timeout=30)
key = base64.b64encode(os.urandom(16)).decode()
line.sendall(("GET /websockify HTTP/1.1\r\nHost: localhost\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: " + key + "\r\nSec-WebSocket-Protocol: binary\r\n\r\n").encode())
came = b""
while b"RFB 003" not in came:
    more = line.recv(4096)
    if not more: break
    came += more
print(came[-32:])
PY'
  for app in libreoffice firefox-esr google-chrome-stable code gedit; do
    said "$app is there" "." "$app --version 2>&1 | grep -m 1 '[0-9]\\.[0-9]'"
  done
  for app in soffice firefox chrome; do
    local start=$app
    [ "$app" = firefox ] && start=firefox-esr
    # A container has no namespaces for Chrome's own sandbox; a machine has.
    [ "$app" = chrome ] && start="google-chrome-stable --no-first-run --no-sandbox"
    local class=$app
    [ "$app" = soffice ] && class="soffice|libreoffice"
    sudo docker exec -d box bash -c "DISPLAY=:0 $start >/tmp/$app.log 2>&1"
    until_said 90 "DISPLAY=:0 xdotool search --onlyvisible --class '$class'" && echo "ok: $app opens a window" ||
      inside "tail -n 20 /tmp/$app.log; DISPLAY=:0 xdotool search --onlyvisible --name . getwindowclassname %@"
  done
}

# Every known template's user becomes root without a password.
sudo_works() {
  said "its user runs sudo" root '[ "$(id -u)" != 0 ] || exec su user -c "sudo -n whoami"; sudo -n whoami'
}

failed=0
for name; do
  echo "== $name"
  # Each in its own shell, so that a failure stops that one only.
  if (bad=0; build "$name" && { "try_${name//-/_}"; sudo_works; [ "$bad" = 0 ]; }); then echo "template $name: passed"; else
    echo "template $name: FAIL"
    failed=1
  fi
  sudo docker rm -fv box >/dev/null 2>&1 || true
  sudo docker system prune -af >/dev/null 2>&1 || true
done
exit "$failed"
