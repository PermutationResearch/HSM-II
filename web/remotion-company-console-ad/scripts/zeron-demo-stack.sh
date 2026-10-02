#!/usr/bin/env bash
# Isolated Company OS backend for recording ZERON footage (V13 of the explainer).
#
#   bash scripts/zeron-demo-stack.sh up      # provision + migrate + boot on :3947
#   bash scripts/zeron-demo-stack.sh env     # print the exports ZERON / the seeder need
#   bash scripts/zeron-demo-stack.sh down    # stop, drop the database and its logins
#
# Nothing here touches the operator's company: a separate database
# (hsm_company_os_video_demo) with its own five NOINHERIT lane logins, its own
# HSMII_HOME, and no workers (hsm_console only; company-os-up.sh is not used, so
# no beads outbox executor or agent chat worker runs). All five lane URLs are
# set explicitly and printed before migrating (see the lane-isolation lesson:
# overriding one URL still migrates the shared database).
# Provisioning mirrors scripts/check-committed-tree-starts.sh.
set -euo pipefail

REPO="$(cd "$(dirname "$0")/../../.." && pwd)"
STATE="${ZERON_DEMO_STATE:-$HOME/.hsmii-video-demo}"
PG_BASE="${ZERON_DEMO_PG_BASE:-postgres://hsm:hsm@127.0.0.1:5432}"
PSQL="${PSQL:-$(command -v psql || ls /opt/homebrew/Cellar/postgresql@16/*/bin/psql | head -1)}"
DB="hsm_company_os_video_demo"
PORT="${ZERON_DEMO_PORT:-3947}"   # not 3847: other sessions' Company OS tools expect the real backend there
CONSOLE="${ZERON_DEMO_CONSOLE:-$REPO/target/debug/hsm_console}"
CAPS=(migration_owner runtime executor reconciler readonly)

adm() { "$PSQL" "$PG_BASE/postgres" -q -v ON_ERROR_STOP=1 -c "$1"; }
admdb() { "$PSQL" "$PG_BASE/$DB" -q -v ON_ERROR_STOP=1 -c "$1"; }

down() {
  if [[ -f "$STATE/console.pid" ]]; then kill "$(cat "$STATE/console.pid")" 2>/dev/null || true; rm -f "$STATE/console.pid"; fi
  "$PSQL" "$PG_BASE/postgres" -qAt -c "SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE datname = '$DB'" >/dev/null 2>&1 || true
  "$PSQL" "$PG_BASE/postgres" -q -c "DROP DATABASE IF EXISTS $DB" >/dev/null 2>&1 || true
  for cap in "${CAPS[@]}"; do "$PSQL" "$PG_BASE/postgres" -q -c "DROP ROLE IF EXISTS video_demo_${cap}_login" >/dev/null 2>&1 || true; done
  rm -rf "$STATE"
  echo "video demo stack removed"
}

