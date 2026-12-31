#!/usr/bin/env bash
# On a Linux machine that is thrown away afterwards: builds the stand-in, starts
# the server over it, installs the official e2b package and runs `standin/$1`
# against this server (or several such files in turn). Its key is one the server made for this run.
set -euo pipefail
cd "$(dirname "$0")/.."
top=$PWD
[ -n "${MV_BUILT:-}" ] || standin/build.sh 2>&1 | grep -v '^ *|'
export MICROVM_HOME=/tmp/mv MV_GUEST=$top/standin/guest MICROVM_KERNEL=/bin/true
# An image that no machine boots: the stand-in only copies it.
mkdir -p $MICROVM_HOME/images/base
echo '{"of":"stand-in","key":"x","env":[],"folder":"","user":"","entry":[],"command":[]}' >$MICROVM_HOME/images/base/about.json
echo disk >$MICROVM_HOME/images/base/disk
chmod 700 $MICROVM_HOME
# Four processors for the guest to take out and put back; the first has no switch.
mkdir -p /tmp/cpus/cpu1 /tmp/cpus/cpu2 /tmp/cpus/cpu3
for n in 1 2 3; do echo 1 >/tmp/cpus/cpu$n/online; done
export MV_CPUS=/tmp/cpus
# Control groups for the machines' programs, to be frozen in.
export MV_CGROUP=/sys/fs/cgroup/mv-standin
# Not where a test has the top group stand for the machines' own (owninit.sh).
[ -n "${MV_CGROUP_TOP:-}" ] || sudo mkdir -p $MV_CGROUP
# A test that puts a program here gets it as the init of its machines.
export MV_INIT=/tmp/fake-init
# Where the sizes that balloons are asked for go.
export MV_BALLOON=/tmp/balloon
# A build ends after this many seconds here, not after vibemon's hour.
export MV_BUILD_SECONDS=${MV_BUILD_SECONDS:-60}
# Sandboxes may reach this computer's own address, for the tests of UDP and
# pings, and the server may ping.
inside=$(hostname -I | cut -d' ' -f1)
export MICROVM_EGRESS_INTERNAL_ALLOW="$inside/32"
sudo sysctl -qw net.ipv4.ping_group_range='0 2147483647'
# A host of this computer for the tests of header rules: upstream.test on port
# 443, with a certificate the server is told to trust besides the system's.
# Scope test records to the server. Guests must go through MicroVM DNS
# even though this Linux stand-in normally shares the host filesystem.
hosts=$(mktemp -d)
trap 'rm -f "$hosts/client" "$hosts/server"; rmdir "$hosts"' EXIT
cp /etc/hosts "$hosts/client"
cp "$hosts/client" "$hosts/server"
echo "$inside upstream.test allowed.test blocked.test headers.test" >> "$hosts/server"
sudo sysctl -qw net.ipv4.ip_unprivileged_port_start=443
openssl req -x509 -newkey rsa:2048 -nodes -days 2 -subj /CN=upstream.test -addext "subjectAltName=DNS:upstream.test,DNS:allowed.test,DNS:blocked.test,DNS:headers.test,IP:$inside" -keyout /tmp/upstream.key -out /tmp/upstream.crt 2>/dev/null
cat /etc/ssl/certs/ca-certificates.crt /tmp/upstream.crt >/tmp/authorities.pem
# As root, as the guest changes to the user it is asked for.
sudo env MV_GUEST_HOSTS="$hosts/client" SSL_CERT_FILE=/tmp/authorities.pem MICROVM_EGRESS_INTERNAL_ALLOW=$MICROVM_EGRESS_INTERNAL_ALLOW MICROVM_HOME=$MICROVM_HOME MV_GUEST=$MV_GUEST MICROVM_KERNEL=$MICROVM_KERNEL MV_CPUS=$MV_CPUS MV_CGROUP=$MV_CGROUP MV_CGROUP_TOP=${MV_CGROUP_TOP:-} MV_INIT=$MV_INIT MV_BALLOON=$MV_BALLOON MV_BUILD_SECONDS=$MV_BUILD_SECONDS MICROVM_S3_COPY_BYTES=${MICROVM_S3_COPY_BYTES:-} MICROVM_S3_MOUNTS_ALLOW_PRIVATE=${MICROVM_S3_MOUNTS_ALLOW_PRIVATE:-} \
  unshare --mount sh -ec 'mount --bind "$1" /etc/hosts; exec "$2" serve --port 4999' _ "$hosts/server" "$top/microvm" >/tmp/serve.log 2>&1 &
