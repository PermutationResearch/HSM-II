#!/usr/bin/env bash
set -euo pipefail

# Import Orchestra AI Research SKILLs into Company OS with one command.
#
# Usage:
#   bash scripts/company-os-import-orchestra-skills.sh <company_id> [repo_dir] [api_base]
#
# Examples:
#   bash scripts/company-os-import-orchestra-skills.sh 11111111-1111-1111-1111-111111111111
#   bash scripts/company-os-import-orchestra-skills.sh "$COMPANY_ID" "$HOME/.hsm/company-packs/orchestra/AI-Research-SKILLs" "http://127.0.0.1:3847"

if [[ "${1:-}" == "-h" || "${1:-}" == "--help" || $# -lt 1 ]]; then
  sed -n '1,14p' "$0"
  exit $([[ $# -lt 1 ]] && echo 1 || echo 0)
fi

COMPANY_ID="$1"
REPO_DIR="${2:-$HOME/.hsm/company-packs/orchestra/AI-Research-SKILLs}"
API_BASE="${3:-http://127.0.0.1:3847}"
REPO_URL="${HSM_ORCHESTRA_SKILLS_REPO_URL:-https://github.com/Orchestra-Research/AI-Research-SKILLs.git}"

if ! command -v curl >/dev/null 2>&1; then
  echo "error: curl is required" >&2
  exit 1
fi

if ! command -v git >/dev/null 2>&1; then
  echo "error: git is required to clone/update Orchestra skills" >&2
  exit 1
fi

mkdir -p "$(dirname "$REPO_DIR")"
if [[ ! -d "$REPO_DIR/.git" ]]; then
  echo "Cloning Orchestra skills into: $REPO_DIR"
  git clone --depth 1 "$REPO_URL" "$REPO_DIR"
else
  echo "Updating Orchestra skills in: $REPO_DIR"
  git -C "$REPO_DIR" pull --ff-only
fi

if [[ ! -d "$REPO_DIR" ]]; then
  echo "error: skills repo path does not exist: $REPO_DIR" >&2
  exit 1
fi

PAYLOAD="$(cat <<JSON
{
  "roots": ["$REPO_DIR"],
  "include_env_roots": false,
  "dry_run": false,
  "overwrite": true,
  "source_tag": "orchestra_agentskills",
  "pack": "ai-research-skills"
}
JSON
)"

echo "Importing skills into company $COMPANY_ID via ${API_BASE} ..."
curl -sS -X POST \
  -H "content-type: application/json" \
  --data "$PAYLOAD" \
  "${API_BASE}/api/company/companies/${COMPANY_ID}/skills/agentskills/import-from-fs"
echo
