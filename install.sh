#!/usr/bin/env bash
# HSM-II Company OS installer.
#
# Remote:
#   curl -fsSL https://raw.githubusercontent.com/PermutationResearch/HSM-II/main/install.sh | bash
#
# Local:
#   bash install.sh
#
# Options:
#   --dir PATH          install/checkout directory (default: $HSMII_INSTALL_DIR or ~/.hsm-ii)
#   --repo URL          git repo URL (default: $HSMII_REPO_URL or PermutationResearch/HSM-II)
#   --branch NAME       branch to checkout (default: $HSMII_BRANCH or main)
#   --no-start          install/check only; do not start Company OS
#   --allow-degraded    start UI/API even without OPENROUTER_API_KEY
#   --ollama MODEL      use an installed local Ollama model instead of OpenRouter
set -euo pipefail

DEFAULT_REPO_URL="https://github.com/PermutationResearch/HSM-II.git"
DEFAULT_INSTALL_DIR="${HOME}/.hsm-ii"
DOCKER_DB_URL="postgres://hsm:hsm@127.0.0.1:55432/hsm_company_os"
STALE_LOCAL_DB_URL="postgres://hsm:hsm@127.0.0.1:5432/hsm_company_os"

REPO_URL="${HSMII_REPO_URL:-$DEFAULT_REPO_URL}"
INSTALL_DIR="${HSMII_INSTALL_DIR:-$DEFAULT_INSTALL_DIR}"
BRANCH="${HSMII_BRANCH:-main}"
START_STACK=1
ALLOW_DEGRADED="${HSM_COMPANY_OS_ALLOW_DEGRADED:-0}"
OLLAMA_MODEL_ARG=""

log() {
  printf '==> %s\n' "$*"
}

die() {
  printf 'error: %s\n' "$*" >&2
  exit 1
}

usage() {
  cat <<'EOF'
HSM-II Company OS installer.

Remote:
  curl -fsSL https://raw.githubusercontent.com/PermutationResearch/HSM-II/main/install.sh | bash

Local:
  bash install.sh

Options:
  --dir PATH          install/checkout directory (default: $HSMII_INSTALL_DIR or ~/.hsm-ii)
  --repo URL          git repo URL (default: $HSMII_REPO_URL or PermutationResearch/HSM-II)
  --branch NAME       branch to checkout (default: $HSMII_BRANCH or main)
  --no-start          install/check only; do not start Company OS
  --allow-degraded    start UI/API even without OPENROUTER_API_KEY
  --ollama MODEL      use an installed local Ollama model instead of OpenRouter
EOF
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --dir)
      INSTALL_DIR="${2:?missing value for --dir}"
      shift 2
      ;;
    --repo)
      REPO_URL="${2:?missing value for --repo}"
      shift 2
      ;;
    --branch)
      BRANCH="${2:?missing value for --branch}"
      shift 2
      ;;
    --no-start)
      START_STACK=0
      shift
      ;;
    --allow-degraded)
      ALLOW_DEGRADED=1
      shift
      ;;
    --ollama)
      OLLAMA_MODEL_ARG="${2:?missing value for --ollama}"
      shift 2
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      die "unknown option: $1"
      ;;
  esac
done

need_commands() {
  local missing=()
  local cmd
  for cmd in "$@"; do
    if ! command -v "$cmd" >/dev/null 2>&1; then
      missing+=("$cmd")
    fi
  done
  if [[ "${#missing[@]}" -gt 0 ]]; then
    printf 'Missing prerequisites: %s\n' "${missing[*]}" >&2
    printf '\nInstall them, then rerun the same install command.\n' >&2
    printf 'Required for local Company OS: git, Docker, Rust/cargo, Node.js/npm, curl.\n' >&2
    exit 1
  fi
}

repo_root_from_cwd() {
  if [[ -f "scripts/company-os-up.sh" && -d ".git" ]]; then
    pwd
    return 0
  fi
  return 1
}

checkout_repo() {
  need_commands git
  if [[ -d "$INSTALL_DIR/.git" ]]; then
    log "Updating HSM-II in $INSTALL_DIR"
    git -C "$INSTALL_DIR" fetch --quiet origin "$BRANCH"
    git -C "$INSTALL_DIR" checkout --quiet "$BRANCH"
    git -C "$INSTALL_DIR" pull --ff-only --quiet origin "$BRANCH"
  else
    log "Cloning HSM-II into $INSTALL_DIR"
    mkdir -p "$(dirname "$INSTALL_DIR")"
    git clone --quiet --branch "$BRANCH" "$REPO_URL" "$INSTALL_DIR"
  fi
}

