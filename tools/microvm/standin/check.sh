#!/usr/bin/env bash
# What can be checked without a Mac, on a Linux machine that is thrown away: the
# program and the guest compile for the Mac, `blood test` passes, and the server
# over the stand-in serves the official clients. The C and Objective-C of the Mac
# (native/vm.m, native/serve.m for the Mac) are not compiled by this.
#
# `standin/check.sh PART...` checks only those parts: `server`, `clients`,
# `build` and `stores`, which make up a run without parts; `provision`, which
# makes real Debian, Alpine, Fedora and Arch trees ready; and `templates`, `interpreter` and
# `desktop`, which build the known templates with Docker and try them. Each
# takes its own machine's time; all of them on one machine are
# too long for some runners, and `standin/all.sh` runs each on its own. The
# last line of a part says that it ran to its end. On short-lived machines,
# split server into sdk and admin, and clients into cli, page and s3real.
set -uo pipefail
cd "$(dirname "$0")/.." || exit 2
export PATH="$HOME/.blood/bin:$PATH"
[[ $(uname) == Linux ]] || { echo "Requires disposable Linux" >&2; exit 2; }

failed=()
run() {
  echo "== $*"
  "$@" || failed+=("$*")
}

guest_compiles() {
  clang --target=aarch64-linux-musl -O2 -Wall -Wno-incompatible-library-redeclaration -ffreestanding -fno-stack-protector -c native/guest.c -o /tmp/guest.o
}
mac_code() { blood build microvm.main --emit ir --target aarch64-apple-darwin --all-errors -o /tmp/ir 2>&1 | grep -v '^ *|' | tail -5; }
unit_tests() { blood test 2>&1 | tail -4; }
# What of the Mac's suites needs no machine; the others are skipped here.
mac_suites() {
  MICROVM_BIN=$PWD/microvm MV_GUEST=$PWD/standin/guest MICROVM_KERNEL=/bin/true \
    node --test --test-name-pattern='only a caller|the page is|known templates|serve settings|sandbox logs|retired history|lifecycle reads' serve.test.mjs 2>&1 | tail -9
}
# A test that counts what there is needs a server that has seen nothing.
fresh() { sudo rm -rf /tmp/mv; }

[ $# -gt 0 ] || set -- server clients build stores
command -v clang >/dev/null || { sudo apt-get update -qq && sudo apt-get install -y -qq clang >/dev/null; }
standin/build.sh || { echo "the stand-in does not build"; exit 2; }
# This invocation owns the build, including native/page.inc and standin/guest.
export MV_BUILT=1
for part; do
  before=${#failed[@]}
  # A part on the machine of an earlier one does not find what that left.
  fresh || exit 2
  case $part in
    server)
      run standin/try.sh sdk.mjs admin.mjs
      ;;
    sdk|admin)
      run standin/try.sh "$part.mjs"
      ;;
    clients|cli|page|s3real)
      for client in cli page s3real; do
        [[ $part == clients || $part == "$client" ]] || continue
        case $client in
          cli) run standin/try.sh sdk.py cli.mjs ;;
          page)
            run node --test terminal.test.mjs
            run standin/try.sh page.mjs
            ;;
          s3real) run env MICROVM_S3_COPY_BYTES=5242880 MICROVM_S3_MOUNTS_ALLOW_PRIVATE=1 standin/try.sh s3real.mjs ;;
        esac
        [[ $part != clients || $client == s3real ]] || fresh || exit 2
      done
      ;;
    build)
      run guest_compiles
      run mac_code
      run unit_tests
      # The guest's zstd decoder against the real zstd's.
      run standin/zstd.sh
      run mac_suites
      # Several servers as one cluster.
      run standin/cluster.sh
      # Freeze and thaw beside a real systemd, in a container.
      run standin/owninit.sh
      ;;
    stores)
      run standin/try.sh stores.mjs
      # Last, as its build installs packages on this machine.
      fresh || exit 2
      run env MV_BUILD_SECONDS=600 standin/try.sh offline.mjs
      ;;
    provision)
      run sudo standin/provision.sh
      ;;
    templates)
      run standin/templates.sh base ubuntu-systemd mcp-gateway
      ;;
    interpreter)
      run standin/templates.sh code-interpreter-v1
      ;;
    desktop)
      run standin/templates.sh desktop
      ;;
    *) echo "there is no part '$part'"; exit 2 ;;
  esac
  if [ ${#failed[@]} -eq "$before" ]; then
    echo "part $part: ran to its end, all passed"
  else
    echo "part $part: ran to its end, FAILED: ${failed[*]:$before}"
  fi
done
[ ${#failed[@]} -eq 0 ]