up() {
  [[ -x "$CONSOLE" ]] || { echo "missing $CONSOLE (build it: bash scripts/cargo-reliable.sh build --bin hsm_console)"; exit 1; }
  down >/dev/null   # a previous demo run (its own pid file) is stopped first
  sleep 1
  if (exec 3<>"/dev/tcp/127.0.0.1/$PORT") 2>/dev/null; then echo "port $PORT is already in use; stop that process or set ZERON_DEMO_PORT"; exit 1; fi
  mkdir -p "$STATE/home"
  chmod 700 "$STATE"
  local pw; pw="v$(head -c 18 /dev/urandom | od -An -tx1 | tr -d ' \n')"
  local noauth="NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS"
  for cap in "${CAPS[@]}"; do
    adm "DO \$\$ BEGIN IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname='hsm_company_$cap') THEN CREATE ROLE hsm_company_$cap NOLOGIN $noauth; END IF; END \$\$;"
  done
  for r in hsm_vcs_ledger_owner hsm_vcs_ledger_client hsm_vcs_broker hsm_review_ledger_owner; do
    adm "DO \$\$ BEGIN IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname='$r') THEN CREATE ROLE $r NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOINHERIT; END IF; END \$\$;"
  done
  adm "DO \$\$ BEGIN IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname='hsm_admin') THEN CREATE ROLE hsm_admin NOLOGIN BYPASSRLS; END IF; END \$\$;"
  adm "GRANT hsm_vcs_ledger_owner, hsm_vcs_ledger_client, hsm_vcs_broker, hsm_review_ledger_owner TO hsm_company_migration_owner WITH ADMIN OPTION, INHERIT TRUE, SET TRUE;"
  "$PSQL" "$PG_BASE/postgres" -q -v ON_ERROR_STOP=1 -c "CREATE DATABASE $DB OWNER hsm_company_migration_owner" >/dev/null

  local host="${PG_BASE#postgres://*@}"
  {
    for cap in "${CAPS[@]}"; do
      local login="video_demo_${cap}_login"
      adm "CREATE ROLE $login LOGIN NOINHERIT $noauth PASSWORD '$pw';"
      adm "GRANT hsm_company_$cap TO $login WITH INHERIT FALSE, SET TRUE;"
    done
    echo "export HSM_COMPANY_OS_MIGRATION_DATABASE_URL='postgres://video_demo_migration_owner_login:$pw@$host/$DB'"
    echo "export HSM_COMPANY_OS_DATABASE_URL='postgres://video_demo_runtime_login:$pw@$host/$DB'"
    echo "export HSM_COMPANY_OS_EXECUTOR_DATABASE_URL='postgres://video_demo_executor_login:$pw@$host/$DB'"
    echo "export HSM_COMPANY_OS_RECONCILIATION_DATABASE_URL='postgres://video_demo_reconciler_login:$pw@$host/$DB'"
    echo "export HSM_COMPANY_OS_READ_ONLY_DATABASE_URL='postgres://video_demo_readonly_login:$pw@$host/$DB'"
    echo "export HSM_COMPANY_API_BEARER_TOKEN='video-demo-$(head -c 12 /dev/urandom | od -An -tx1 | tr -d ' \n')'"
    echo "export HSMII_HOME='$STATE/home'"
    echo "export HSM_COMPANY_OS_AUTO_MIGRATE=1"
    echo "export HSM_COMPANY_API_BASE='http://127.0.0.1:$PORT'"
    echo "export HSM_CONSOLE_URL='http://127.0.0.1:$PORT'"
    # ZERON's own engine data (conversations, projects) must not be the operator's ~/.company-os-desktop.
    echo "export COMPANY_OS_DESKTOP_DATA_DIR='$STATE/desktop'"
    echo "export ZERON_DATA_DIR='$STATE/desktop'"
  } > "$STATE/env.sh"
  chmod 600 "$STATE/env.sh"
  admdb "GRANT USAGE, CREATE ON SCHEMA public TO hsm_company_migration_owner;"
  admdb "GRANT USAGE, CREATE ON SCHEMA public TO hsm_vcs_ledger_owner;"
  admdb "CREATE EXTENSION IF NOT EXISTS vector;"

  # shellcheck disable=SC1091
  ( set -a; source "$STATE/env.sh"; set +a
    unset HSM_COMPANY_API_ALLOW_NO_AUTH
    echo "==> lane targets (every one must name $DB):"
    env | grep -E '^HSM_COMPANY_OS_[A-Z_]*DATABASE_URL=' | sed -E 's#(postgres://[^:]*:)[^@]*@#\1<redacted>@#'
    [[ "$(env | grep -E '^HSM_COMPANY_OS_[A-Z_]*DATABASE_URL=' | grep -vc "/$DB\$")" == "0" ]] || { echo "a lane does not target $DB; refusing"; exit 1; }
    printf '%s' "$HSM_COMPANY_API_BEARER_TOKEN" > "$HSMII_HOME/company-os-api.bearer"; chmod 600 "$HSMII_HOME/company-os-api.bearer"
    cd "$REPO"
    local allowed="" round
    for round in 1 2 3 4 5; do
      "$CONSOLE" --migrate-only > "$STATE/migrate.log" 2>&1 && break
      # The provenance gate refuses migrations not yet pushed to origin/main and
      # names them a batch at a time. This database is private to the video demo,
      # the case the gate's own message allows: authorize exactly the versions it
      # lists, only on explicit opt-in.
      local more; more="$(grep -oE 'HSM_COMPANY_OS_ALLOW_UNPUBLISHED_MIGRATIONS=[0-9,]+' "$STATE/migrate.log" | tail -1 | cut -d= -f2)"
      if [[ -z "$more" || "${ZERON_DEMO_ALLOW_UNPUBLISHED:-0}" != "1" || "$round" == 5 ]]; then
        tail -20 "$STATE/migrate.log"
        [[ -n "$more" ]] && echo "(re-run with ZERON_DEMO_ALLOW_UNPUBLISHED=1 to authorize these versions on this private demo database only)"
        exit 1
      fi
      allowed="${allowed:+$allowed,}$more"
      export HSM_COMPANY_OS_ALLOW_UNPUBLISHED_MIGRATIONS="$allowed"
      echo "    round $round: authorizing unpublished migrations on the private demo database: $more"
    done
    [[ -n "$allowed" ]] && echo "export HSM_COMPANY_OS_ALLOW_UNPUBLISHED_MIGRATIONS='$allowed'" >> "$STATE/env.sh"
    echo "    migrations applied"
    nohup "$CONSOLE" --port "$PORT" > "$STATE/console.log" 2>&1 &
    echo $! > "$STATE/console.pid"
  )
  for _ in $(seq 1 90); do
    if curl -fsS -m 2 "http://127.0.0.1:$PORT/health" >/dev/null 2>&1; then echo "==> hsm_console healthy on :$PORT (pid $(cat "$STATE/console.pid")); env: $STATE/env.sh"; return 0; fi
    kill -0 "$(cat "$STATE/console.pid")" 2>/dev/null || { echo "hsm_console exited:"; tail -25 "$STATE/console.log"; exit 1; }
    sleep 1
  done
  echo "hsm_console not healthy after 90 s"; tail -25 "$STATE/console.log"; exit 1
}

case "${1:-}" in
  up) up ;;
  down) down ;;
  env) cat "$STATE/env.sh" ;;
  *) echo "usage: $0 up|env|down"; exit 2 ;;
esac
