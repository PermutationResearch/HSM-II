#!/usr/bin/env bash
# Warning-only checks for agent drift. Designed for PostToolUse hooks: fast,
# local, and actionable enough to feed straight back into the agent context.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

STRICT=0
if [[ "${1:-}" == "--strict" ]]; then
  STRICT=1
fi

CHANGED_FILES=()
if [[ -n "${AGENT_RED_SQUIGGLES_CHANGED_FILES:-}" ]]; then
  while IFS= read -r f; do
    [[ -n "$f" ]] && CHANGED_FILES+=("$f")
  done <<< "$AGENT_RED_SQUIGGLES_CHANGED_FILES"
else
  while IFS= read -r f; do
    [[ -n "$f" ]] && CHANGED_FILES+=("$f")
  done < <(
    {
      git diff --name-only --diff-filter=ACMRT HEAD --
      git ls-files --others --exclude-standard
    } | sort -u
  )
fi

WARNINGS=0

warn() {
  WARNINGS=$((WARNINGS + 1))
  printf 'agent red-squiggle: %s\n' "$*"
}

finish() {
  if [[ "$WARNINGS" -eq 0 ]]; then
    echo "agent red-squigglies: PASS"
    exit 0
  fi
  echo "agent red-squigglies: $WARNINGS warning(s)"
  if [[ "$STRICT" == "1" ]]; then
    exit 1
  fi
  exit 0
}

# --- duplicate migration versions ---
# Checked on every run, before the empty-diff exit and not only when
# migrations/ changed: a merge or rebase brings in another branch's migration
# without it ever appearing in this diff, and a clean merge leaves no diff.
# One directory listing; see scripts/migration-version-guard.mjs for why a
# duplicate takes down every sqlx test and every migrated database.
MIGRATIONS_DIR="${HSM_RED_SQUIGGLES_MIGRATIONS_DIR:-migrations}"
if ! migration_guard_output="$(node scripts/migration-version-guard.mjs --dir "$MIGRATIONS_DIR" 2>&1)"; then
  warn "${migration_guard_output%%$'\n'*} — renumber the migration that is not on origin/main."
fi

if [[ "${#CHANGED_FILES[@]}" -eq 0 ]]; then
  echo "agent red-squigglies: no changed files"
  [[ "$WARNINGS" -eq 0 ]] && exit 0
  finish
fi

is_changed() {
  local pattern="$1"
  local f
  for f in "${CHANGED_FILES[@]}"; do
    [[ "$f" =~ $pattern ]] && return 0
  done
  return 1
}

# TypeScript escape hatches are a hard CI failure and a local post-edit warning.
# The checker uses the Company Console's pinned TypeScript parser so its scan
# does not depend on whichever package an agent happened to edit.
TYPESCRIPT_CHANGED_PATTERN='^(services/.*\.(ts|tsx)|web/company-console/.*\.(ts|tsx)|web/company-console-desktop/.*\.(ts|tsx)|company-os-sdk/typescript/src/.*\.(ts|tsx)|.*/tsconfig(\.[^.]+)?\.json)$'
if is_changed "$TYPESCRIPT_CHANGED_PATTERN"; then
  if [[ -f "web/company-console/node_modules/typescript/package.json" ]]; then
    node scripts/company-os-typescript-safety.mjs || warn "Company OS TypeScript safety gate failed; remove explicit any and unsafe compiler suppressions."
  else
    warn "Company OS TypeScript safety gate was skipped because web/company-console dependencies are not installed."
  fi
fi

