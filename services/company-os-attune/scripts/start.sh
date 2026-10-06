#!/usr/bin/env bash
#
# One command from nothing to a running Company OS board.
#
#   ./scripts/start.sh                      # floating panel, company-os-kanban
#   ./scripts/start.sh company-os-kanban    # explicit attunement
#
# Installs dependencies, builds the sidecar, compiles the native panel, makes sure Company OS
# is actually answering, helps you pick a company, and then runs. Every step is skipped when
# it is already done, so this is also the normal way to start it day to day.
#
# Anything it cannot do for you, it explains instead of failing silently — the failure this
# guards against is a panel that opens and renders an error card, which cannot tell you whether
# the attunement or the platform underneath it is broken.
set -euo pipefail

cd "$(dirname "$0")/.."
SERVICE_DIR="$PWD"
REPO_ROOT="$(cd ../.. && pwd)"
ATTUNEMENT="${1:-company-os-kanban}"

say()  { printf '\033[1m==>\033[0m %s\n' "$1"; }
warn() { printf '\033[33m warn\033[0m %s\n' "$1" >&2; }
die()  { printf '\033[31merror\033[0m %s\n' "$1" >&2; exit 1; }

# ── 1. Node ──────────────────────────────────────────────────────────────────────────────────
command -v node >/dev/null 2>&1 || die \
  "Node is not installed. company-os-attune needs Node 22+ (it uses the global fetch and
       WebSocket that ship with it). Install from https://nodejs.org or via \`brew install node\`."

