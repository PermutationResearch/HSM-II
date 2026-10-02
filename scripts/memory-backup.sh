#!/usr/bin/env bash
# Encrypted backup of agent memory onto a separate volume (the LaCie today).
#
# Each run writes up to two artifacts, both encrypted to one gpg public key so
# the machine taking the backup cannot read it back:
#
#   hsm-memory-<stamp>.tar.gz.gpg  ~/.hsmii file memory, this repo's Claude
#                                  project memory, the canonical DB role
#                                  artifact, BACKUP_INFO, and MANIFEST.sha256
#   hsm-db-<stamp>.sql.gz.gpg      pg_dump of the Company OS database, streamed
#                                  through gzip and gpg: no plaintext dump
#                                  touches any disk
#
# Every artifact gets a `<name>.sha256` sidecar over its ciphertext.
#
# Secrets are kept out by an allowlist of sources, name excludes, and a
# private-key content scan that fails the run.
#
# Usage:
#   bash scripts/memory-backup.sh [--no-db]
#   bash scripts/memory-backup.sh --verify <dest>/hsm-memory-<stamp>.tar.gz.gpg
#
# --verify is the restore drill and needs the private key. It checks both
# sidecars, extracts the memory archive to a temp dir, checks MANIFEST.sha256,
# and streams the paired DB artifact through `gzip -t`.
#
# Restoring the database:
#   gpg -d hsm-db-<stamp>.sql.gz.gpg > work/hsm_company_os.sql.gz
#   cp <extracted>/db/hsm_company_os.roles.sql work/
#   bash scripts/company_os_restore.sh --input work/hsm_company_os.sql.gz --target <empty db url> --yes
#
# Env:
#   HSM_MEMORY_BACKUP_RECIPIENT       40-hex gpg fingerprint (required to back up)
#   HSM_MEMORY_BACKUP_DEST            default /Volumes/LaCie/hsm-memory-backups;
#                                     its parent must already exist, so an
#                                     unmounted volume fails instead of filling /Volumes
#   HSM_MEMORY_BACKUP_HOME            default ~/.hsmii
#   HSM_MEMORY_BACKUP_CLAUDE_MEMORY   default ~/.claude/projects/<repo path, / as ->/memory
#   HSM_COMPANY_OS_DATABASE_URL       falls back to .env, then the local default
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"

DEST="${HSM_MEMORY_BACKUP_DEST:-/Volumes/LaCie/hsm-memory-backups}"
DEST="${DEST%/}"
SOURCE_HOME="${HSM_MEMORY_BACKUP_HOME:-$HOME/.hsmii}"
CLAUDE_MEMORY="${HSM_MEMORY_BACKUP_CLAUDE_MEMORY:-$HOME/.claude/projects/$(printf '%s' "$ROOT" | tr '/' '-')/memory}"
RECIPIENT="${HSM_MEMORY_BACKUP_RECIPIENT:-}"

# What counts as memory under SOURCE_HOME. Logs, run scratch, workspaces, the
# private corpus (rebuilt from transcripts), the WAL archive, and every key,
# bearer, and env file stay out.
MEMORY_PATHS=(
  MEMORY.md SOUL.md USER.md HEARTBEAT.md config.json
  memory autocontext business runtime/approvals.json
)
SECRET_EXCLUDES=(
  '*.key' '*.pub' '*.secret' '*.bearer' '*.token' '*.pem' '*.p12'
  '*.env' '*.env.*' '.env' '.env.*' '*.pid' '*.log' '*.lock'
)

die() {
  echo "memory-backup: $*" >&2
  exit 1
}

usage() {
  sed -n '2,/^set -euo/p' "$0" | sed '$d; s/^# \{0,1\}//'
}

STAGE=""
PARTIALS=()
cleanup() {
  [[ -n "$STAGE" ]] && rm -rf "$STAGE"
  local partial
  for partial in "${PARTIALS[@]+"${PARTIALS[@]}"}"; do
    rm -f "$partial"
  done
}
trap cleanup EXIT

encrypt_to() {
  gpg --batch --yes --quiet --trust-model always --recipient "$RECIPIENT" \
    --encrypt --output "$1"
}

