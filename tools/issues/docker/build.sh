#!/bin/sh
# Builds our three programs for Linux into docker/bin, which the image copies.
# Run it on Linux with Blood installed; then `docker compose build`.
set -eu
cd "$(dirname "$0")"
here=$PWD
mkdir -p bin
for part in checkout agent issues; do
  (cd "../../$part" && blood pkg fetch >/dev/null && blood build -o "$here/bin/$part")
done
mv bin/agent bin/code-agent
