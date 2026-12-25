#!/usr/bin/env bash
# Runs the stand-in inside a container whose first program is systemd, with a
# control group tree of its own, and `owninit.mjs` against it: what /freeze does
# for an image with an init. For a Linux machine that is thrown away; it
# installs Docker there. The program is that of `standin/build.sh`.
set -euo pipefail
cd "$(dirname "$0")/.."
command -v docker >/dev/null || { sudo apt-get update -qq && sudo DEBIAN_FRONTEND=noninteractive apt-get install -y -qq docker.io >/dev/null; }
sudo systemctl start docker 2>/dev/null || { sudo sh -c 'dockerd >/tmp/dockerd.log 2>&1 &'; sleep 8; }
# The same system as this machine, so that what was built here runs there, and
# with this machine's Node.
. /etc/os-release
node=$(dirname "$(dirname "$(readlink -f "$(command -v node)")")")
work=$(mktemp -d -p /var/tmp)
cat >"$work/Dockerfile" <<END
FROM $ID:$VERSION_CODENAME
RUN apt-get update && apt-get install -y -qq systemd systemd-sysv dbus sudo curl openssl procps hostname ca-certificates util-linux >/dev/null
RUN useradd --create-home --uid 1000 user
END
sudo DOCKER_BUILDKIT=0 docker build -t owninit "$work" >"$work/build.log" 2>&1 || { tail -20 "$work/build.log"; exit 1; }
trap 'sudo docker rm -fv own >/dev/null 2>&1 || true' EXIT
sudo docker run -d --name own --privileged --cgroupns=private --tmpfs /run --tmpfs /run/lock \
  -v "$PWD:/mv" -v "$node:/node:ro" owninit /sbin/init >/dev/null
for _ in $(seq 60); do sudo docker exec own systemctl is-active -q basic.target 2>/dev/null && break; sleep 1; done
sudo docker exec own systemd-run --quiet --unit=mv-tick sh -c 'while :; do echo >>/tmp/service-ticks; sleep 0.1; done'
sudo docker exec own bash -c 'export PATH=/node/bin:$PATH; cd /mv && MV_BUILT=1 MV_CGROUP_TOP=/sys/fs/cgroup standin/try.sh owninit.mjs'
