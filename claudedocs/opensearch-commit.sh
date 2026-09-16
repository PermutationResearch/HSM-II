#!/usr/bin/env bash
# Commit the 2026-09-15 OpenSearch / eval / retrieval work from this checkout
# WITHOUT sweeping up other sessions' uncommitted edits in the shared files.
#
# 1. clears a stale .git/index.lock only if no git process is running
# 2. stages HEAD + only this work's hunks for the five shared files
#    (mod.rs, hsm_console.rs, docker-compose.company-os.yml, .env.example, Dockerfile)
# 3. stages the wholly-owned files
# 4. shows the staged stat and commits on the current branch
set -euo pipefail
cd "$(dirname "$0")/.."
if [[ -f .git/index.lock ]]; then
  if pgrep -f "git (commit|add|rebase|merge|update-index|apply)" >/dev/null; then
    echo "a git process is running; not touching .git/index.lock" >&2; exit 1
  fi
  echo "removing stale .git/index.lock ($(stat -f %Sm .git/index.lock))"; rm -f .git/index.lock
fi
python3.12 claudedocs/opensearch-commit-stage-mine.py
git add \
  src/company_os/otel_projection.rs tests/otel_projection_planner.rs \
  src/bin/hsm_otel_ledger_backfill.rs src/bin/hsm_memory_embed_backfill.rs \
  docker-compose.observability.yml \
  config/observability/data-prepper/pipelines.yaml config/observability/data-prepper/data-prepper-config.yaml \
  config/observability/opensearch-dashboards/opensearch_dashboards.yml \
  config/observability/opensearch/otel-span-index-template.json \
  scripts/observability-opensearch-bootstrap.sh scripts/observability-dashboards-bootstrap.sh scripts/pgvector-sweep.sh \
  scripts/meta-harness/evaluate_turn.py scripts/meta-harness/test_evaluate_turn_ax.py schemas/company_eval_pack.v1.json \
  docs/company-os/eval-pack-and-scoring-contract.md docs/company-os/OPENSEARCH_AGENT_TRACES.md \
  src/otel.rs Cargo.toml src/company_os/intelligence_operator.rs \
  src/company_os/live_scoring.rs tests/live_scoring_signals.rs
git diff --cached --stat
git commit -F - <<'MSG'
feat(observability): OpenSearch Agent Traces projection, eval token budget, memory embedding backfill

- Ledger -> OpenTelemetry span projection (GenAI semconv) with deterministic ids,
  attribute allowlist and redaction; background loop behind otlp-telemetry;
  one-shot backfill bin; 12 planner tests (tests/otel_projection_planner.rs)
- OpenSearch + Dashboards + Data Prepper compose overlay, otel output format,
  leaf-only keyword span template, OpenSearch and Dashboards bootstrap scripts,
  runbook with verified PPL cookbook (273 traces / 354 spans, zero bulk errors)
- Eval packs: hard safety.max_total_tokens gate (tokens_over_budget), schema + docs + tests
- Memory: hsm_memory_embed_backfill (35,818 vectors backfilled for the canonical
  company, same embedding space verified by re-embedding), pgvector sweep script
- Release image builds hsm_console with otlp-telemetry; batch OTLP exporter
- Dream routing tick: idempotency guard so identical snapshots are not appended
  (182,108 duplicate memory rows found; bead hsm-pg2m)
- Live scoring loop (HSM_LIVE_SCORING=1): three deterministic signals per finished run
  recorded as eval-run instrument + quality verdict + governed receipt (hsm-va1j)
- Projection reads desktop turn-receipt evidence (usage + MCP tools) into spans;
  desktop client patch lives in the external/company-os-desktop fork (own repo; hsm-uuff)

Co-Authored-By: Claude Fable 5.1 <noreply@anthropic.com>
MSG
git log --oneline -1
