#!/usr/bin/env bash
# What can be checked without a Mac, on a Linux machine that is thrown away: the
# program type-checks for the Mac, its tests pass, and the device tree it builds
# is read by dtc. Nothing here starts a machine.
set -euo pipefail
cd "$(dirname "$0")"
export PATH="$HOME/.blood/bin:$PATH"
command -v dtc >/dev/null || { sudo apt-get update -qq && sudo apt-get install -y -qq device-tree-compiler >/dev/null; }
blood build vmm.main --emit ir --target aarch64-apple-darwin --all-errors -o /tmp/vmm-ir >/dev/null
echo 'vmm compiles for the Mac'
blood test --show-output >/tmp/tests 2>&1 || { grep -v tree: /tmp/tests; exit 1; }
grep -a '^ok ' /tmp/tests
grep -ao 'tree:[0-9a-f]*' /tmp/tests | head -1 | cut -c6- | python3 -c 'import sys; open("tree.dtb", "wb").write(bytes.fromhex(sys.stdin.read().strip()))'
dtc -I dtb -O dts tree.dtb >/tmp/tree.dts
rm tree.dtb
grep -c 'compatible' /tmp/tree.dts
grep -q 'bootargs = "console=ttyS0 x"' /tmp/tree.dts
grep -q 'reg = <0x00 0x80000000 0x00 0x20000000>' /tmp/tree.dts
grep -q 'reg = <0x00 0x8000000 0x00 0x10000 0x00 0x80a0000 0x00 0x20000>' /tmp/tree.dts
echo 'dtc reads the device tree'
