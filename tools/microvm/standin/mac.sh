#!/usr/bin/env bash
# The official E2B client against real machines, on an Apple Silicon Mac:
#   standin/mac.sh
# It builds ./microvm, serves on port 4999 and runs mac.mjs. It takes the e2b
# package from npm (the version the stand-in uses). The kernel and the base image
# are used if this Mac has them; MV_DOWNLOAD=1 lets it get them otherwise: the
# pinned guest kernel, and for the base image debian:bookworm-slim from Docker Hub
# and a few apt packages.
# With MV_DOWNLOAD=1 mac.mjs also builds a template through the API from
# debian:bookworm-slim (about 28 MB) with vibemon's apt packages (about 45 MB).
set -euo pipefail
cd "$(dirname "$0")/.."
top=$PWD
./build.sh
have="$HOME/.local/share/microvm"
if [ "${MV_DOWNLOAD:-}" != 1 ]; then
  [ -e "${MICROVM_KERNEL:-$have/kernel}" ] || ls "$have"/assets/*kernel* >/dev/null 2>&1 ||
    { echo "no guest kernel here: MV_DOWNLOAD=1 fetches the pinned one"; exit 1; }
  ./microvm images | grep -qw base ||
    { echo "no base image here: MV_DOWNLOAD=1 builds it (debian:bookworm-slim and apt packages)"; exit 1; }
fi
work=$(mktemp -d)
./microvm serve --port 4999 >"$work/serve.log" 2>&1 &
server=$!
trap 'kill $server; rm -rf "$work"' EXIT
for _ in $(seq 100); do curl -s -o /dev/null http://127.0.0.1:4999/health && break; sleep 0.2; done
cp standin/steps.mjs standin/mac.mjs "$work/"
cd "$work"
npm i e2b@2.68.0 >/dev/null
export E2B_API_URL=http://127.0.0.1:4999 E2B_SANDBOX_URL=http://127.0.0.1:4999
E2B_API_KEY=$("$top/microvm" key) node mac.mjs
