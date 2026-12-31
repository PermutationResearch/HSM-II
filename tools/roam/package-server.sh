#!/bin/bash
# The server runs from its installed production JS and built-in plugin sources.
# Keep build tools, native executables, source maps and test APIs out of the app.
set -euo pipefail
cd "$(dirname "$0")"
export COPYFILE_DISABLE=1
/usr/bin/tar -czf "$1" \
  --exclude='*/.bin' --exclude='*/.cache' --exclude='*/.package-lock.json' \
  --exclude='*.map' --exclude='*.d.ts' --exclude='*.d.cts' --exclude='*.d.mts' \
  --exclude='*/@types' --exclude='*/@esbuild' --exclude='*/esbuild/bin' \
  --exclude='*/pi-env/bin' --exclude='*/pi-roam/src/api/v1/testing' \
  --exclude='*/pi-roam/dist/src/api/v1/testing' --exclude='*/pi-roam/examples' \
  --exclude='*/test' --exclude='*/tests' --exclude='*/__tests__' node_modules
