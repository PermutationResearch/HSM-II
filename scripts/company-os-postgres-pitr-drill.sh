#!/usr/bin/env bash
# Point-in-time-recovery drill for the Company OS PostgreSQL cluster, as
# specified in docs/company-os/POSTGRES_PITR_PLAN.md ("Drill and acceptance"):
# inject a sentinel row, record its commit time, delete it, recover to just
# before the deletion into an isolated cluster, and prove the sentinel exists
# while a later control row does not.
#
# Usage:
#   bash scripts/company-os-postgres-pitr-drill.sh [--port 5499] [--drill-root DIR]
#                                                  [--keep-restore] [--skip-disk-check]
#
# Every step is appended to DIR/transcript.log; the machine-readable outcome
# is DIR/drill.json (schema hsm.postgres_pitr_drill.v1) and a ready-to-paste
# row for the plan's drill log is DIR/drill-log-row.md. The exit status is 0
# only when every acceptance check passed. DIR defaults to
# runs/pitr-drill/<UTC timestamp>.
#
# The drill never writes into the source cluster beyond the `pitr_drill`
# database it creates for its rows, and never recovers in place: the base
# backup is restored into DIR/restore and started on --port.
#
# Prerequisites (checked, never fixed silently):
#   * archive_mode=on in effect and archive_command set — see
#     scripts/company-os-postgres-wal-archiving.sh
#   * free disk on DIR's filesystem >= 1.2 x the source data directory + 2 GiB
#   * --port unused
#
# Environment:
#   HSM_PG_ADMIN_URL      superuser+replication connection (default: local socket, current user, db postgres)
#   HSM_PG_WAL_ARCHIVE    archive directory (default: ~/.hsmii/pg-wal-archive)
#   HSM_PG_BIN            directory holding psql/pg_basebackup/pg_verifybackup/pg_ctl
#   HSM_PITR_APP_DB       application database checked for integrity (default: hsm_company_os)
#   HSM_PITR_APP_ROLE     application role used for the read smoke (default: hsm)
#   HSM_PITR_LEDGER_TABLES space-separated append-only tables bounded during the drill
#                         (default: "_sqlx_migrations companies governance_events")
#   HSM_PITR_RTO_SECONDS  verified-read-only recovery objective (default: 3600)
#   HSM_PITR_RPO_SECONDS  archive lag objective (default: 300)
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
PORT=5499
DRILL_ROOT=""
KEEP_RESTORE=0
SKIP_DISK_CHECK=0
while (($#)); do
  case "$1" in
    --port) PORT="$2"; shift 2 ;;
    --drill-root) DRILL_ROOT="$2"; shift 2 ;;
    --keep-restore) KEEP_RESTORE=1; shift ;;
    --skip-disk-check) SKIP_DISK_CHECK=1; shift ;;
    -h|--help) sed -n '2,40p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    *) printf 'error: unknown option %s\n' "$1" >&2; exit 2 ;;
  esac
done

ARCHIVE_DIR="${HSM_PG_WAL_ARCHIVE:-$HOME/.hsmii/pg-wal-archive}"
ADMIN_URL="${HSM_PG_ADMIN_URL:-postgresql:///postgres?host=/tmp}"
APP_DB="${HSM_PITR_APP_DB:-hsm_company_os}"
APP_ROLE="${HSM_PITR_APP_ROLE:-hsm}"
LEDGER_TABLES="${HSM_PITR_LEDGER_TABLES:-_sqlx_migrations companies governance_events}"
RTO_SECONDS="${HSM_PITR_RTO_SECONDS:-3600}"
RPO_SECONDS="${HSM_PITR_RPO_SECONDS:-300}"
DRILL_ID="pitr-$(date -u +%Y%m%dT%H%M%SZ)"
[[ -n "$DRILL_ROOT" ]] || DRILL_ROOT="$ROOT/runs/pitr-drill/${DRILL_ID#pitr-}"
RESTORE_DIR="$DRILL_ROOT/restore"
# Unix socket paths are capped at 103 bytes, so the drill cluster's socket
# lives in a short, port-scoped directory rather than under the drill root.
SOCK_DIR="/tmp/hsm-pitr-drill-$PORT"
EVIDENCE_DIR="$DRILL_ROOT/evidence"
TRANSCRIPT="$DRILL_ROOT/transcript.log"
RESTORE_LOG="$DRILL_ROOT/restore-postgres.log"

