#!/usr/bin/env bash
# PostgreSQL backup script for Company OS.
#
# Usage:
#   bash scripts/company_os_backup.sh
#   bash scripts/company_os_backup.sh --output /path/to/backup.sql
#
# Requires: pg_dump (from postgresql@16 via Homebrew or Docker)
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

OUTPUT="${1:-}"
if [[ "$1" == "--output" ]]; then
    OUTPUT="${2:-}"
fi

DB_URL="${HSM_COMPANY_OS_DATABASE_URL:-postgres://hsm:hsm@127.0.0.1:55432/hsm_company_os}"
TIMESTAMP=$(date +%Y%m%d_%H%M%S)
BACKUP_DIR="${ROOT}/backups"
BACKUP_FILE="${BACKUP_DIR}/hsm_company_os_${TIMESTAMP}.sql"

mkdir -p "$BACKUP_DIR"

if [[ -n "$OUTPUT" ]]; then
    BACKUP_FILE="$OUTPUT"
fi

echo "Backing up Company OS database..."
echo "  Source: ${DB_URL%%@*}@***"
echo "  Output: $BACKUP_FILE"

if command -v pg_dump &>/dev/null; then
    pg_dump "$DB_URL" > "$BACKUP_FILE"
elif command -v docker &>/dev/null; then
    # Try Docker-based pg_dump if local pg_dump isn't available
    CONTAINER=$(docker ps --filter "ancestor=pgvector/pgvector" --format "{{.Names}}" | head -1)
    if [[ -n "$CONTAINER" ]]; then
        docker exec "$CONTAINER" pg_dump -U hsm -d hsm_company_os > "$BACKUP_FILE"
    else
        echo "error: No running Postgres container found and pg_dump not installed." >&2
        echo "  Install: brew install postgresql@16" >&2
        exit 1
    fi
else
    echo "error: pg_dump not found and Docker not available." >&2
    echo "  Install: brew install postgresql@16" >&2
    exit 1
fi

SIZE=$(wc -c < "$BACKUP_FILE" | tr -d ' ')
echo "Backup complete: $BACKUP_FILE ($SIZE bytes)"
