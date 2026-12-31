#!/bin/bash
# Build and test against an offline checkout of the official HTTP package.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
repo=${1:?Pass a local Blood Git repository with the v0.0.26 tag}
out=${2:?Pass a fresh workspace directory}
binary=${3:?Pass the output executable path}
case "$binary" in /*) ;; *) binary="$PWD/$binary" ;; esac
rev=5e39bf1df33b6f948a10ad29dc8060682bf0233d
test "$(git -C "$repo" rev-parse 'refs/tags/v0.0.26^{commit}')" = "$rev" || {
    echo "Expected Blood v0.0.26 at $rev" >&2
    exit 1
}
mkdir "$out"
git -C "$repo" archive "$rev" pkg/{html,http,schedule,tls,verify,bsqlite,sql} | tar -xf - -C "$out"
cat > "$out/workspace.blood" <<'WORK'
Workspace {
    toolchain: "0.0.26"
    members: ["jobs", "pkg/html", "pkg/http", "pkg/schedule", "pkg/tls", "pkg/tls/io", "pkg/verify", "pkg/bsqlite", "pkg/sql", "pkg/sql/sqlite"]
}
WORK
mkdir "$out/jobs"
cp "$here"/*.blood "$out/jobs/"
python3 -I "$here/configure.py" "$out"
python3 -I "$here/reactor.py" "$out"
cd "$out"
export BLOOD_TOOLCHAIN=0.0.26 BLOOD_CALLS=off BLOOD_OFFLINE=1 BLOOD_TOOLCHAIN_AUTO=0
blood --version | grep -F "blood 0.0.26 "
blood check jobs/
blood test jobs/
blood build jobs.main --release -o "$binary"