# Hash the bytes on the destination, not the bytes we meant to write.
publish() {
  local partial="$1" final="$2" name
  name="$(basename "$final")"
  [[ -e "$final" ]] && die "refusing to overwrite $final"
  mv "$partial" "$final"
  (cd "$(dirname "$final")" && shasum -a 256 "$name" >"$name.sha256")
}

check_sidecar() {
  local artifact="$1"
  [[ -f "$artifact.sha256" ]] || die "missing checksum sidecar: $artifact.sha256"
  (cd "$(dirname "$artifact")" && shasum -a 256 -c --quiet "$(basename "$artifact").sha256") ||
    die "ciphertext checksum mismatch: $artifact"
}

verify() {
  local archive="$1"
  [[ -f "$archive" ]] || die "no such archive: $archive"
  check_sidecar "$archive"
  STAGE="$(mktemp -d "${TMPDIR:-/tmp}/hsm-memory-verify.XXXXXX")"
  chmod 700 "$STAGE"
  gpg --batch --quiet --decrypt "$archive" | tar -xzf - -C "$STAGE" ||
    die "could not decrypt or extract $archive"
  (cd "$STAGE" && shasum -a 256 -c --quiet MANIFEST.sha256) ||
    die "manifest mismatch inside $archive"
  local files
  files="$(wc -l <"$STAGE/MANIFEST.sha256" | tr -d ' ')"
  echo "memory archive ok: $files files match MANIFEST.sha256"

  if [[ -f "$STAGE/db/DB_ARTIFACT" ]]; then
    local db_name db_path
    db_name="$(awk '{print $2}' "$STAGE/db/DB_ARTIFACT")"
    db_path="$(dirname "$archive")/$db_name"
    [[ -f "$db_path" ]] || die "paired database artifact missing: $db_path"
    (cd "$(dirname "$archive")" && shasum -a 256 -c --quiet "$STAGE/db/DB_ARTIFACT") ||
      die "database ciphertext does not match the hash recorded in the memory archive"
    gpg --batch --quiet --decrypt "$db_path" | gzip -t ||
      die "database artifact failed to decrypt or decompress: $db_path"
    echo "database artifact ok: $db_name decrypts and decompresses"
  fi
}

database_url() {
  if [[ -n "${HSM_COMPANY_OS_DATABASE_URL:-}" ]]; then
    printf '%s' "$HSM_COMPANY_OS_DATABASE_URL"
    return
  fi
  local line=""
  [[ -f "$ROOT/.env" ]] && line="$(grep -E '^HSM_COMPANY_OS_DATABASE_URL=' "$ROOT/.env" | tail -1 || true)"
  if [[ -n "$line" ]]; then
    line="${line#*=}"
    line="${line%\"}"
    line="${line#\"}"
    printf '%s' "$line"
    return
  fi
  printf '%s' "postgres://hsm:hsm@127.0.0.1:55432/hsm_company_os"
}

backup_database() {
  local stamp="$1" url partial final grants
  if ! command -v pg_dump >/dev/null; then
    local pg_bin
    pg_bin="$(ls -d /opt/homebrew/opt/postgresql@16/bin 2>/dev/null || true)"
    [[ -n "$pg_bin" ]] || die "pg_dump is required (PostgreSQL 16 client tools)"
    PATH="$pg_bin:$PATH"
  fi
  mkdir -p "$STAGE/db"
  (cd "$ROOT" && cargo run --quiet -p company-os-db-cli -- roles) >"$STAGE/db/hsm_company_os.roles.sql" ||
    die "could not render the canonical role artifact"

  url="$(database_url)"
  final="$DEST/hsm-db-$stamp.sql.gz.gpg"
  partial="$DEST/.partial-hsm-db-$stamp"
  PARTIALS+=("$partial")
  grants="$STAGE/db/.grant-count"
  echo "dumping Company OS database (URL redacted) -> $final" >&2
  pg_dump --dbname "$url" |
    LC_ALL=C awk -v out="$grants" '/^GRANT /{g++} {print} END{print g+0 > out}' |
    gzip -c |
    encrypt_to "$partial" ||
    die "database dump failed"
  # Same guard as the canonical backup: a dump without GRANTs has lost the ACL
  # graph the role artifact exists to pair with.
  [[ "$(cat "$grants")" -gt 0 ]] || die "database dump contains no GRANT statements"
  rm -f "$grants"
  publish "$partial" "$final"
  cp "$final.sha256" "$STAGE/db/DB_ARTIFACT"
}

