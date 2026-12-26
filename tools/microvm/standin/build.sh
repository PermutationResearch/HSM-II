#!/usr/bin/env bash
# Builds, on Linux, the program with a stand-in for the machine (vm.c) and the
# guest program as a plain process. Only for tests, on a machine to throw away.
set -euo pipefail
cd "$(dirname "$0")/.."
export PATH="$HOME/.blood/bin:$PATH"
# The test machines have no xxd.
for f in page/page.html page/page.js page/page.css template/code-interpreter.Dockerfile template/tls.py template/uefi.sh template/desktop.Dockerfile template/cuda.Dockerfile template/gpu-check.py; do
  n=${f#*/}
  n=${n//[.-]/_}
  echo "unsigned char ${n}[] = {$(od -An -v -tu1 "$f" | tr -s ' \n' ',' | sed 's/^,//;s/,$//')};"
  echo "unsigned int ${n}_len = $(wc -c <"$f");"
done >native/page.inc
# The sources of the template mcp-gateway, packed, as text.
packed=$(mktemp)
tar -czf - --exclude=__pycache__ -C template mcp-gateway | base64 >"$packed"
{
  echo "unsigned char mcp_gateway_b64[] = {$(od -An -v -tu1 "$packed" | tr -s ' \n' ',' | sed 's/^,//;s/,$//')};"
  echo "unsigned int mcp_gateway_b64_len = $(wc -c <"$packed");"
} >>native/page.inc
rm "$packed"
cc -DSTANDIN -O1 -w -fno-builtin -o standin/guest native/guest.c
blood build microvm.main -o microvm