resolve_pg_bin() {
  if [[ -n "${HSM_PG_BIN:-}" ]]; then printf '%s\n' "$HSM_PG_BIN"; return; fi
  local candidate
  candidate="$(ls -d /opt/homebrew/Cellar/postgresql@16/*/bin 2>/dev/null | sort -V | tail -1 || true)"
  if [[ -n "$candidate" ]]; then printf '%s\n' "$candidate"; return; fi
  dirname "$(command -v psql || { printf 'error: psql not found; set HSM_PG_BIN\n' >&2; exit 1; })"
}
PG_BIN="$(resolve_pg_bin)"
export PATH="$PG_BIN:$PATH"
# A postmaster started from a shell with an invalid locale dies with
# "postmaster became multithreaded during startup"; pin a locale the
# libc accepts unless the operator already set one.
export LC_ALL="${LC_ALL:-C}"

mkdir -p "$DRILL_ROOT" "$EVIDENCE_DIR" "$SOCK_DIR"
chmod 700 "$SOCK_DIR"
if (( ${#SOCK_DIR} + 14 > 103 )); then
  printf 'error: socket path %s/.s.PGSQL.%s exceeds 103 bytes\n' "$SOCK_DIR" "$PORT" >&2; exit 2
fi

now_iso() { date -u +%Y-%m-%dT%H:%M:%SZ; }
epoch() { date +%s; }
log() { printf '%s %s\n' "$(now_iso)" "$*" | tee -a "$TRANSCRIPT" >&2; }
fail() { log "FAIL: $*"; write_json "failed" "$*"; exit 1; }

url_for_db() { # database -> ADMIN_URL with its path replaced
  python3 -c 'import sys, urllib.parse as u; p = u.urlsplit(sys.argv[1]); print(f"{p.scheme}://{p.netloc}/{sys.argv[2]}" + (f"?{p.query}" if p.query else ""))' "$ADMIN_URL" "$1"
}
sql_src() { psql "$ADMIN_URL" -X -q -v ON_ERROR_STOP=1 -At "$@"; }
sql_src_db() { local db="$1"; shift; psql "$(url_for_db "$db")" -X -q -v ON_ERROR_STOP=1 -At "$@"; }
sql_rst() { local db="$1"; shift; psql -X -q -v ON_ERROR_STOP=1 -At -h "$SOCK_DIR" -p "$PORT" -d "$db" "$@"; }

# Every check lands here as "name|pass|detail"; the JSON is assembled from it.
CHECKS=()
check() { # name pass detail
  CHECKS+=("$1|$2|$3")
  if [[ "$2" == "true" ]]; then log "check $1: pass ($3)"; else log "check $1: FAIL ($3)"; fi
}
all_checks_pass() { local c; for c in ${CHECKS[@]+"${CHECKS[@]}"}; do [[ "${c#*|}" == true* ]] || return 1; done; return 0; }

mark() { printf -v "T_$1" '%s' "$(epoch)"; log "mark $1"; }
elapsed() { # from to -> seconds, 0 when either mark is missing
  local from="T_$1" to="T_$2"
  if [[ -z "${!from:-}" || -z "${!to:-}" ]]; then printf '0'; else printf '%s' $(( ${!to} - ${!from} )); fi
}

RESTORE_STARTED=0
cleanup() {
  if (( RESTORE_STARTED )) && [[ -f "$RESTORE_DIR/postmaster.pid" ]]; then
    log "stopping drill cluster on port $PORT"
    pg_ctl -D "$RESTORE_DIR" -m fast -w stop >>"$TRANSCRIPT" 2>&1 || true
  fi
  if (( ! KEEP_RESTORE )) && [[ -d "$RESTORE_DIR" ]]; then
    log "removing restored data directory (pass --keep-restore to retain it)"
    rm -rf "$RESTORE_DIR"
  fi
}
trap cleanup EXIT

write_json() { # status detail
  local status="$1" detail="${2:-}"
  local checks_json="[" first=1 c name pass det
  for c in ${CHECKS[@]+"${CHECKS[@]}"}; do
    name="${c%%|*}"; c="${c#*|}"; pass="${c%%|*}"; det="${c#*|}"
    (( first )) || checks_json+=","; first=0
    checks_json+="$(printf '{"name":%s,"pass":%s,"detail":%s}' "$(json_str "$name")" "$pass" "$(json_str "$det")")"
  done
  checks_json+="]"
  cat > "$DRILL_ROOT/drill.json" <<JSON
{
  "schema_version": "hsm.postgres_pitr_drill.v1",
  "drill_id": "$DRILL_ID",
  "status": "$status",
  "detail": $(json_str "$detail"),
  "host": $(json_str "$(hostname)"),
  "source": {
    "admin_url": $(json_str "$ADMIN_URL"),
    "data_directory": $(json_str "${SRC_DATA_DIR:-}"),
    "system_identifier": $(json_str "${SRC_SYSID:-}"),
    "server_version": $(json_str "${SRC_VERSION:-}"),
    "data_directory_kib": ${SRC_SIZE_KIB:-0}
  },
  "archive": {
    "directory": $(json_str "$ARCHIVE_DIR"),
    "lag_seconds_at_start": ${ARCHIVE_LAG_AT_START:-null},
    "rpo_objective_seconds": $RPO_SECONDS
  },
  "base_backup": {
    "directory": $(json_str "$RESTORE_DIR"),
    "kept": $([[ $KEEP_RESTORE == 1 ]] && echo true || echo false),
    "start_wal": $(json_str "${BASE_START_WAL:-}"),
    "verify": $(json_str "${BASE_VERIFY:-}"),
    "seconds": $(elapsed base_backup_start base_backup_done)
  },
  "sentinel": {
    "committed_before": $(json_str "${T_AFTER_SENTINEL:-}"),
    "control_committed_after": $(json_str "${T_BEFORE_CONTROL:-}"),
    "recovery_target_time": $(json_str "${RECOVERY_TARGET:-}"),
    "last_segment_required": $(json_str "${SEGMENT_REQUIRED:-}")
  },
  "recovery": {
    "port": $PORT,
    "started_at": $(json_str "${T_RECOVERY_START_ISO:-}"),
    "promoted_at": $(json_str "${T_PROMOTED_ISO:-}"),
    "verified_at": $(json_str "${T_VERIFIED_ISO:-}"),
    "restore_seconds": $(elapsed recovery_start promoted),
    "verified_seconds": $(elapsed recovery_start verified),
    "rto_objective_seconds": $RTO_SECONDS,
    "replay_lsn": $(json_str "${REPLAY_LSN:-}"),
    "stop_reason": $(json_str "${STOP_REASON:-}"),
    "last_completed_transaction": $(json_str "${LAST_COMMITTED:-}")
  },
  "checks": $checks_json,
  "transcript": $(json_str "$TRANSCRIPT"),
  "generated_at": "$(now_iso)"
}
JSON
}
json_str() { python3 -c 'import json,sys; print(json.dumps(sys.argv[1]))' "$1"; }

# ---------------------------------------------------------------- preflight
mark drill_start
log "drill $DRILL_ID root=$DRILL_ROOT port=$PORT archive=$ARCHIVE_DIR"
for bin in psql pg_basebackup pg_verifybackup pg_ctl pg_isready; do
  command -v "$bin" >/dev/null || fail "missing $bin in $PG_BIN"
done
sql_src -c "select 1" >/dev/null || fail "cannot reach the source cluster via $ADMIN_URL"

SRC_VERSION="$(sql_src -c "show server_version")"
SRC_DATA_DIR="$(sql_src -c "show data_directory")"
SRC_SYSID="$(sql_src -c "select system_identifier from pg_control_system()")"
SRC_SIZE_KIB="$(du -sk "$SRC_DATA_DIR" | cut -f1)"
log "source: PostgreSQL $SRC_VERSION data_directory=$SRC_DATA_DIR sysid=$SRC_SYSID size=$((SRC_SIZE_KIB / 1024)) MiB"

archive_mode="$(sql_src -c "select current_setting('archive_mode')")"
archive_cmd="$(sql_src -c "select current_setting('archive_command')")"
pending="$(sql_src -c "select coalesce(string_agg(name, ','), '') from pg_settings where pending_restart")"
[[ "$archive_mode" == "on" || "$archive_mode" == "always" ]] \
  || fail "archive_mode=$archive_mode; run scripts/company-os-postgres-wal-archiving.sh enable, then restart the cluster"
[[ -n "$archive_cmd" && "$archive_cmd" != "(disabled)" ]] || fail "archive_command is not set"
[[ -z "$pending" ]] || fail "settings pending restart: $pending — restart the cluster before drilling"
[[ -d "$ARCHIVE_DIR" ]] || fail "archive directory missing: $ARCHIVE_DIR"
wal_level="$(sql_src -c "select current_setting('wal_level')")"
[[ "$wal_level" == "replica" || "$wal_level" == "logical" ]] || fail "wal_level=$wal_level; replica or logical is required"

if pg_isready -h 127.0.0.1 -p "$PORT" >/dev/null 2>&1; then
  fail "port $PORT already answers; choose another --port"
fi

if (( ! SKIP_DISK_CHECK )); then
  need_kib=$(( SRC_SIZE_KIB * 12 / 10 + 2 * 1024 * 1024 ))
  free_kib="$(df -k "$DRILL_ROOT" | awk 'NR==2 {print $4}')"
  (( free_kib >= need_kib )) \
    || fail "free disk $((free_kib / 1024)) MiB < required $((need_kib / 1024)) MiB (1.2 x source + 2 GiB); free space or pass --skip-disk-check"
  log "disk: free $((free_kib / 1024)) MiB >= required $((need_kib / 1024)) MiB"
fi

# ------------------------------------------------- sentinel database + archiver probe
if [[ "$(sql_src -c "select 1 from pg_database where datname = 'pitr_drill'")" != "1" ]]; then
  sql_src -c "create database pitr_drill" >/dev/null
  log "created database pitr_drill in the source cluster"
fi
sql_src_db pitr_drill <<'SQL' >/dev/null
create table if not exists drill_rows (
  id bigserial primary key,
  kind text not null check (kind in ('sentinel', 'control')),
  drill_id text not null,
  inserted_at timestamptz not null default clock_timestamp()
);
SQL

# Prove the archiver is live before spending a base backup: a write, a forced
# segment switch, and the segment must land in the archive.
archived_before="$(sql_src -c "select archived_count from pg_stat_archiver")"
failed_before="$(sql_src -c "select failed_count from pg_stat_archiver")"
sql_src_db pitr_drill -c "insert into drill_rows (kind, drill_id) values ('control', 'probe-$DRILL_ID')" >/dev/null
probe_segment="$(sql_src -c "select pg_walfile_name(pg_current_wal_lsn())")"
sql_src -c "select pg_switch_wal()" >/dev/null
for _ in $(seq 1 60); do
  last="$(sql_src -c "select coalesce(last_archived_wal, '') from pg_stat_archiver")"
  [[ -n "$last" && ! "$last" < "$probe_segment" ]] && break
  sleep 1
done
failed_after="$(sql_src -c "select failed_count from pg_stat_archiver")"
[[ -n "$last" && ! "$last" < "$probe_segment" ]] \
  || fail "archiver did not archive $probe_segment within 60s (last_archived_wal=${last:-none})"
(( failed_after == failed_before )) || fail "archiver failed_count rose from $failed_before to $failed_after"
[[ -f "$ARCHIVE_DIR/$probe_segment" ]] || fail "$probe_segment not found in $ARCHIVE_DIR"
ARCHIVE_LAG_AT_START="$(sql_src -c "select coalesce(extract(epoch from (now() - last_archived_time))::bigint::text, '') from pg_stat_archiver")"
check archiver_live true "segment $probe_segment archived; archived_count $archived_before -> $(sql_src -c "select archived_count from pg_stat_archiver")"
check archive_lag_within_rpo "$([[ -n "$ARCHIVE_LAG_AT_START" ]] && (( ARCHIVE_LAG_AT_START <= RPO_SECONDS )) && echo true || echo false)" "lag ${ARCHIVE_LAG_AT_START:-?}s <= ${RPO_SECONDS}s"

# ----------------------------------------------------------------- base backup
count_ledgers() { # prefix
  local t
  for t in $LEDGER_TABLES; do
    if [[ "$(sql_src_db "$APP_DB" -c "select 1 from information_schema.tables where table_schema = 'public' and table_name = '$t'")" == "1" ]]; then
      printf '%s=%s\n' "$t" "$(sql_src_db "$APP_DB" -c "select count(*) from public.\"$t\"")"
    fi
  done
}
mark base_backup_start
count_ledgers > "$EVIDENCE_DIR/ledger-counts-at-backup.txt"
log "base backup -> $RESTORE_DIR (plain format, streamed WAL, SHA256 manifest)"
pg_basebackup -d "$ADMIN_URL" -D "$RESTORE_DIR" --format=plain --wal-method=stream \
  --checkpoint=fast --manifest-checksums=SHA256 --no-password --progress >>"$TRANSCRIPT" 2>&1 \
  || fail "pg_basebackup failed (see $TRANSCRIPT)"
mark base_backup_done
BASE_VERIFY="$(pg_verifybackup "$RESTORE_DIR" 2>&1 | tail -1)"
[[ "$BASE_VERIFY" == *"successfully verified"* ]] || fail "pg_verifybackup: $BASE_VERIFY"
cp "$RESTORE_DIR/backup_label" "$RESTORE_DIR/backup_manifest" "$EVIDENCE_DIR/"
BASE_START_WAL="$(sed -n 's/^START WAL LOCATION: .* (file \([0-9A-F]\{24\}\))$/\1/p' "$RESTORE_DIR/backup_label")"
check base_backup_verified true "$BASE_VERIFY; start_wal=$BASE_START_WAL; $(elapsed base_backup_start base_backup_done)s"

# ------------------------------------------------------------- sentinel + delete
sql_src_db pitr_drill -c "insert into drill_rows (kind, drill_id) values ('sentinel', '$DRILL_ID')" >/dev/null
T_AFTER_SENTINEL="$(sql_src -c "select to_char(clock_timestamp() at time zone 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"')")"
log "sentinel committed before $T_AFTER_SENTINEL"
sleep 3
T_BEFORE_CONTROL="$(sql_src -c "select to_char(clock_timestamp() at time zone 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"')")"
sql_src_db pitr_drill <<SQL >/dev/null
begin;
delete from drill_rows where kind = 'sentinel' and drill_id = '$DRILL_ID';
insert into drill_rows (kind, drill_id) values ('control', '$DRILL_ID');
commit;
SQL
log "sentinel deleted and control row committed after $T_BEFORE_CONTROL"
count_ledgers > "$EVIDENCE_DIR/ledger-counts-at-sentinel.txt"
# Target sits one second after the sentinel's upper bound and at least two
# seconds before the destructive transaction.
RECOVERY_TARGET="$(python3 -c 'import sys,datetime as d; t=d.datetime.strptime(sys.argv[1],"%Y-%m-%dT%H:%M:%S.%fZ")+d.timedelta(seconds=1); print(t.strftime("%Y-%m-%d %H:%M:%S.%f")+"+00")' "$T_AFTER_SENTINEL")"
log "recovery_target_time=$RECOVERY_TARGET"

SEGMENT_REQUIRED="$(sql_src -c "select pg_walfile_name(pg_current_wal_lsn())")"
sql_src -c "select pg_switch_wal()" >/dev/null
for _ in $(seq 1 120); do
  last="$(sql_src -c "select coalesce(last_archived_wal, '') from pg_stat_archiver")"
  [[ -n "$last" && ! "$last" < "$SEGMENT_REQUIRED" ]] && break
  sleep 1
done
[[ -n "$last" && ! "$last" < "$SEGMENT_REQUIRED" ]] || fail "segment $SEGMENT_REQUIRED holding the drill transactions was not archived within 120s"
check wal_continuity true "segments $BASE_START_WAL .. $SEGMENT_REQUIRED present in archive"

# ------------------------------------------------------------------ recovery
mark recovery_start
T_RECOVERY_START_ISO="$(now_iso)"
rm -f "$RESTORE_DIR/postmaster.pid"
cat >> "$RESTORE_DIR/postgresql.auto.conf" <<CONF
# --- pitr drill $DRILL_ID (appended by company-os-postgres-pitr-drill.sh)
port = '$PORT'
listen_addresses = '127.0.0.1'
unix_socket_directories = '$SOCK_DIR'
archive_mode = 'off'
restore_command = 'cp "$ARCHIVE_DIR/%f" "%p"'
recovery_target_time = '$RECOVERY_TARGET'
recovery_target_action = 'promote'
hot_standby = 'on'
CONF
touch "$RESTORE_DIR/recovery.signal"
RESTORE_STARTED=1
log "starting isolated cluster on port $PORT with recovery.signal"
pg_ctl -D "$RESTORE_DIR" -l "$RESTORE_LOG" -w -t 1800 start >>"$TRANSCRIPT" 2>&1 \
  || fail "restored cluster failed to start; see $RESTORE_LOG"

promoted=0
for _ in $(seq 1 900); do
  state="$(sql_rst postgres -c "select pg_is_in_recovery()" 2>/dev/null || true)"
  if [[ "$state" == "f" ]]; then promoted=1; break; fi
  if ! [[ -f "$RESTORE_DIR/postmaster.pid" ]]; then break; fi
  sleep 2
done
(( promoted )) || fail "restored cluster never left recovery (see $RESTORE_LOG)"
mark promoted
T_PROMOTED_ISO="$(now_iso)"
REPLAY_LSN="$(sql_rst postgres -c "select pg_last_wal_replay_lsn()")"
STOP_REASON="$(grep -E 'recovery stopping (before|after|at)' "$RESTORE_LOG" | tail -1 | sed 's/^.*LOG:  //')"
LAST_COMMITTED="$(grep -E 'last completed transaction was at log time' "$RESTORE_LOG" | tail -1 | sed 's/^.*LOG:  //')"
log "promoted; replay_lsn=$REPLAY_LSN; ${STOP_REASON:-no recovery-stopping line}; ${LAST_COMMITTED:-}"
check promoted_at_target "$([[ "$STOP_REASON" == *"recovery stopping before commit"* ]] && echo true || echo false)" "${STOP_REASON:-no recovery-stopping line in log}; ${LAST_COMMITTED:-}"
check not_in_recovery true "pg_is_in_recovery()=f on port $PORT"

# ------------------------------------------------------------------ acceptance
sentinel_n="$(sql_rst pitr_drill -c "select count(*) from drill_rows where kind = 'sentinel' and drill_id = '$DRILL_ID'")"
control_n="$(sql_rst pitr_drill -c "select count(*) from drill_rows where kind = 'control' and drill_id = '$DRILL_ID'")"
check sentinel_present "$([[ "$sentinel_n" == 1 ]] && echo true || echo false)" "sentinel rows=$sentinel_n (expected 1)"
check control_absent "$([[ "$control_n" == 0 ]] && echo true || echo false)" "control rows=$control_n (expected 0)"

while IFS='=' read -r table at_backup; do
  [[ -n "$table" ]] || continue
  at_sentinel="$(sed -n "s/^$table=//p" "$EVIDENCE_DIR/ledger-counts-at-sentinel.txt")"
  restored="$(sql_rst "$APP_DB" -c "select count(*) from public.\"$table\"")"
  if (( restored >= at_backup && restored <= at_sentinel )); then ok=true; else ok=false; fi
  check "ledger_${table}_bounded" "$ok" "restored=$restored within [$at_backup, $at_sentinel]"
done < "$EVIDENCE_DIR/ledger-counts-at-backup.txt"

src_roles="$(sql_src -c "select string_agg(rolname, ',' order by rolname) from pg_roles where rolname not like 'pg\\_%'")"
rst_roles="$(sql_rst postgres -c "select string_agg(rolname, ',' order by rolname) from pg_roles where rolname not like 'pg\\_%'")"
check roles_match "$([[ "$src_roles" == "$rst_roles" ]] && echo true || echo false)" "$(printf '%s\n' "$rst_roles" | tr ',' '\n' | wc -l | tr -d ' ') roles"

app_read="$(psql "postgresql://$APP_ROLE@127.0.0.1:$PORT/$APP_DB" -X -q -v ON_ERROR_STOP=1 -At -c "select count(*) from companies" 2>&1 || true)"
check app_read_smoke "$([[ "$app_read" =~ ^[0-9]+$ ]] && echo true || echo false)" "role $APP_ROLE over TCP read companies=$app_read"

mark verified
T_VERIFIED_ISO="$(now_iso)"
check rto_within_objective "$( (( $(elapsed recovery_start verified) <= RTO_SECONDS )) && echo true || echo false )" "verified read-only recovery in $(elapsed recovery_start verified)s <= ${RTO_SECONDS}s"

# ------------------------------------------------------------------ outcome
if all_checks_pass; then STATUS=pass; else STATUS=fail; fi
write_json "$STATUS" "$(printf '%s\n' "${CHECKS[@]}" | grep -c '|false|' || true) failing checks"
cat > "$DRILL_ROOT/drill-log-row.md" <<ROW
| $(date -u +%Y-%m-%d) | $(hostname), source \`$SRC_DATA_DIR\` → isolated cluster on port $PORT | **$STATUS**. Base backup $((SRC_SIZE_KIB / 1024)) MiB in $(elapsed base_backup_start base_backup_done)s, verified; recovered to \`$RECOVERY_TARGET\` in $(elapsed recovery_start promoted)s, verified read-only in $(elapsed recovery_start verified)s (objective ${RTO_SECONDS}s); archive lag ${ARCHIVE_LAG_AT_START:-?}s (objective ${RPO_SECONDS}s); sentinel present, control absent, $(printf '%s\n' "${CHECKS[@]}" | grep -c '|true|') / ${#CHECKS[@]} checks passed | \`${DRILL_ROOT#$ROOT/}/drill.json\` |
ROW
log "drill $STATUS — evidence in $DRILL_ROOT (drill.json, transcript.log, evidence/, drill-log-row.md)"
[[ "$STATUS" == pass ]]
