#!/usr/bin/env bash
# Contract proof for scripts/memory-backup.sh, file-memory path only (--no-db).
#
# Uses a throwaway gpg home and key and a fixture memory home, so it never
# touches ~/.hsmii, the real keyring, or the LaCie. The database path is not
# exercised here: it needs a live cluster and a cargo build.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
SCRIPT="${MEMORY_BACKUP_SCRIPT:-$ROOT/scripts/memory-backup.sh}"

# Short path: gpg-agent's socket path has a length limit that macOS's
# default TMPDIR already exceeds.
WORK="$(mktemp -d /tmp/hsm-mb.XXXXXX)"
export GNUPGHOME="$WORK/gnupg"
mkdir -m 700 "$GNUPGHOME"
cleanup() {
  gpgconf --kill gpg-agent >/dev/null 2>&1 || true
  rm -rf "$WORK"
}
trap cleanup EXIT

FAILURES=0
fail() {
  echo "FAIL: $*" >&2
  FAILURES=$((FAILURES + 1))
}
pass() { echo "ok: $*"; }

gpg --batch --quiet --passphrase '' \
  --quick-generate-key 'hsm memory backup test <test@example.invalid>' default default never
FPR="$(gpg --batch --list-keys --with-colons | awk -F: '/^fpr/{print $10; exit}')"

make_home() {
  local home="$1"
  mkdir -p "$home/memory/journal" "$home/runtime" "$home/private-corpus" "$home/business"
  echo "MEMORY-SENTINEL" >"$home/MEMORY.md"
  echo "journal entry" >"$home/memory/journal/2026-09-30.md"
  echo '{"approvals":[]}' >"$home/runtime/approvals.json"
  echo "pack: x" >"$home/business/pack.yaml"
  # Secrets that sit beside memory and must never be archived.
  echo "k" >"$home/company-credentials.key"
  echo "b" >"$home/company-os-api.bearer"
  echo "s" >"$home/business/signing.key"
  echo "TOKEN=x" >"$home/memory/leak.env"
  echo "corpus" >"$home/private-corpus/active.env"
}

run_backup() {
  HSM_MEMORY_BACKUP_RECIPIENT="$1" HSM_MEMORY_BACKUP_HOME="$2" \
    HSM_MEMORY_BACKUP_CLAUDE_MEMORY="$WORK/claude-memory" HSM_MEMORY_BACKUP_DEST="$3" \
    bash "$SCRIPT" --no-db
}

mkdir -p "$WORK/claude-memory" "$WORK/volume"
echo "claude memory" >"$WORK/claude-memory/feedback_x.md"

# 1. Round trip: archive is encrypted, holds the memory, excludes the secrets.
make_home "$WORK/home"
DEST="$WORK/volume/backups"
BEFORE="$FAILURES"
if run_backup "$FPR" "$WORK/home" "$DEST" >"$WORK/out1" 2>&1; then
  ARCHIVE="$(ls "$DEST"/hsm-memory-*.tar.gz.gpg)"
  LISTING="$(gpg --batch --quiet --decrypt "$ARCHIVE" | tar -tzf -)"
  for want in ./hsmii/MEMORY.md ./hsmii/memory/journal/2026-09-30.md ./hsmii/runtime/approvals.json \
    ./claude-memory/feedback_x.md ./MANIFEST.sha256 ./BACKUP_INFO; do
    grep -qxF "$want" <<<"$LISTING" || fail "archive is missing $want"
  done
  LEAKS="$(grep -E '\.(key|bearer|env)$|private-corpus' <<<"$LISTING" || true)"
  [[ -z "$LEAKS" ]] || fail "archive contains secrets: $LEAKS"
  [[ -z "$(ls -A "$DEST" | grep '^\.partial' || true)" ]] || fail "partial file left behind"
  bash "$SCRIPT" --verify "$ARCHIVE" >"$WORK/verify1" 2>&1 ||
    fail "verify of a fresh archive failed: $(cat "$WORK/verify1")"
  [[ "$FAILURES" == "$BEFORE" ]] && pass "round trip archives memory, excludes secrets, and verifies"
else
  fail "backup failed: $(cat "$WORK/out1")"
fi

# 2. Tampered ciphertext is caught by --verify.
if [[ -n "${ARCHIVE:-}" ]]; then
  printf 'x' >>"$ARCHIVE"
  if bash "$SCRIPT" --verify "$ARCHIVE" >/dev/null 2>&1; then
    fail "verify accepted a tampered archive"
  else
    pass "verify rejects a tampered archive"
  fi
fi

# 3. Private key material inside an allowlisted file refuses the whole run.
make_home "$WORK/home-leak"
printf -- '-----BEGIN OPENSSH PRIVATE KEY-----\nabc\n' >"$WORK/home-leak/memory/notes.md"
if run_backup "$FPR" "$WORK/home-leak" "$WORK/volume/leak" >/dev/null 2>&1; then
  fail "backup accepted a memory file containing a private key"
elif compgen -G "$WORK/volume/leak/hsm-memory-*" >/dev/null; then
  fail "refused run still published an archive"
else
  pass "private key content refuses the run"
fi

# 4. Unmounted volume: fail without creating anything.
if run_backup "$FPR" "$WORK/home" "$WORK/not-mounted/backups" >/dev/null 2>&1; then
  fail "backup succeeded with the destination volume absent"
elif [[ -e "$WORK/not-mounted" ]]; then
  fail "backup created the missing volume path"
else
  pass "absent volume fails without creating paths"
fi

# 5. A short key id is refused; only a full fingerprint pins the recipient.
if run_backup "${FPR: -16}" "$WORK/home" "$WORK/volume/short" >/dev/null 2>&1; then
  fail "backup accepted a short key id"
else
  pass "short key id is refused"
fi

if [[ "$FAILURES" -gt 0 ]]; then
  echo "$FAILURES failure(s)" >&2
  exit 1
fi
echo "memory-backup contract: all checks passed"
