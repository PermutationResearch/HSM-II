#!/usr/bin/env bash
# Build the private 0.0.26 compiler from a local mirror. The 0.0.23 seed
# must be the guarded installation. No PATH or default changes here.
set -euo pipefail
umask 077
mirror=${1:?Pass the local Blood mirror}
out=${2:?Pass a new staging directory}
rev=5e39bf1df33b6f948a10ad29dc8060682bf0233d
guard="$HOME/.blood/offline-build/offline"
seed="$HOME/.blood/toolchains/v0.0.23/blood"
[[ -x $guard && -x $seed ]] && grep -Fq '/offline-build/offline ' "$seed" || exit 126
[[ $(git -C "$mirror" rev-parse 'v0.0.26^{commit}') == "$rev" ]] || exit 1
mkdir "$out"
out=$(cd "$out" && pwd)
src="$out/compiler"
mkdir "$src"
git -C "$mirror" archive "$rev" std compiler pkg/binfmt pkg/core pkg/diff pkg/verify \
    package.blood LICENSE THIRD-PARTY-NOTICES.md UNICODE-LICENSE.txt | tar -x -C "$src"
cd "$src"
printf 'Workspace {\n    members: ["std", "compiler", "pkg/**"]\n}\n' > workspace.blood
python3 -I - <<'PY'
from pathlib import Path
def change(path, old, new):
    text = path.read_text()
    if text.count(old) != 1:
        raise SystemExit("source changed: " + str(path))
    path.write_text(text.replace(old, new))
change(Path("compiler/diag/telemetry.blood"),
       "call_begin_with(argv, verb, db, branch, live, calls_sink(live), perf_warn_enabled())",
       "CallTelemetry.off()")
# The older seed otherwise moves these vectors instead of borrowing them.
for name in ("jump_thread", "tail_fail"):
    path = Path("compiler/llvm/body", name + ".blood")
    for loop in ("for li in loop_pre.idioms", "for ch in loop_pre.cow_hoists"):
        change(path, loop + " {", loop + ".view_of() {")
PY
export BLOOD_OFFLINE=1 BLOOD_TOOLCHAIN_AUTO=0 BLOOD_CALLS=off
"$seed" build blood.drive.main -o "$out/blood.native"
chmod 600 "$out/blood.native"
"$guard" "$out/blood.native" --version
"$guard" "$out/blood.native" build --std-store "$out/std-store"
cp LICENSE UNICODE-LICENSE.txt THIRD-PARTY-NOTICES.md "$out/"
