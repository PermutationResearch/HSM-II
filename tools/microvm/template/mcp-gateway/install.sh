#!/bin/sh
# Docker, docker/mcp-gateway and the gateway, in the image of the template
# `mcp-gateway`. Run as root from the folder that holds it. See SOURCE.md.
set -eu
here=$(cd "$(dirname "$0")" && pwd)

. /etc/os-release
case "$ID ${ID_LIKE:-}" in
  *ubuntu*) distro=ubuntu ;;
  *debian*) distro=debian ;;
  *) echo "unsupported distro: $ID" >&2; exit 1 ;;
esac
codename="${UBUNTU_CODENAME:-${VERSION_CODENAME:-}}"
arch="$(dpkg --print-architecture)"
export DEBIAN_FRONTEND=noninteractive
apt-get update
apt-get install -y --no-install-recommends ca-certificates curl gnupg iptables git python3 python3-venv systemd systemd-sysv dbus sudo procps
install -m 0755 -d /etc/apt/keyrings
curl -fsSL "https://download.docker.com/linux/$distro/gpg" -o /etc/apt/keyrings/docker.asc
chmod a+r /etc/apt/keyrings/docker.asc
echo "deb [arch=$arch signed-by=/etc/apt/keyrings/docker.asc] https://download.docker.com/linux/$distro $codename stable" \
  > /etc/apt/sources.list.d/docker.list
apt-get update
apt-get install -y --no-install-recommends docker-ce docker-ce-cli containerd.io
rm -rf /var/lib/apt/lists/*
mkdir -p /etc/docker
printf '{\n  "storage-driver": "overlay2",\n  "log-driver": "local"\n}\n' > /etc/docker/daemon.json
if command -v systemctl >/dev/null; then systemctl enable docker.service containerd.service; fi

arch="$(dpkg --print-architecture)"
case "$arch" in
  arm64) sum=75e9f9df92355bab788a057b4d59308abd73473f7db209cd22df03456978b70c ;;
  amd64) sum=8cdd121b87e1afe11e66dfa89ef3bd05433c0389cf27399de70fd3ef0c6434e9 ;;
  *) echo "unsupported architecture: $arch" >&2; exit 1 ;;
esac
curl -fsSL -o /tmp/docker-mcp.tgz \
  "https://github.com/docker/mcp-gateway/releases/download/v0.44.1/docker-mcp-linux-$arch.tar.gz"
echo "$sum  /tmp/docker-mcp.tgz" | sha256sum -c -
mkdir -p /usr/libexec/docker/cli-plugins
tar -xzf /tmp/docker-mcp.tgz -C /usr/libexec/docker/cli-plugins docker-mcp
rm /tmp/docker-mcp.tgz
docker mcp version

mkdir -p /opt/mcp-gateway/src
cp -r "$here/mcp_gateway" "$here/pyproject.toml" /opt/mcp-gateway/src/

python3 -m venv /opt/mcp-gateway/venv
/opt/mcp-gateway/venv/bin/pip install --no-cache-dir --disable-pip-version-check /opt/mcp-gateway/src
ln -sf /opt/mcp-gateway/venv/bin/mcp-gateway /usr/local/bin/mcp-gateway
mkdir -p /opt/mcp-gateway/share /root/.docker/mcp/catalogs /etc/mcp-gateway /var/log/mcp-gateway
chmod 700 /etc/mcp-gateway
curl -fsSL -o /opt/mcp-gateway/share/mcp-server.json "https://raw.githubusercontent.com/e2b-dev/E2B/df6c368152b067512702fc677952c0fc4e13c2f0/spec/mcp-server.json"
echo "3d9a8ff53c88dbd225062e8abd520ebd6aa253c4d3047d288bcef75726e1bc93  /opt/mcp-gateway/share/mcp-server.json" | sha256sum -c -
curl -fsSL -o /root/.docker/mcp/catalogs/docker-mcp.yaml "https://desktop.docker.com/mcp/catalog/v3/catalog.yaml"
mcp-gateway --help >/dev/null

useradd --create-home --shell /bin/bash user
echo 'user ALL=(ALL) NOPASSWD:ALL' >/etc/sudoers.d/user