for i in $(seq 50); do curl -s -o /dev/null http://127.0.0.1:4999/health && break; sleep 0.2; done
mkdir -p /tmp/sdk && cp standin/*.mjs /tmp/sdk/ && cd /tmp/sdk
if [ "${MV_SDK_PREINSTALLED:-}" = 1 ]; then
  node -e 'if (require("./node_modules/e2b/package.json").version !== "2.68.0") process.exit(1)'
else
  npm i --no-audit --no-fund e2b@2.68.0 >/dev/null 2>&1
fi
# And E2B's Python package and command line, when asked for.
case "$*" in *.py*)
  cp "$top"/standin/*.py /tmp/sdk/
  if ! python3 -m venv /tmp/py >/dev/null 2>&1; then
    sudo apt-get update -qq && sudo apt-get install -qqy python3-venv >/dev/null
    rm -rf /tmp/py && python3 -m venv /tmp/py
  fi
  /tmp/py/bin/pip install -q e2b==2.68.1 >/dev/null
  ;;
esac
# The page is driven in a browser.
case "$*" in *page.mjs*)
  npm i playwright@1 >/dev/null 2>&1
  npx playwright install --with-deps chromium >/dev/null 2>&1
  ;;
esac
# QEMU's tools are a real client of the network block device protocol.
case "$*" in *admin.mjs*)
  command -v qemu-io >/dev/null && command -v setfattr >/dev/null && command -v zstd >/dev/null || { sudo apt-get update -qq && sudo apt-get install -qqy qemu-utils attr zstd >/dev/null; }
  ;;
esac
case "$*" in *cli.mjs*) command -v e2b >/dev/null || sudo npm i -g @e2b/cli@2.26.2 >/dev/null 2>&1 ;; esac
export MICROVM_BIN="$top/microvm"
export E2B_API_URL=http://127.0.0.1:4999 E2B_SANDBOX_URL=http://127.0.0.1:4999 E2B_VOLUME_API_URL=http://127.0.0.1:4999
E2B_API_KEY=$(sudo env MICROVM_HOME=$MICROVM_HOME "$top/microvm" key)
export E2B_API_KEY
ADMIN_KEY=$(sudo env MICROVM_HOME=$MICROVM_HOME "$top/microvm" key --admin)
export ADMIN_KEY
# A second team, which may have one sandbox at a time.
TEAM_ID=$(sudo env MICROVM_HOME=$MICROVM_HOME "$top/microvm" team create acme 1)
TEAM_KEY=$(sudo env MICROVM_HOME=$MICROVM_HOME "$top/microvm" team key "$TEAM_ID" ci)
export TEAM_ID TEAM_KEY
# Made up for this run.
USER_PASSWORD=$(head -c 12 /dev/urandom | od -An -tx1 | tr -d ' \n')
sudo env MICROVM_HOME=$MICROVM_HOME MICROVM_PASSWORD="$USER_PASSWORD" "$top/microvm" user create a@example.test "$TEAM_ID"
export USER_PASSWORD
# Every file runs, and a failure in any makes this end with one.
failed=0
for file in "$@"; do
  case $file in
  admin.mjs|page.mjs)
    timeout 500 node "$file" | node "$top/../ci/standin.mjs" "$file" || failed=1 ;;
  *.py) timeout 500 /tmp/py/bin/python "$file" || { echo "exit $?"; failed=1; } ;;
  *) timeout 500 node "$file" || { echo "exit $?"; failed=1; } ;;
  esac
done
echo '--- server log'; tail -20 /tmp/serve.log
# An E2B launcher may have the guest's path in its shell command. Match
# executable files only, including guests left behind when the server died.
sudo bash -c '
  for exe in /proc/[0-9]*/exe; do
    if [[ $exe -ef $1 || $exe -ef $2 ]]; then
      pid=${exe#/proc/}
      kill -KILL "${pid%/exe}" 2>/dev/null || true
    fi
  done
' _ "$top/microvm" "$MV_GUEST"
exit "$failed"
