#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
fixture="$(mktemp -d)"
trap 'rm -rf "$fixture"' EXIT
fakebin="$fixture/bin"
mkdir -p "$fakebin"

run_guard() {
  PATH="$fakebin:/usr/bin:/bin" \
    HSM_COMPANY_OS_DATABASE_URL="postgres://fixture.invalid/test" \
    HSM_SACRED_LOOPS_PREFLIGHT_ONLY=1 \
    bash "$ROOT/scripts/company-os-sacred-loops.sh"
}

if run_guard >/dev/null 2>&1; then
  echo "expected a missing psql binary to fail closed" >&2
  exit 1
fi

cat >"$fakebin/psql" <<'SH'
#!/usr/bin/env bash
case "${HSM_TEST_PSQL_MODE:-zero}" in
  error) exit 1 ;;
  invalid) printf 'not-a-count\n' ;;
  production) printf '2\n' ;;
  zero) printf '0\n' ;;
esac
SH
chmod +x "$fakebin/psql"

for mode in error invalid production; do
  if HSM_TEST_PSQL_MODE="$mode" run_guard >/dev/null 2>&1; then
    echo "expected psql mode $mode to fail closed" >&2
    exit 1
  fi
done
HSM_TEST_PSQL_MODE=zero run_guard >/dev/null

if PATH="$fakebin:/usr/bin:/bin" \
  HSM_COMPANY_OS_DB_NAME='unsafe-name;DROP_DATABASE' \
  bash "$ROOT/scripts/company_os_postgres_local.sh" >/dev/null 2>&1; then
  echo "expected an unsafe database name to be rejected before SQL execution" >&2
  exit 1
fi

echo "company-os sacred-loop database guards: ok"
