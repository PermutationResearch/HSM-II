#!/usr/bin/env bash
# Exercise the public harness CLI; PostgreSQL and Cargo are external seams.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
HARNESS="${HSM_APPLICATION_SMOKE_UNDER_TEST:-$ROOT/scripts/company-os-application-kernel-smoke.sh}"
WORK="$(mktemp -d "${TMPDIR:-/tmp}/application-smoke-test.XXXXXX")"
trap 'rm -rf "$WORK"' EXIT
mkdir -p "$WORK/scripts" "$WORK/postgres"
cp "$HARNESS" "$WORK/scripts/smoke.sh"
cat > "$WORK/scripts/cargo-reliable.sh" <<'SH'
#!/usr/bin/env bash
printf '%s\n' "$@" > "$HSM_SMOKE_TEST_ARGS"
exit "${HSM_SMOKE_TEST_EXIT:-0}"
SH
cat > "$WORK/postgres/initdb" <<'SH'
#!/usr/bin/env bash
printf '%s\n' "$@" > "$HSM_SMOKE_TEST_PG_ARGS"
SH
cat > "$WORK/postgres/pg_ctl" <<'SH'
#!/usr/bin/env bash
printf '%s\n' "$@" >> "$HSM_SMOKE_TEST_PG_CALLS"
SH
cp "$WORK/postgres/pg_ctl" "$WORK/postgres/psql"
chmod +x "$WORK/postgres/"*
export HSM_TEST_PG_BIN="$WORK/postgres"
export HSM_SMOKE_TEST_ARGS="$WORK/cargo-args"
export HSM_SMOKE_TEST_PG_ARGS="$WORK/pg-args"
export HSM_SMOKE_TEST_PG_CALLS="$WORK/pg-calls"
unset HSM_APPLICATION_ROOT_CODEGEN_UNITS
if ! /bin/bash "$WORK/scripts/smoke.sh" > "$WORK/default.log" 2>&1; then
  cat "$WORK/default.log" >&2
  echo 'Default harness invocation failed before Cargo' >&2
  exit 1
fi
[[ -f "$HSM_SMOKE_TEST_ARGS" ]] || { cat "$WORK/default.log" >&2; echo 'Default harness never invoked Cargo' >&2; exit 1; }
rg -q '^application_kernel_http$' "$HSM_SMOKE_TEST_ARGS"
cluster="$(sed -n '2p' "$HSM_SMOKE_TEST_PG_ARGS")"
[[ ! -e "$(dirname "$cluster")" ]] || { echo 'Harness did not remove its disposable cluster' >&2; exit 1; }
set +e
HSM_SMOKE_TEST_EXIT=37 HSM_APPLICATION_ROOT_CODEGEN_UNITS=16 /bin/bash "$WORK/scripts/smoke.sh" > "$WORK/failure.log" 2>&1
status=$?
set -e
[[ "$status" == 37 ]] || { cat "$WORK/failure.log" >&2; echo "Cargo failure was not propagated: $status" >&2; exit 1; }
rg -q '^profile.test.package.hyper-stigmergy.codegen-units=16$' "$HSM_SMOKE_TEST_ARGS"
cluster="$(sed -n '2p' "$HSM_SMOKE_TEST_PG_ARGS")"
[[ ! -e "$(dirname "$cluster")" ]] || { echo 'Failed harness did not clean up its cluster' >&2; exit 1; }
echo 'Application smoke harness default, override, cleanup, and failure propagation passed'
