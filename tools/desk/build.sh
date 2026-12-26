#!/usr/bin/env bash
# Blood 0.0.19 accepts system headers under /usr/include. Debian links
# some of them to /usr/lib/linux/uapi. Keep the originals on the host.
set -euo pipefail
cd "$(dirname "$0")"
if (( $# == 0 )); then set -- build -o desk; fi
if [[ $(uname -s) != Linux || ! -d /usr/lib/linux/uapi ]]; then exec blood "$@"; fi
headers=$(mktemp -d)
trap 'rm -rf "$headers"' EXIT
cp -a /usr/include "$headers/include"
(
  cd /usr/include
  find . -type l -lname '*/lib/linux/uapi/*' -exec \
    cp --parents --remove-destination -rL -t "$headers/include" {} +
)
bwrap --die-with-parent --bind / / --dev /dev --ro-bind "$headers/include" /usr/include -- blood "$@"