# --- NUL bytes in changed text files (bead hsm-invariant-grep-ratchets-sqeo) ---
# Write/Edit tooling has intermittently emitted 0x00 where a space belongs. It
# corrupted a SQL migration (Postgres 08P01), silently breaks content hashes,
# and grep goes blind on the affected file, so the usual detection fails too.
# Text files in this repo have no legitimate NUL.
for f in "${CHANGED_FILES[@]}"; do
  case "$f" in
    *.rs|*.sql|*.md|*.mjs|*.js|*.ts|*.tsx|*.json|*.yml|*.yaml|*.sh|*.toml|*.txt|*.html|*.css)
      if [[ -f "$f" ]] && ! LC_ALL=C tr -d '\0' < "$f" | cmp -s - "$f"; then
        warn "NUL byte (0x00) in $f — Write/Edit corruption; rewrite the affected span (grep cannot see it; scan with: python3 -c \"print(open('$f','rb').read().count(0))\")."
      fi
      ;;
  esac
done

# --- eval-scheduler heartbeat staleness (bead hsm-scheduled-workflow-health-alarm-1ss) ---
# GitHub Actions cannot see this machine's cron; the scheduler stamps a local
# heartbeat each pass, and a machine where it HAS run but has gone quiet for
# 3+ days gets a squiggle. An absent file stays silent: never-installed is not
# a failure of a schedule that does not exist.
EVAL_HEARTBEAT="${HSM_EVAL_SCHEDULER_HEARTBEAT:-${HOME}/.hsm/meta-harness/scheduler/heartbeat}"
if [[ -f "$EVAL_HEARTBEAT" ]]; then
  _hb_last="$(cat "$EVAL_HEARTBEAT" 2>/dev/null || echo 0)"
  _hb_now="$(date -u +%s)"
  if [[ "$_hb_last" =~ ^[0-9]+$ ]] && (( _hb_now - _hb_last > 3*24*3600 )); then
    warn "eval_scheduler heartbeat is $(( (_hb_now - _hb_last) / 86400 )) day(s) old — the local eval cron may have died."
  fi
fi

nearest_package_manager() {
  local f="$1"
  local dir
  dir="$(dirname "$f")"
  while [[ "$dir" != "." && "$dir" != "/" ]]; do
    if [[ -f "$dir/bun.lock" || -f "$dir/bun.lockb" ]]; then
      echo "bun"
      return 0
    fi
    if [[ -f "$dir/pnpm-lock.yaml" ]]; then
      echo "pnpm"
      return 0
    fi
    if [[ -f "$dir/package-lock.json" ]]; then
      echo "npm"
      return 0
    fi
    dir="$(dirname "$dir")"
  done
  if [[ -f "bun.lock" || -f "bun.lockb" ]]; then
    echo "bun"
  elif [[ -f "pnpm-lock.yaml" ]]; then
    echo "pnpm"
  elif [[ -f "package-lock.json" ]]; then
    echo "npm"
  else
    echo "unknown"
  fi
}

file_or_diff_mentions() {
  local f="$1"
  local pattern="$2"
  if [[ -f "$f" ]] && rg -n "$pattern" "$f" >/dev/null 2>&1; then
    return 0
  fi
  git diff --unified=0 HEAD -- "$f" 2>/dev/null | rg -n "^\+.*($pattern)" >/dev/null 2>&1
}

browser_harness_evidence_is_fresh() {
  local evidence="${AGENT_BROWSER_HARNESS_EVIDENCE:-runs/browser-harness/company-os-first-run-smoke.json}"
  local front_door_pattern="$1"
  local required_test_ids=(
    "first-run-title"
    "create-company"
    "choose-model"
    "model-choice-openrouter"
    "model-choice-ollama"
    "run-proof-demo"
    "success-checklist"
    "trust-summary"
    "latest-proof-output"
  )
  local f
  local test_id

  [[ -s "$evidence" ]] || return 1
  rg -n '"passed"[[:space:]]*:[[:space:]]*true' "$evidence" >/dev/null 2>&1 || return 1
  # 3050 is the canonical stack port; package.json's dev:3051 is the isolated
  # smoke port used when that shared process must remain untouched.
  rg -n '"route"[[:space:]]*:[[:space:]]*"http://127\.0\.0\.1:305(0|1)/workspace/start"' "$evidence" >/dev/null 2>&1 || return 1
  rg -n '"generatedAt"[[:space:]]*:' "$evidence" >/dev/null 2>&1 || return 1

  for test_id in "${required_test_ids[@]}"; do
    rg -n "\"$test_id\"" "$evidence" >/dev/null 2>&1 || return 1
  done

  for f in "${CHANGED_FILES[@]}"; do
    if [[ "$f" =~ $front_door_pattern && -e "$f" ]]; then
      [[ "$evidence" -nt "$f" ]] || return 1
    fi
  done
}

