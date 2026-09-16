#!/usr/bin/env bash
set -euo pipefail

skill_root="$(cd -P "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
repo_root="$(cd "$skill_root/../.." && pwd)"
auth_root="${HSM_COMPANY_OS_AUTH_HOME:-${HSMII_HOME:-${HOME}/.hsmii}}"
binding_file="${HSM_AI_CORPUS_BINDING_FILE:-$auth_root/private-corpus/active.env}"

if [[ "$#" -lt 1 || "$#" -gt 2 ]]; then
  printf 'usage: %s <query> [limit]\n' "$0" >&2
  exit 64
fi
query="$1"
limit="${2:-5}"
[[ -n "$query" && "${#query}" -le 512 ]] || { printf 'query must contain 1 to 512 characters\n' >&2; exit 64; }
[[ "$limit" =~ ^[0-9]+$ && "$limit" -ge 1 && "$limit" -le 20 ]] \
  || { printf 'limit must be between 1 and 20\n' >&2; exit 64; }

[[ -f "$binding_file" && ! -L "$binding_file" ]] \
  || { printf 'private corpus binding is unavailable\n' >&2; exit 69; }
binding_mode="$(stat -f '%Lp' "$binding_file" 2>/dev/null || stat -c '%a' "$binding_file")"
[[ "$binding_mode" == '600' ]] \
  || { printf 'private corpus binding must have mode 600\n' >&2; exit 77; }

index="${HSM_AI_CORPUS_INDEX:-}"
expected_sha256="${HSM_AI_CORPUS_SHA256:-}"
while IFS='=' read -r key value; do
  case "$key" in
    HSM_AI_CORPUS_INDEX) [[ -n "$index" ]] || index="$value" ;;
    HSM_AI_CORPUS_SHA256) [[ -n "$expected_sha256" ]] || expected_sha256="$value" ;;
  esac
done <"$binding_file"

[[ "$index" == /* && -f "$index" && ! -L "$index" ]] \
  || { printf 'private corpus index is unavailable or unsafe\n' >&2; exit 69; }
index_mode="$(stat -f '%Lp' "$index" 2>/dev/null || stat -c '%a' "$index")"
[[ "$index_mode" =~ ^[4567]00$ && "$expected_sha256" =~ ^[a-fA-F0-9]{64}$ ]] \
  || { printf 'private corpus index contract is invalid\n' >&2; exit 77; }
actual_sha256="$(shasum -a 256 "$index" | awk '{print $1}')"
expected_sha256="$(printf '%s' "$expected_sha256" | tr '[:upper:]' '[:lower:]')"
[[ "$actual_sha256" == "$expected_sha256" ]] \
  || { printf 'private corpus index digest mismatch\n' >&2; exit 65; }

export PYTHONPYCACHEPREFIX="${PYTHONPYCACHEPREFIX:-/private/tmp/hsm-ai-corpus-pycache}"
exec python3 "$repo_root/scripts/ai_corpus_semantic_index.py" search \
  --index "$index" --query "$query" --mode semantic --limit "$limit"