backup() {
  local skip_db="$1"
  [[ "$RECIPIENT" =~ ^[0-9A-Fa-f]{40}$ ]] ||
    die "HSM_MEMORY_BACKUP_RECIPIENT must be a full 40-hex gpg fingerprint"
  gpg --batch --list-keys "$RECIPIENT" >/dev/null 2>&1 ||
    die "gpg public key $RECIPIENT is not in the keyring"
  [[ -d "$SOURCE_HOME" ]] || die "memory home not found: $SOURCE_HOME"
  # Never mkdir -p: a missing parent means the volume is not mounted.
  [[ -d "$(dirname "$DEST")" ]] || die "destination volume not mounted: $(dirname "$DEST")"
  [[ -d "$DEST" ]] || mkdir "$DEST"

  local stamp
  stamp="$(date -u +%Y%m%dT%H%M%SZ)"
  STAGE="$(mktemp -d "${TMPDIR:-/tmp}/hsm-memory-backup.XXXXXX")"
  chmod 700 "$STAGE"

  local present=() path
  for path in "${MEMORY_PATHS[@]}"; do
    [[ -e "$SOURCE_HOME/$path" ]] && present+=("./$path")
  done
  [[ ${#present[@]} -gt 0 ]] || die "nothing to back up under $SOURCE_HOME"
  local excludes=() pattern
  for pattern in "${SECRET_EXCLUDES[@]}"; do
    excludes+=(--exclude "$pattern")
  done
  mkdir -p "$STAGE/hsmii"
  (cd "$SOURCE_HOME" && rsync -aR "${excludes[@]}" "${present[@]}" "$STAGE/hsmii/")
  if [[ -d "$CLAUDE_MEMORY" ]]; then
    rsync -a "${excludes[@]}" "$CLAUDE_MEMORY/" "$STAGE/claude-memory/"
  fi

  local leaked
  leaked="$(grep -rlE -e '-----BEGIN ([A-Z0-9]+ )*PRIVATE KEY' "$STAGE" || true)"
  [[ -z "$leaked" ]] || die "private key material found in memory files; refusing: ${leaked//$STAGE\//}"

  if [[ "$skip_db" == 0 ]]; then
    backup_database "$stamp"
  fi

  {
    echo "stamp=$stamp"
    echo "host=$(hostname -s 2>/dev/null || hostname)"
    echo "repo_commit=$(git -C "$ROOT" rev-parse HEAD 2>/dev/null || echo unknown)"
    echo "source_home=$SOURCE_HOME"
    echo "database=$([[ "$skip_db" == 0 ]] && echo included || echo skipped)"
  } >"$STAGE/BACKUP_INFO"
  (cd "$STAGE" && find . -type f ! -name MANIFEST.sha256 -print0 | sort -z |
    xargs -0 shasum -a 256 >MANIFEST.sha256)

  local partial="$DEST/.partial-hsm-memory-$stamp" final="$DEST/hsm-memory-$stamp.tar.gz.gpg"
  PARTIALS+=("$partial")
  tar -C "$STAGE" -czf - . | encrypt_to "$partial"
  publish "$partial" "$final"

  local files size
  files="$(wc -l <"$STAGE/MANIFEST.sha256" | tr -d ' ')"
  size="$(du -h "$final" | cut -f1)"
  echo "memory backup written: $final ($files files, $size encrypted)"
  [[ "$skip_db" == 0 ]] && echo "database backup written: $DEST/hsm-db-$stamp.sql.gz.gpg ($(du -h "$DEST/hsm-db-$stamp.sql.gz.gpg" | cut -f1) encrypted)"
  return 0
}

case "${1:-}" in
  -h | --help) usage ;;
  --verify)
    [[ $# -eq 2 ]] || die "usage: --verify <hsm-memory-*.tar.gz.gpg>"
    verify "$2"
    ;;
  --no-db)
    [[ $# -eq 1 ]] || die "unexpected arguments: $*"
    backup 1
    ;;
  "") backup 0 ;;
  *) die "unknown argument: $1 (see --help)" ;;
esac