# Package-manager drift: do not tell agents "bun, not npm" unless the nearest
# lockfile proves that workspace really is bun-managed.
for f in "${CHANGED_FILES[@]}"; do
  case "$f" in
    *.json|*.md|*.sh|*.mjs|*.js|*.ts|*.tsx|*package-lock.json|*pnpm-lock.yaml|*bun.lock|*bun.lockb)
      pm="$(nearest_package_manager "$f")"
      if [[ "$pm" == "bun" ]] && file_or_diff_mentions "$f" '(^|[^a-zA-Z0-9_-])(npm|npx|package-lock\.json)([^a-zA-Z0-9_-]|$)'; then
        warn "This workspace uses bun, not npm. Use bun commands or update the package-manager convention first. File: $f"
      fi
      if [[ "$pm" == "pnpm" ]] && file_or_diff_mentions "$f" '(^|[^a-zA-Z0-9_-])(npm install|npm ci|package-lock\.json)([^a-zA-Z0-9_-]|$)'; then
        warn "This workspace uses pnpm, not npm lockfile installs. Use pnpm commands or update the convention first. File: $f"
      fi
      ;;
  esac
done

# Tests should move with source changes. This is intentionally a nudge, not a
# hard gate, because docs-only and wiring-only changes can be legitimate.
SOURCE_CHANGED=0
TEST_CHANGED=0
for f in "${CHANGED_FILES[@]}"; do
  if [[ "$f" =~ ^src/.*\.rs$ || "$f" =~ ^web/company-console/app/.*\.(ts|tsx|mjs|js)$ ]]; then
    SOURCE_CHANGED=1
  fi
  if [[ "$f" =~ (^|/)(test|tests)(/|\.rs$) || "$f" =~ (\.test\.|_test\.rs$) || "$f" =~ ^web/company-console/scripts/.*\.test\.mjs$ ]]; then
    TEST_CHANGED=1
  fi
done
if [[ "$SOURCE_CHANGED" == "1" && "$TEST_CHANGED" == "0" ]]; then
  warn "Source changed without a nearby test change. Check the repo's test mirror convention before declaring done."
fi

# Console type errors. No local gate ran tsc for the Console, so a TS2531 in
# app/lib/hsm-queries.ts reached main (b73a67a6, fixed in 20068b00). Runs only
# when a file tsc reads changed. tsconfig is incremental: a warm run takes a
# few seconds, a cold one (no tsconfig.tsbuildinfo yet) roughly 30-40s.
CONSOLE_TYPECHECK_PATTERN='^web/company-console/(.*\.(ts|tsx)|tsconfig\.json|package(-lock)?\.json)$'
if is_changed "$CONSOLE_TYPECHECK_PATTERN"; then
  CONSOLE_TYPECHECK_CMD=()
  if [[ -n "${HSM_RED_SQUIGGLES_CONSOLE_TYPECHECK:-}" ]]; then
    CONSOLE_TYPECHECK_CMD=("$HSM_RED_SQUIGGLES_CONSOLE_TYPECHECK")
  elif [[ -f web/company-console/node_modules/typescript/bin/tsc ]]; then
    CONSOLE_TYPECHECK_CMD=(npm --prefix web/company-console run --silent typecheck)
  fi
  if [[ "${#CONSOLE_TYPECHECK_CMD[@]}" -eq 0 ]]; then
    warn "Console TypeScript changed but the typecheck could not run: web/company-console/node_modules is missing. Install it, then run npm --prefix web/company-console run typecheck."
  elif ! CONSOLE_TYPECHECK_OUTPUT="$("${CONSOLE_TYPECHECK_CMD[@]}" 2>&1)"; then
    warn "Console typecheck failed (npm --prefix web/company-console run typecheck):"
    # Here-strings, not pipes: under pipefail an early-exiting reader would
    # SIGPIPE the writer and abort the script.
    if grep -q 'error TS' <<< "$CONSOLE_TYPECHECK_OUTPUT"; then
      grep -m 20 'error TS' <<< "$CONSOLE_TYPECHECK_OUTPUT" | sed 's/^/  /'
    else
      tail -20 <<< "$CONSOLE_TYPECHECK_OUTPUT" | sed 's/^/  /'
    fi
  fi
