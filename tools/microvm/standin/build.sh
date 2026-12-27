#!/usr/bin/env bash
# Builds, on Linux, the program with a stand-in for the machine (vm.c) and the
# guest program as a plain process. Only for tests, on a machine to throw away.
set -euo pipefail
cd "$(dirname "$0")/.."
export PATH="$HOME/.blood/bin:$PATH"
bash build-native.sh
cc -DSTANDIN -O1 -w -fno-builtin -o standin/guest native/guest.c
# A fresh package keeps the host-process backend out of the production
# manifest and compiler cache. Never change the real package in place.
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir "$work/standin"
cp ./*.blood package.lock "$work/"
cp -R native "$work/"
cp standin/vm.c "$work/standin/"
sed 's|native/linux_vm.c|standin/vm.c|' package.blood >"$work/package.blood"
out=$PWD/microvm
(cd "$work" && blood build microvm.main -o "$out")