upsert_env() {
  local env_file="$1"
  local key="$2"
  local value="$3"
  touch "$env_file"
  if grep -q "^${key}=" "$env_file" 2>/dev/null; then
    local escaped
    escaped="$(printf '%s' "$value" | sed 's/[\/&]/\\&/g')"
    if [[ "$(uname)" == "Darwin" ]]; then
      sed -i '' "s/^${key}=.*/${key}=${escaped}/" "$env_file"
    else
      sed -i "s/^${key}=.*/${key}=${escaped}/" "$env_file"
    fi
  else
    printf '%s=%s\n' "$key" "$value" >>"$env_file"
  fi
}

normalize_local_env() {
  local root="$1"
  local env_file="$root/.env"
  [[ -f "$env_file" ]] || touch "$env_file"

  if grep -q "^HSM_COMPANY_OS_DATABASE_URL=${STALE_LOCAL_DB_URL}$" "$env_file" 2>/dev/null; then
    local backup="${env_file}.bak.$(date +%Y%m%d%H%M%S)"
    cp "$env_file" "$backup"
    upsert_env "$env_file" HSM_COMPANY_OS_DATABASE_URL "$DOCKER_DB_URL"
    log "Updated stale local DB URL 5432 -> 55432 (backup: $backup)"
  elif ! grep -q "^HSM_COMPANY_OS_DATABASE_URL=" "$env_file" 2>/dev/null; then
    upsert_env "$env_file" HSM_COMPANY_OS_DATABASE_URL "$DOCKER_DB_URL"
  fi

  if [[ -n "$OLLAMA_MODEL_ARG" ]]; then
    upsert_env "$env_file" HSM_AGENT_CHAT_PROVIDER "ollama"
    upsert_env "$env_file" OLLAMA_MODEL "$OLLAMA_MODEL_ARG"
    upsert_env "$env_file" HSM_AGENT_CHAT_MODEL "$OLLAMA_MODEL_ARG"
    upsert_env "$env_file" DEFAULT_LLM_MODEL "$OLLAMA_MODEL_ARG"
  elif [[ -z "${OPENROUTER_API_KEY:-}" && -z "${HSM_OPENROUTER_API_KEY:-}" ]]; then
    ALLOW_DEGRADED=1
    upsert_env "$env_file" HSM_COMPANY_OS_ALLOW_DEGRADED "1"
  fi
}

print_summary() {
  local root="$1"
  cat <<EOF

HSM-II Company OS is ready to start.

  Repo:    $root
  UI:      http://127.0.0.1:3050
  API:     http://127.0.0.1:3847/api/company/health
  DB:      $DOCKER_DB_URL

EOF
  if [[ "$ALLOW_DEGRADED" == "1" && -z "$OLLAMA_MODEL_ARG" ]]; then
    cat <<EOF
No OpenRouter key was found, so the installer enabled UI/API-only degraded mode.
Add OPENROUTER_API_KEY to $root/.env, or rerun with --ollama <installed-model>, for worker chat.

EOF
  fi
}

main() {
  log "Installing HSM-II Company OS"
  need_commands curl docker cargo node npm

  local root
  if root="$(repo_root_from_cwd)"; then
    log "Using existing checkout at $root"
  else
    checkout_repo
    root="$INSTALL_DIR"
  fi

  normalize_local_env "$root"
  print_summary "$root"

  if [[ "$START_STACK" != "1" ]]; then
    log "Install check complete (--no-start)"
    return 0
  fi

  log "Starting Company OS"
  cd "$root"
  export HSM_EXTRACTED_HARNESSES="${HSM_EXTRACTED_HARNESSES:-0}"
  export HSM_CLAUDE_HARNESS="${HSM_CLAUDE_HARNESS:-0}"
  export HSM_AGENT_CHAT_HARNESS="${HSM_AGENT_CHAT_HARNESS:-0}"
  export HSM_EXECUTOR="${HSM_EXECUTOR:-0}"
  export HSM_COMPANY_OS_ALLOW_DEGRADED="$ALLOW_DEGRADED"
  exec bash scripts/company-os-up.sh
}

main "$@"
