#!/usr/bin/env bash
# What can be checked without a Mac, on a Linux machine that is thrown away: the
# program and the guest compile for the Mac, `blood test` passes, and the server
# over the stand-in serves the official client. The C and Objective-C of the Mac
# (native/vm.m, native/serve.m for the Mac) are not compiled by this.
set -euo pipefail
cd "$(dirname "$0")/.."
export PATH="$HOME/.blood/bin:$PATH"
command -v clang >/dev/null || { sudo apt-get update -qq && sudo apt-get install -y -qq clang >/dev/null; }
clang --target=aarch64-linux-musl -O2 -Wall -Wno-incompatible-library-redeclaration -ffreestanding -fno-stack-protector -c native/guest.c -o /tmp/guest.o
echo 'guest.c compiles for the guest'
blood build microvm.main --emit ir --target aarch64-apple-darwin --all-errors -o /tmp/ir 2>&1 | grep -v '^ *|' | tail -5
standin/build.sh >/dev/null 2>&1 # also writes native/page.inc
blood test 2>&1 | tail -4
standin/try.sh sdk.mjs admin.mjs sdk.py cli.mjs interpreter.mjs
# The page counts what there is, so it has a server that has seen nothing.
sudo rm -rf /tmp/mv
standin/try.sh page.mjs desktop.mjs
# What of the Mac's suites needs no machine; the others are skipped here.
MICROVM_BIN=$PWD/microvm MV_GUEST=$PWD/standin/guest MICROVM_KERNEL=/bin/true \
  node --test --test-name-pattern='only a caller|the page is|known templates' serve.test.mjs 2>&1 | tail -9
# Several servers as one cluster.
standin/cluster.sh
sudo rm -rf /tmp/mv
standin/try.sh stores.mjs
# Last, as its build installs packages on this machine.
sudo rm -rf /tmp/mv
MV_BUILD_SECONDS=600 standin/try.sh offline.mjs
