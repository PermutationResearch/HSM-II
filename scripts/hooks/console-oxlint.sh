#!/bin/sh
# Run the console's own oxlint config (anti-slop rules included) on the staged
# console files. pre-commit passes repository-relative paths; oxlint must run
# from web/company-console so its config and local plugins resolve.

console="$(git rev-parse --show-toplevel)/web/company-console"
if [ ! -x "$console/node_modules/.bin/oxlint" ]; then
  printf '%s\n' 'console-oxlint: web/company-console/node_modules is missing.' \
    '  Install it: (cd web/company-console && bun install --frozen-lockfile)' >&2
  exit 1
fi

for file do
  shift
  set -- "$@" "${file#web/company-console/}"
done

cd "$console" || exit 1
NODE_OPTIONS='--experimental-strip-types --disable-warning=ExperimentalWarning' \
  exec node ../../scripts/hooks/console-oxlint.mjs "$@"
