#!/usr/bin/env bash
# WAL archiving for the Company OS PostgreSQL cluster — the source-side
# prerequisite of docs/company-os/POSTGRES_PITR_PLAN.md.
#
# Usage:
#   bash scripts/company-os-postgres-wal-archiving.sh status
#   bash scripts/company-os-postgres-wal-archiving.sh enable [--archive-dir DIR] [--timeout SECONDS]
#   bash scripts/company-os-postgres-wal-archiving.sh prune --base BACKUP_DIR [--dry-run]
#
# `enable` writes archive_mode / archive_command / archive_timeout through
# ALTER SYSTEM and reloads the configuration. archive_mode is a postmaster
# parameter: it stays inert until the cluster restarts, and this script never
# restarts a cluster that other sessions share — it prints the restart
# command and `status` reports `pending_restart` until the operator runs it.
#
# The archive command is idempotent (an identical segment already in the
# archive succeeds; a different one fails), verified by `cmp` after the copy,
# and atomic (copy to `.tmp`, then rename). It stores segments on the local
# filesystem; the plan's production target is immutable object storage, so a
# local archive is drill evidence, not off-host durability.
#
# `prune` removes archived segments that precede the newest verified base
# backup's START WAL LOCATION (read from BACKUP_DIR/backup_label). Without a
# base backup nothing can be recovered from the archive anyway, so the
# command refuses to guess a retention point.
#
# Environment:
#   HSM_PG_ADMIN_URL    superuser connection (default: local socket, current user, database postgres)
#   HSM_PG_WAL_ARCHIVE  archive directory (default: ~/.hsmii/pg-wal-archive)
#   HSM_PG_BIN          directory holding psql/pg_archivecleanup (default: Homebrew postgresql@16, then PATH)
set -euo pipefail

ARCHIVE_DIR="${HSM_PG_WAL_ARCHIVE:-$HOME/.hsmii/pg-wal-archive}"
ADMIN_URL="${HSM_PG_ADMIN_URL:-postgresql:///postgres?host=/tmp}"
MAX_ARCHIVE_TIMEOUT=300

die() { printf 'error: %s\n' "$*" >&2; exit 1; }

resolve_pg_bin() {
  if [[ -n "${HSM_PG_BIN:-}" ]]; then
    printf '%s\n' "$HSM_PG_BIN"
    return
  fi
  local candidate
  candidate="$(ls -d /opt/homebrew/Cellar/postgresql@16/*/bin 2>/dev/null | sort -V | tail -1 || true)"
  if [[ -n "$candidate" ]]; then
    printf '%s\n' "$candidate"
    return
  fi
  dirname "$(command -v psql || die 'psql not found; set HSM_PG_BIN')"
}
PG_BIN="$(resolve_pg_bin)"
export PATH="$PG_BIN:$PATH"

sql() { psql "$ADMIN_URL" -X -q -v ON_ERROR_STOP=1 -At "$@"; }

usage() { sed -n '2,30p' "$0" | sed 's/^# \{0,1\}//'; exit "${1:-0}"; }

cmd_status() {
  sql <<'SQL'
select 'wal_level=' || current_setting('wal_level');
select 'archive_mode=' || current_setting('archive_mode');
select 'archive_command=' || current_setting('archive_command');
select 'archive_timeout=' || current_setting('archive_timeout');
select 'archive_library=' || coalesce(nullif(current_setting('archive_library'), ''), '(none)');
select 'pending_restart=' || coalesce(string_agg(name, ','), 'none') from pg_settings where pending_restart;
select 'archived_count=' || archived_count
    || ' last_archived_wal=' || coalesce(last_archived_wal, '-')
    || ' last_archived_time=' || coalesce(last_archived_time::text, '-')
    || ' failed_count=' || failed_count
    || ' last_failed_wal=' || coalesce(last_failed_wal, '-')
    || ' last_failed_time=' || coalesce(last_failed_time::text, '-')
  from pg_stat_archiver;
select 'archive_lag_seconds=' || coalesce(extract(epoch from (now() - last_archived_time))::bigint::text, '-') from pg_stat_archiver;
select 'current_wal=' || pg_walfile_name(pg_current_wal_lsn());
SQL
  if [[ -d "$ARCHIVE_DIR" ]]; then
    local count size
    count="$(find "$ARCHIVE_DIR" -maxdepth 1 -type f ! -name '*.tmp' | wc -l | tr -d ' ')"
    size="$(du -sh "$ARCHIVE_DIR" | cut -f1)"
    printf 'archive_dir=%s files=%s size=%s\n' "$ARCHIVE_DIR" "$count" "$size"
  else
    printf 'archive_dir=%s (absent)\n' "$ARCHIVE_DIR"
  fi
}