NODE_MAJOR="$(node -p 'process.versions.node.split(".")[0]')"
[ "$NODE_MAJOR" -ge 22 ] || die \
  "Node $(node -v) is too old; 22+ is required for global fetch/WebSocket. Upgrade with
       \`brew upgrade node\` or from https://nodejs.org."
say "node $(node -v)"

# ── 2. Dependencies and build ────────────────────────────────────────────────────────────────
# devDependencies only (typescript + tsx); the sidecar itself has no runtime dependencies.
if [ ! -d node_modules ] || [ package.json -nt node_modules ]; then
  say "installing dependencies"
  npm install --silent
fi

if [ ! -f dist/index.js ] || [ -n "$(find src -name '*.ts' -newer dist/index.js -print -quit 2>/dev/null)" ]; then
  say "building"
  npm run build --silent
fi

# ── 3. Native panel ──────────────────────────────────────────────────────────────────────────
# Compiled on demand by the sidecar, but check the toolchain here so the failure is legible.
WINDOW_ARGS=()
if [ "$(uname -s)" != "Darwin" ]; then
  warn "not macOS — the floating panel is AppKit-only. Serving the page without a window;
       open the printed URL in any browser."
  WINDOW_ARGS+=(--no-window)
elif ! xcrun -f swiftc >/dev/null 2>&1; then
  warn "swiftc not found, so the native panel cannot be compiled. Install the Xcode command
       line tools with \`xcode-select --install\`, then re-run this script for a real window.
       Serving the page meanwhile; open the printed URL in any browser."
  WINDOW_ARGS+=(--no-window)
fi

# ── 4. Company OS ────────────────────────────────────────────────────────────────────────────
# The repo .env carries the API base, the bearer, and the database URLs the console needs.
if [ -f "$REPO_ROOT/.env" ]; then
  set -a
  # shellcheck disable=SC1091
  . "$REPO_ROOT/.env"
  set +a
fi
API_BASE="${HSM_COMPANY_API_BASE:-http://127.0.0.1:3847}"

api_up() { curl -fsS -m 3 -o /dev/null "$API_BASE/api/company/health" 2>/dev/null; }

if ! api_up; then
  CONSOLE_BIN="$REPO_ROOT/target/debug/hsm_console"
  [ -x "$CONSOLE_BIN" ] || CONSOLE_BIN="$REPO_ROOT/target/release/hsm_console"
  if [ -x "$CONSOLE_BIN" ]; then
    say "Company OS is not answering at $API_BASE — starting hsm_console"
    LOG="${TMPDIR:-/tmp}/hsm_console-attune.log"
    (cd "$REPO_ROOT" && nohup "$CONSOLE_BIN" >"$LOG" 2>&1 &)
    for _ in $(seq 1 45); do api_up && break; sleep 1; done
    api_up || die \
      "hsm_console did not come up within 45s. Its log is at $LOG.
       A 'permission denied for schema public' there means the binary is older than the
       database's role separation — rebuild it with \`cargo build --bin hsm_console\`.
       A connection error means Postgres is not running."
  else
    die \
      "Company OS is not answering at $API_BASE and no hsm_console binary was found.
       Build it from the repo root with \`cargo build --bin hsm_console\`, or point
       HSM_COMPANY_API_BASE at a Company OS that is already running."
  fi
fi
say "Company OS reachable at $API_BASE"

# ── 5. Company id ────────────────────────────────────────────────────────────────────────────
# Reads need a company. A principal bound to one company already names it. Otherwise list the
# companies this caller may see and pick one: Company OS lists every company only to the platform
# principal and refuses the transport bearer alone.
if [ -z "${HSM_COMPANY_ID:-}" ] && [ -n "${HSM_COMPANY_PRINCIPAL_COMPANY_ID:-}" ]; then
  HSM_COMPANY_ID="$HSM_COMPANY_PRINCIPAL_COMPANY_ID"
  say "using the principal's company: $HSM_COMPANY_ID"
fi
if [ -z "${HSM_COMPANY_ID:-}" ]; then
  # Credentials go to curl as a config on stdin so they never appear in the process list.
  list_auth_config() {
    local bearer="${HSM_COMPANY_API_BEARER_TOKEN:-${HSM_COMPANY_API_TOKEN:-}}"
    if [ -n "$bearer" ]; then printf 'header = "Authorization: Bearer %s"\n' "$bearer"; fi
    if [ -n "${HSM_COMPANY_OS_PLATFORM_PRINCIPAL_TOKEN:-}" ]; then
      printf 'header = "x-hsm-principal-token: %s"\n' "$HSM_COMPANY_OS_PLATFORM_PRINCIPAL_TOKEN"
    fi
  }
  COMPANIES="$(list_auth_config | curl -fsS -m 5 -K - "$API_BASE/api/company/companies" 2>/dev/null \
    | node -e 'let d="";process.stdin.on("data",c=>d+=c).on("end",()=>{try{
        for (const c of (JSON.parse(d).companies||[]).slice(0,20)) console.log(c.id+" "+(c.name||c.slug||""));
      }catch{}})' || true)"

  if [ -z "$COMPANIES" ]; then
    die "HSM_COMPANY_ID is not set and the company list could not be read from $API_BASE.
       Set it explicitly: \`export HSM_COMPANY_ID=<uuid>\`."
  fi

  COUNT="$(printf '%s\n' "$COMPANIES" | wc -l | tr -d ' ')"
  if [ "$COUNT" -eq 1 ]; then
    HSM_COMPANY_ID="$(printf '%s\n' "$COMPANIES" | cut -d' ' -f1)"
    say "using the only company available: $HSM_COMPANY_ID"
  elif [ -t 0 ]; then
    echo
    echo "Which company's work should the board show?"
    printf '%s\n' "$COMPANIES" | nl -w3 -s'  '
    echo
    printf 'number (or blank to cancel): '
    read -r CHOICE
    [ -n "$CHOICE" ] || die "cancelled. Set HSM_COMPANY_ID and re-run to skip this prompt."
    HSM_COMPANY_ID="$(printf '%s\n' "$COMPANIES" | sed -n "${CHOICE}p" | cut -d' ' -f1)"
    [ -n "$HSM_COMPANY_ID" ] || die "no company at number $CHOICE."
  else
    die "HSM_COMPANY_ID is not set and this is not an interactive terminal.
       Pick one of these and export it:
$(printf '%s\n' "$COMPANIES" | sed 's/^/         /')"
  fi
  export HSM_COMPANY_ID
  echo
  say "tip: \`export HSM_COMPANY_ID=$HSM_COMPANY_ID\` to skip this next time"
fi

# ── 6. Run ───────────────────────────────────────────────────────────────────────────────────
say "starting $ATTUNEMENT — Ctrl-C to stop"
echo
exec node dist/index.js overlay --attunement "$ATTUNEMENT" ${WINDOW_ARGS[@]+"${WINDOW_ARGS[@]}"}
