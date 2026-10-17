#!/bin/sh
# Runs `npm test` in each package directory given, when its package.json
# defines one. scripts/check-before-push.sh passes the services/* packages a
# branch touched; run it by hand the same way:
#
#   sh scripts/service-tests.sh services/companyos-durable services/executor
#
# A package with dependencies but no node_modules fails with the install
# command, as the push typecheck does. Exit 0 when every suite passed.

status=0
for dir do
  [ -f "$dir/package.json" ] || continue
  shape=$(node -e '
    const p = require(require("node:path").resolve(process.argv[1], "package.json"));
    const deps = Object.keys({ ...p.dependencies, ...p.devDependencies }).length;
    process.stdout.write(`${p.scripts && p.scripts.test ? "test" : "none"} ${deps ? "deps" : "nodeps"}`);
  ' "$dir") || { status=1; continue; }
  [ "${shape% *}" = test ] || continue
  printf '\n== %s tests (npm test)\n' "$dir"
  if [ "${shape#* }" = deps ] && [ ! -d "$dir/node_modules" ]; then
    printf '%s has no node_modules. Install it: npm --prefix %s ci\n' "$dir" "$dir" >&2
    status=1
    continue
  fi
  npm --prefix "$dir" test || status=1
done
exit "$status"
