#!/bin/sh
# Preserve the directory-list interface; allocate cores across at most two
# package scripts and report every package failure.
script_dir=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd) || exit 1
exec node "$script_dir/service-tests.mjs" "$@"
