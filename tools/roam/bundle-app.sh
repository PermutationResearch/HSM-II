#!/usr/bin/env bash
# Assemble the Pi client and local runtime inside the staged macOS app, before signing.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
app=${1:?expected a staged Blood Terminal.app}
node=${BLOOD_ROAM_NODE:-$here/build/node}
if [[ ! -x "$node" ]]; then node=$(command -v node); fi
"$node" -e 'const [major, minor, patch] = process.versions.node.split(".").map(Number);
  if (major < 26 || major === 26 && (minor < 15 || minor === 15 && patch < 1))
    throw Error("Pi Roam requires Node 26.15.1 or newer");'
codesign --verify --strict "$node"
"$node" "$here/bundle.mjs" "$app/Contents/Resources/roam"
bash "$here/package-server.sh" "$app/Contents/Resources/roam/server.tar.gz"
# Pi compiles its built-in plugins at first use. Keep the exact locked helper
# inside the signed bundle, separate from the cached JavaScript sources.
arch=$("$node" -p 'process.arch')
builder="$here/node_modules/@esbuild/darwin-$arch/bin/esbuild"
codesign --verify --strict "$builder"
cp "$builder" "$app/Contents/MacOS/roam-esbuild"
cp "$node" "$app/Contents/MacOS/roam-node"