fi

# Generated files should be regenerated from source inputs.
#
# A generator that ships a --check mode can prove its output is reproducible
# from source right now, which is the thing this rule actually cares about.
# Only that proof suppresses the warning: a generated file with no registered
# verifier still warns unconditionally, and a registered one that reports stale
# warns too, so the rule gets stricter here rather than quieter.
generated_file_is_current() {
  case "$1" in
    docs/company-os/COMMAND_ARCHITECTURE.generated.md)
      node scripts/command-architecture.mjs --check >/dev/null 2>&1
      ;;
    *)
      return 1
      ;;
  esac
}

for f in "${CHANGED_FILES[@]}"; do
  if [[ "$f" =~ (^|/|[._-])generated([._-]|$) || "$f" == "ARCHITECTURE.generated.md" ]]; then
    generated_file_is_current "$f" && continue
    warn "You edited a generated file. Run the generator instead, then commit the generated output. File: $f"
  fi
done

# A raw `br` mutation can leave the merge anchor stale or create a real
# dependency/ranking contradiction. Older `br doctor` versions also report
# satisfied closed prerequisites as dead edges, so resolve those two findings
# through the project verifier instead of treating diagnostic cleanliness as
# authority.
if is_changed '^\.beads/(issues\.jsonl|beads\.db)$'; then
  BR_DIAGNOSTIC_BIN="${HSM_RED_SQUIGGLES_BR:-br}"
  BEADS_DOCTOR_STATUS=0
  BEADS_DOCTOR_JSON="$($BR_DIAGNOSTIC_BIN --json doctor 2>/dev/null)" || BEADS_DOCTOR_STATUS=$?
  if [[ "$BEADS_DOCTOR_STATUS" -le 1 && -n "$BEADS_DOCTOR_JSON" ]]; then
    if printf '%s' "$BEADS_DOCTOR_JSON" | rg -q '"name"[[:space:]]*:[[:space:]]*"base_jsonl\.missing_post_flush"[^}]*"status"[[:space:]]*:[[:space:]]*"(warn|error)"'; then
      warn "Beads merge-anchor maintenance is incomplete. Use node scripts/br-governed.mjs repair --json."
    fi
    if printf '%s' "$BEADS_DOCTOR_JSON" | rg -q '"name"[[:space:]]*:[[:space:]]*"(dep\.dead_closed_blocking_edges|dep\.fully_unblocked_open)"[^}]*"status"[[:space:]]*:[[:space:]]*"(warn|error)"'; then
      if [[ -n "${HSM_BEADS_RANKING_VERIFIER:-}" ]]; then
        "$HSM_BEADS_RANKING_VERIFIER" >/dev/null 2>&1 || warn "Beads dependency/ranking consistency failed. Run node scripts/verify-beads-ranking-consistency.mjs."
      else
        node scripts/verify-beads-ranking-consistency.mjs >/dev/null 2>&1 || warn "Beads dependency/ranking consistency failed. Run node scripts/verify-beads-ranking-consistency.mjs."
      fi
    fi
  else
    warn "Could not inspect Beads doctor output after a ledger change."
  fi
