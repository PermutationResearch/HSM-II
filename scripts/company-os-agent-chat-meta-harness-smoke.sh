#!/usr/bin/env bash
# Smoke-check Company OS agent-chat (Next + hsm_console + Python meta-harness).
# Default: --paper-smoke (3 tasks aligned to Lee et al. 2026 harness dimensions:
# eng_repo_intel, research_harness_papers, stigmergic_recall).
# Set MH_SMOKE_LEGACY=1 to use the first N tasks in list order (MH_SMOKE_TASKS, default 3).
# Requires: Next on 3050, hsm_console on 3847, LLM keys for the console, ~/.hsm writable.
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
NEXT_URL="${NEXT_URL:-http://127.0.0.1:3050}"
HSM_URL="${HSM_URL:-http://127.0.0.1:3847}"
export NEXT_URL HSM_URL
# evaluate_turn.py reads the same env (defaults match 127.0.0.1).
# Worker-backed paper-smoke turns can take longer than the generic chat path.
# Keep the stream open for the full server cap, then let evaluate_turn.py poll
# persisted worker state if the stream still ends in an honest pending handoff.
: "${HSM_OPERATOR_CHAT_TELEMETRY_WAIT_EXEC_MS:=300000}"
: "${HSM_META_HARNESS_PENDING_WORKER_WAIT_MS:=300000}"
export HSM_OPERATOR_CHAT_TELEMETRY_WAIT_EXEC_MS HSM_META_HARNESS_PENDING_WORKER_WAIT_MS

curl -sfS "$NEXT_URL/" >/dev/null || {
  echo "error: Next not reachable at $NEXT_URL (start company-console dev server or set NEXT_URL)" >&2
  exit 1
}
curl -sfS "$HSM_URL/api/company/health" >/dev/null || {
  echo "error: hsm_console not reachable at $HSM_URL (set HSM_URL if using a different port)" >&2
  exit 1
}

cd "$REPO_ROOT"
# Paper-smoke uses a worker-heavy first task; dispatch/telemetry can occasionally fail one turn.
# Default finalize gate ≈2/3 (0.65) so one flaky worker turn does not fail the whole smoke; use 1.0 for strict CI.
: "${MH_MIN_MEAN_SCORE:=0.6}"
: "${MH_MIN_FINALIZE_RATE:=0.65}"

if [[ "${MH_SMOKE_LEGACY:-0}" == "1" ]]; then
  TASKS="${MH_SMOKE_TASKS:-3}"
  exec python3 scripts/meta-harness/meta_harness.py --tasks "${TASKS}" \
    --min-mean-score "${MH_MIN_MEAN_SCORE}" \
    --min-finalize-rate "${MH_MIN_FINALIZE_RATE}"
else
  exec python3 scripts/meta-harness/meta_harness.py --paper-smoke \
    --min-mean-score "${MH_MIN_MEAN_SCORE}" \
    --min-finalize-rate "${MH_MIN_FINALIZE_RATE}"
fi
