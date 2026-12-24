#!/usr/bin/env bash
# Builds, on Linux, the program with a stand-in for the machine (vm.c) and the
# guest program as a plain process. Only for tests, on a machine to throw away.
set -euo pipefail
cd "$(dirname "$0")/.."
export PATH="$HOME/.blood/bin:$PATH"
# The test machines have no xxd.
for f in page/page.html page/page.js page/page.css template/interpreter.py template/tls.py; do
  n=${f#*/}
  n=${n/./_}
  echo "unsigned char ${n}[] = {$(od -An -v -tu1 "$f" | tr -s ' \n' ',' | sed 's/^,//;s/,$//')};"
  echo "unsigned int ${n}_len = $(wc -c <"$f");"
done >native/page.inc
cc -DSTANDIN -O1 -w -fno-builtin -o standin/guest native/guest.c
blood build microvm.main -o microvm