cmd_enable() {
  local timeout="$MAX_ARCHIVE_TIMEOUT"
  while (($#)); do
    case "$1" in
      --archive-dir) ARCHIVE_DIR="$2"; shift 2 ;;
      --timeout) timeout="$2"; shift 2 ;;
      -h|--help) usage ;;
      *) die "unknown option for enable: $1" ;;
    esac
  done
  [[ "$timeout" =~ ^[0-9]+$ ]] || die "archive_timeout must be an integer number of seconds"
  (( timeout >= 1 && timeout <= MAX_ARCHIVE_TIMEOUT )) \
    || die "archive_timeout must be between 1 and ${MAX_ARCHIVE_TIMEOUT}s; the plan's five-minute RPO is a hard maximum"

  mkdir -p "$ARCHIVE_DIR"
  chmod 700 "$ARCHIVE_DIR"
  [[ -w "$ARCHIVE_DIR" ]] || die "archive directory is not writable: $ARCHIVE_DIR"

  local wal_level
  wal_level="$(sql -c "select current_setting('wal_level')")"
  case "$wal_level" in
    replica|logical) ;;
    *) sql -c "alter system set wal_level = 'replica'"; printf 'wal_level: %s -> replica (restart required)\n' "$wal_level" ;;
  esac

  # Runs under `sh -c`; %p is the segment path, %f the file name.
  local archive_command
  archive_command="f=\"$ARCHIVE_DIR/%f\"; if [ -f \"\$f\" ]; then cmp -s \"%p\" \"\$f\"; else cp \"%p\" \"\$f.tmp\" && cmp -s \"%p\" \"\$f.tmp\" && mv \"\$f.tmp\" \"\$f\"; fi"

  sql -v cmd="$archive_command" -v timeout="$timeout" <<'SQL'
alter system set archive_mode = 'on';
alter system set archive_command = :'cmd';
alter system set archive_timeout = :'timeout';
select pg_reload_conf();
SQL

  printf 'archive_dir=%s\n' "$ARCHIVE_DIR"
  cmd_status
  local pending
  pending="$(sql -c "select coalesce(string_agg(name, ','), '') from pg_settings where pending_restart")"
  if [[ -n "$pending" ]]; then
    cat <<MSG

archive_mode is a postmaster parameter; the change above is written to
postgresql.auto.conf but inert until the cluster restarts. This script does
not restart a shared cluster. When every session using it can tolerate a
few seconds of downtime, run:

    brew services restart postgresql@16

then re-run \`$(basename "$0") status\` and confirm archived_count grows.
MSG
  fi
}

cmd_prune() {
  local base="" dry_run=0
  while (($#)); do
    case "$1" in
      --base) base="$2"; shift 2 ;;
      --dry-run) dry_run=1; shift ;;
      -h|--help) usage ;;
      *) die "unknown option for prune: $1" ;;
    esac
  done
  [[ -n "$base" ]] || die "prune requires --base BACKUP_DIR (a verified pg_basebackup directory)"
  [[ -f "$base/backup_label" ]] || die "no backup_label in $base; pass the data directory of a plain-format base backup"
  [[ -d "$ARCHIVE_DIR" ]] || die "archive directory does not exist: $ARCHIVE_DIR"
  local oldest
  oldest="$(sed -n 's/^START WAL LOCATION: .* (file \([0-9A-F]\{24\}\))$/\1/p' "$base/backup_label")"
  [[ "$oldest" =~ ^[0-9A-F]{24}$ ]] || die "could not read START WAL LOCATION from $base/backup_label"
  printf 'oldest segment kept: %s (from %s/backup_label)\n' "$oldest" "$base"
  if (( dry_run )); then
    pg_archivecleanup -n "$ARCHIVE_DIR" "$oldest"
  else
    pg_archivecleanup -d "$ARCHIVE_DIR" "$oldest"
  fi
}

case "${1:-}" in
  status) shift; cmd_status "$@" ;;
  enable) shift; cmd_enable "$@" ;;
  prune) shift; cmd_prune "$@" ;;
  -h|--help|"") usage 0 ;;
  *) die "unknown command: $1 (expected status|enable|prune)" ;;
esac
