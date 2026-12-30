#!/usr/bin/env bash
# Run from tools/abhost after building ./abhost. Verification alone does not extract or execute.
set -euo pipefail
umask 077
mode=${1:-run}
if [[ "$mode" != "--verify-only" ]]; then
  [[ "$mode" == run && "$(uname -s)" == Linux && "$(uname -m)" == x86_64 ]] || exit 2
  test -x ./abhost
fi
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
python3 - "$work" "$mode" <<'PY'
import hashlib, json, pathlib, sys, urllib.parse, urllib.request
work = pathlib.Path(sys.argv[1])
version = "0.2.10"
digest = "1e57dc42d82be11c8baa4a00ce97ddda06cdcb7e3e42f6c60dacfb602d2c0302"
size = 173572921
def fetch(address, expected_host):
    def verify(url):
        parts = urllib.parse.urlsplit(url)
        if parts.scheme != "https" or parts.netloc != expected_host:
            raise SystemExit("unexpected ABKit download origin")
    verify(address)
    try:
        request = urllib.request.Request(address, headers={"User-Agent": "abhost-client-release-check/0.1"})
        response = urllib.request.urlopen(request, timeout=120)
    except Exception as exc:
        raise SystemExit("ABKit download failed: " + type(exc).__name__) from None
    verify(response.url)
    return response
with fetch("https://build.stencil.so/api/products/abkit/versions/" + version + "/linux-x86_64", "build.stencil.so") as response:
    release = json.load(response)
if (release["build"]["version"] != version or release["build"]["commit"] != "adbbe097577bbdc839f535158445ab7517badac1"
        or release["file"]["name"] != "abkit-0.2.10-linux-x64.tar.gz"
        or release["file"]["sha256"] != digest or release["file"]["size"] != size):
    raise SystemExit("unexpected ABKit release metadata")
total = 0
sha = hashlib.sha256()
dest = "/dev/null" if sys.argv[2] == "--verify-only" else work/"archive.tar.gz"
with fetch(release["download"], "dl.stencil.so") as response, open(dest, "wb") as out:
    while chunk := response.read(1024*1024):
        total += len(chunk)
        if total > size:
            raise SystemExit("oversized ABKit archive")
        sha.update(chunk)
        out.write(chunk)
if total != size or sha.hexdigest() != digest:
    raise SystemExit("ABKit archive size or checksum mismatch")
print("ABKit", version, "linux-x86_64 verified", sha.hexdigest())
PY
if [[ "$mode" == "--verify-only" ]]; then exit 0; fi
tar --no-same-owner --no-same-permissions -xzf "$work/archive.tar.gz" -C "$work"
test -x "$work/abkit/ABHost"
env -i PATH="$PATH" HOME="$work" TMPDIR="$work" ABHOST_BIN="$work/abkit/ABHost" node --test abhost.test.mjs
