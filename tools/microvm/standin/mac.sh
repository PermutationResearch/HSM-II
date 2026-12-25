#!/usr/bin/env bash
# The official E2B client against real machines, on an Apple Silicon Mac:
#   standin/mac.sh [TEMPLATE...]      (base unless said)
# It builds ./microvm, serves on port 4999 and takes the templates one at a time:
# mac.mjs for `base`, mac-template.mjs for another. It takes the e2b package from
# npm (the version the stand-in uses). The guest kernel and a template are used
# if this Mac has them. MV_DOWNLOAD=1 lets it fetch the kernel and build a
# template that is missing; what it built itself it removes again before the next
# (with the kept steps of builds), unless MV_KEEP=1.
# For `base`, MV_DOWNLOAD=1 also has mac.mjs build a template through the API
# from debian:bookworm-slim (about 28 MB) with vibemon's apt packages (about 45 MB).
set -euo pipefail
cd "$(dirname "$0")/.."
top=$PWD
./build.sh
[ $# -gt 0 ] || set -- base
has() { ./microvm images | awk '{print $1}' | grep -qx "$1"; }
have="$HOME/.local/share/microvm"
if [ "${MV_DOWNLOAD:-}" != 1 ]; then
  [ -e "${MICROVM_KERNEL:-$have/kernel}" ] || ls "$have"/assets/*Image* >/dev/null 2>&1 ||
    { echo "no guest kernel here: MV_DOWNLOAD=1 fetches the pinned one"; exit 1; }
  for name; do
    has "$name" || { echo "no $name template here: MV_DOWNLOAD=1 builds it"; exit 1; }
  done
fi
work=$(mktemp -d)
built=
# What this run built goes, also when it ends early.
remove() {
  [ -n "$built" ] && [ "${MV_KEEP:-}" != 1 ] || return 0
  "$top/microvm" forget "$built" >/dev/null 2>&1 || true
  "$top/microvm" images --remove "$built" || true
  "$top/microvm" images --prune
  built=
}
./microvm serve --port 4999 >"$work/serve.log" 2>&1 &
server=$!
trap 'kill $server; remove; rm -rf "$work"' EXIT
for _ in $(seq 100); do curl -s -o /dev/null http://127.0.0.1:4999/health && break; sleep 0.2; done
cp standin/steps.mjs standin/mac.mjs standin/mac-template.mjs "$work/"
(cd "$work" && npm i e2b@2.68.0 >/dev/null)
export E2B_API_URL=http://127.0.0.1:4999 E2B_SANDBOX_URL=http://127.0.0.1:4999
E2B_API_KEY=$(./microvm key)
export E2B_API_KEY
failed=0
for name; do
  echo "== $name"
  if ! has "$name"; then
    built=$name
    ./microvm template "$name" || { echo "$name: does not build"; failed=1; remove; continue; }
  fi
  if [ "$name" = base ]; then (cd "$work" && node mac.mjs) || failed=1
  else (cd "$work" && node mac-template.mjs "$name") || failed=1
  fi
  remove
done
exit "$failed"