fi

# Lessons and notes cite the Bead version they came from
# (`bead:<id>@<fingerprint>`). When the cited Bead was reworded, re-scoped, or
# reopened since, the lesson needs a second look.
for f in "${CHANGED_FILES[@]}"; do
  [[ "$f" == *.md && -f "$f" ]] || continue
  rg -q 'bead:[A-Za-z0-9][A-Za-z0-9._-]*@[0-9a-f]{12}' "$f" 2>/dev/null || continue
  BEAD_CITE_STATUS=0
  BEAD_CITE_OUTPUT="$(${HSM_RED_SQUIGGLES_BEAD_CITE:-node scripts/bead-cite.mjs} check "$f" 2>&1)" || BEAD_CITE_STATUS=$?
  if [[ "$BEAD_CITE_STATUS" -eq 1 ]]; then
    while IFS= read -r line; do
      [[ "$line" == *": stale "* || "$line" == *": missing "* ]] && warn "Cited Bead changed since the citation; re-check the lesson. $line"
    done <<< "$BEAD_CITE_OUTPUT"
  elif [[ "$BEAD_CITE_STATUS" -ne 0 ]]; then
    warn "Could not check Bead citations in $f: ${BEAD_CITE_OUTPUT##*$'\n'}"
  fi
done

# Product path should not leak lab/runtime internals.
BEGINNER_PATTERN='^(README\.md|docs/QUICKSTART\.md|docs/company-os/COMPANY_OS_AGENT_CHAT_LAUNCH\.md|docs/company-os/HSM_II_COMPANY_OS_OPERATOR_GUIDE\.md|web/company-console/app/workspace/start/|web/company-console/app/components/workspace/FirstRunOnboarding\.tsx)'
LAB_TERMS='native_hermes|claude-harness|agent-chat-harness|3848|3850|Power Mode'
for f in "${CHANGED_FILES[@]}"; do
  if [[ "$f" =~ $BEGINNER_PATTERN ]] && file_or_diff_mentions "$f" "$LAB_TERMS"; then
    warn "This path is beginner/product-facing; do not expose lab-only runtime names here. File: $f"
  fi
done

# Onboarding changes need the browser harness contract.
#
# Scoped to what renders the first run, because that is all this evidence can
# judge: the harness asserts data-testid contracts in the live DOM and says
# nothing about prose. Demanding it for a README or QUICKSTART edit asks the
# gate a question it cannot answer, and the required evidence is only earned by
# walking the real first-run flow, so a doc-only trigger pushes toward
# rubber-stamping the JSON. The beginner/product-facing rule above still
# content-checks those same documents, which is the check that fits them.
FRONT_DOOR_BROWSER_PATTERN='^(web/company-console/app/workspace/start/|web/company-console/app/components/workspace/FirstRunOnboarding\.tsx)'
if is_changed "$FRONT_DOOR_BROWSER_PATTERN"; then
  if ! browser_harness_evidence_is_fresh "$FRONT_DOOR_BROWSER_PATTERN"; then
    warn "You changed onboarding or the public front door. Run the browser harness smoke in docs/company-os/BROWSER_HARNESS.md."
  fi
fi

# MCP is valuable when portability/auth/lifecycle/schema ownership matters. In
# this shell-capable repo, prefer a skill/script first when a CLI exists.
if git diff --unified=0 HEAD -- "${CHANGED_FILES[@]}" 2>/dev/null | rg -n '^\+.*\b(MCP server|FastMCP|new MCP|mcp server)\b' >/dev/null 2>&1; then
  if ! is_changed '^(skills/|scripts/)'; then
    warn "Prefer a skill or script before adding an MCP server unless portability, auth, lifecycle, schema, or missing-CLI constraints require MCP."
  fi
fi

finish
