#!/usr/bin/env bash
# Offline + optional LLM smoke: build → synthetic eval artifacts → Trace2Skill import/merge
# → synthetic World fixture + Trace2Skill apply. Optionally run hsm-eval and `lbug` compile check.
#
# Usage (from repo root):
#   ./scripts/smoke_e2e.sh
#
# Required:
#   SMOKE_WORLD_FIXTURE  Verified synthetic EmbeddedGraphStore bincode snapshot.
# Optional:
#   SMOKE_RUN_LLM=1     Also run hsm-eval with the selected provider's credentials.
#   SMOKE_PROVIDER     One of openai, anthropic, xai, openrouter, ollama for a live run.
#   SMOKE_CHAT=1        Run maintained canonical runtime + headless CLI fixture contracts.
#   SMOKE_CHECK_LBUG=1  Run `cargo check --features lbug` (needs CMake + lbug build deps)
#
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

die() { echo "smoke_e2e: $*" >&2; exit 1; }

ARTIFACT_DIR=""
if [[ -n "${HSM_CI_COGNITIVE_ARTIFACT_DIR:-}" ]]; then
  ARTIFACT_DIR="$(cd "$HSM_CI_COGNITIVE_ARTIFACT_DIR" && pwd)"
  node "$ROOT/scripts/ci-cognitive-artifact.mjs" verify --directory "$ARTIFACT_DIR" \
    --revision "${GITHUB_SHA:?prebuilt smoke requires current source SHA}" --variant default \
    --toolchain "${CI_COGNITIVE_TOOLCHAIN:?}" --target "${CI_COGNITIVE_TARGET:?}" \
    --platform "${RUNNER_OS:?}/${RUNNER_ARCH:?}" \
    --run-id "${GITHUB_RUN_ID:?}" --attempt "${GITHUB_RUN_ATTEMPT:?}"
  export SMOKE_WORLD_FIXTURE="$ARTIFACT_DIR/world.bincode"
  [[ "${SMOKE_CHAT:-}" != "1" ]] || die "prebuilt consumers require the separate canonical-chat job; they cannot rebuild chat tests"
  [[ "${SMOKE_CHECK_LBUG:-}" != "1" ]] || die "prebuilt default artifacts cannot substitute for the separate lbug compile gate"
fi

run_trace() {
  if [[ -n "$ARTIFACT_DIR" ]]; then
    "$ARTIFACT_DIR/hsm_trace2skill" "$@"
  else
    cargo run -q -p hyper-stigmergy --bin hsm_trace2skill -- "$@"
  fi
}

run_eval() {
  if [[ -n "$ARTIFACT_DIR" ]]; then
    "$ARTIFACT_DIR/hsm-eval" "$@"
  else
    cargo run -q -p hyper-stigmergy --bin hsm-eval -- "$@"
  fi
}

if [[ "${SMOKE_RUN_LLM:-}" == "1" ]]; then
  provider="${SMOKE_PROVIDER:-${HSM_LLM_PROVIDER_ORDER:-}}"
  if [[ -z "$provider" ]]; then
    case "${DEFAULT_LLM_MODEL:-}" in
      claude*) provider=anthropic ;;
      grok*) provider=xai ;;
      gpt*) provider=openai ;;
      *)
        if [[ -n "${OLLAMA_MODEL:-}" ]]; then
          provider=ollama
        else
          candidates=()
          [[ -z "${OPENAI_API_KEY:-}" ]] || candidates+=(openai)
          [[ -z "${ANTHROPIC_API_KEY:-}" ]] || candidates+=(anthropic)
          [[ -z "${XAI_API_KEY:-}" ]] || candidates+=(xai)
          [[ -z "${OPENROUTER_API_KEY:-}" ]] || candidates+=(openrouter)
          [[ -z "${OLLAMA_URL:-}" ]] || candidates+=(ollama)
          [[ "${#candidates[@]}" == 1 ]] || die "Set SMOKE_PROVIDER to one intended provider; no fallback chain is allowed."
          provider="${candidates[0]}"
        fi
        ;;
    esac
  fi
  case "$provider" in
    openai) [[ -n "${OPENAI_API_KEY:-}" ]] || die "openai requires OPENAI_API_KEY" ;;
    anthropic) [[ -n "${ANTHROPIC_API_KEY:-}" ]] || die "anthropic requires ANTHROPIC_API_KEY" ;;
    xai) [[ -n "${XAI_API_KEY:-}" ]] || die "xai requires XAI_API_KEY" ;;
    openrouter) [[ -n "${OPENROUTER_API_KEY:-}" ]] || die "openrouter requires OPENROUTER_API_KEY" ;;
    ollama)
      export OLLAMA_URL="${OLLAMA_URL:-http://127.0.0.1:11434}"
      curl --fail --silent --show-error --max-time 5 "${OLLAMA_URL%/}/api/tags" >/dev/null \
        || die "configured Ollama endpoint is unavailable; no retry"
      export DEFAULT_LLM_MODEL="${OLLAMA_MODEL:?ollama smoke requires OLLAMA_MODEL}"
      ;;
    *) die "Unknown or multiple SMOKE_PROVIDER values: $provider" ;;
  esac
  [[ -n "${DEFAULT_LLM_MODEL:-}" ]] || die "live smoke requires an explicit DEFAULT_LLM_MODEL"
  export SMOKE_PROVIDER="$provider" HSM_LLM_PROVIDER_ORDER="$provider"
  export HSM_LLM_MAX_RETRIES=0 HSM_EVAL_CACHE_DIR=""
  export RUST_LOG="warn,hyper_stigmergy::llm::client=info" NO_COLOR=1
fi

[[ -n "${SMOKE_WORLD_FIXTURE:-}" && -f "$SMOKE_WORLD_FIXTURE" && -s "$SMOKE_WORLD_FIXTURE" ]] \
  || die "SMOKE_WORLD_FIXTURE must name a verified synthetic World bincode snapshot. Generate it with the ci_smoke_world_fixture integration test; retired personal_agent bootstrap is not available."
WORLD_FIXTURE="$(cd "$(dirname "$SMOKE_WORLD_FIXTURE")" && pwd)/$(basename "$SMOKE_WORLD_FIXTURE")"

if [[ "${SMOKE_CHAT:-}" == "1" ]]; then
  # The retired personal agent combined chat transport with its own World.
  # Current chat semantics belong to the canonical runtime/CLI fixtures;
  # World persistence and live provider execution are checked separately below.
  bash scripts/cargo-reliable.sh test --locked -p hsm-agent-runtime --test conformance -- --include-ignored
  bash scripts/cargo-reliable.sh test --locked -p hsm-agent-cli --test headless_streaming_json -- --include-ignored
fi

echo "== Build core binaries"
if [[ -z "$ARTIFACT_DIR" ]]; then
  cargo build -q -p hyper-stigmergy --features ollama-provider,tui-surfaces --bin hsm-eval --bin hsm_trace2skill
fi

ART="$ROOT/target/hsm_smoke_artifacts"
STAGE="$ROOT/target/hsm_smoke_home"
rm -rf "$ART"
mkdir -p "$ART/memory"

echo "== Write synthetic eval layout (suite memory/, task se-01 turn 0)"
# Minimal manifest (must use a registered suite name for task_map_for_artifacts).
cat >"$ART/manifest.json" <<'MANIFEST'
{
  "run_id": "smoke",
  "created_unix": 1700000000,
  "git_commit": null,
  "harness": "smoke_e2e",
  "suites": ["memory"],
  "suite_weights": null,
  "tasks_filter": null,
  "task_count": 1,
  "turn_count": 1,
  "parent_run_id": null,
  "artifact_paths": {
    "manifest": "manifest.json",
    "turns_hsm_jsonl": "memory/turns_hsm.jsonl"
  }
}
MANIFEST

# One TurnMetrics line aligned with eval task se-01 / turn 0 (keywords for scoring).
cat >"$ART/memory/turns_hsm.jsonl" <<'JSONL'
{"task_id":"se-01","turn_index":0,"session":1,"requires_recall":false,"response":"We use POST and GET with JWT bearer tokens for tasks, projects, and users per REST practice.","latency_ms":1,"prompt_tokens":10,"completion_tokens":20,"keyword_score":0.85,"llm_calls":1,"error":null,"deterministic_pass":true,"rubric_pass":true,"rubric_composite":0.85,"grounding_applicable":false,"grounding_score":1.0,"grounding_pass":true,"tool_check_applicable":false,"tool_pass":null,"llm_judge_pass":null,"llm_judge_notes":null,"wall_clock_ms":1,"llm_http_requests":1}
JSONL

TRAJ="$ART/traj.jsonl"
MERGED="$ART/merged.json"

echo "== Trace2Skill: import-eval → merge"
run_trace import-eval --artifacts "$ART" --out "$TRAJ"
[[ -s "$TRAJ" ]] || die "empty trajectory JSONL"
run_trace merge --in "$TRAJ" --out "$MERGED"
[[ -s "$MERGED" ]] || die "empty merged.json"

echo "== Synthetic World fixture + apply (isolated HSMII_HOME + cwd)"
rm -rf "$STAGE"
mkdir -p "$STAGE"
cp "$WORLD_FIXTURE" "$STAGE/world_state.ladybug.bincode"
export HSMII_HOME="$STAGE"
(
  cd "$STAGE"
  run_trace apply --merged "$MERGED"
  [[ -s world_state.ladybug.bincode ]] || die "Trace2Skill apply did not persist the synthetic World"
)
echo "  (world + skill ingest under $STAGE)"

if [[ "${SMOKE_RUN_LLM:-}" == "1" ]]; then
  echo "== hsm-eval (multi-suite slice, artifacts refresh)"
  EVAL_ART="$ROOT/target/hsm_smoke_eval_out"
  rm -rf "$EVAL_ART"
  EVAL_LOG="$ROOT/target/hsm_smoke_eval.log"
  run_eval --suites "memory:1,tool:1,council:1" --limit 2 --artifacts "$EVAL_ART" 2>&1 | tee "$EVAL_LOG"
  python3 - "$EVAL_ART" "$EVAL_LOG" "$SMOKE_PROVIDER" <<'PY'
import json, re, sys
from pathlib import Path

root, log, expected_provider = Path(sys.argv[1]), Path(sys.argv[2]), sys.argv[3]
manifest = json.loads((root / "manifest.json").read_text())
expected = manifest.get("turn_count")
if type(expected) is not int or expected <= 0 or manifest.get("task_count", 0) <= 0:
    raise SystemExit("live eval selected zero tasks/turns")
suites = manifest.get("suites", [])
if set(suites) != {"memory", "tool", "council"} or len(suites) != 3:
    raise SystemExit("live eval did not run every requested suite")
calls = 0
for side in ("baseline", "hsm"):
    rows = []
    identities = set()
    for suite in suites:
        path = root / suite / f"turns_{side}.jsonl"
        current = [json.loads(line) for line in path.read_text().splitlines() if line.strip()]
        if not current:
            raise SystemExit(f"{suite}/{side} selected zero turns")
        for row in current:
            identity = (suite, row.get("task_id"), row.get("turn_index"), row.get("session"))
            if not row.get("task_id") or identity in identities:
                raise SystemExit(f"{suite}/{side} has missing or duplicate turn identity")
            identities.add(identity)
            if "error" not in row or row["error"] is not None or not str(row.get("response", "")).strip():
                raise SystemExit(f"{suite}/{side} contains a failed or empty runtime turn")
            if type(row.get("llm_calls")) is not int or row["llm_calls"] <= 0:
                raise SystemExit(f"{suite}/{side} did not execute an LLM call")
            calls += row["llm_calls"]
        rows.extend(current)
    if len(rows) != expected:
        raise SystemExit(f"{side}: expected {expected} turns, got {len(rows)}")
# TurnMetrics has no provider field. Verify the actual client's successful
# dispatch logs instead of inventing provider evidence in those JSONL records.
text = re.sub(r"\x1b\[[0-9;]*m", "", log.read_text())
providers = []
for line in text.splitlines():
    if "LLM request succeeded" in line:
        match = re.search(r'\bprovider=(?:"([^"]+)"|([\w-]+))', line)
        if not match:
            raise SystemExit("successful dispatch log omitted provider identity")
        providers.append(match[1] or match[2])
if len(providers) < calls or any(provider != expected_provider for provider in providers):
    raise SystemExit("live eval lacks matching successful provider dispatch evidence")
print(f"validated {expected} baseline and HSM turns on {expected_provider}; no runtime errors")
PY
  echo "== Trace2Skill from real eval artifacts"
  TRAJ2="$EVAL_ART/traj_from_eval.jsonl"
  run_trace import-eval --artifacts "$EVAL_ART" --out "$TRAJ2"
  [[ -s "$TRAJ2" ]] || die "import-eval from hsm-eval artifacts produced no rows"
  echo "  wrote $TRAJ2 ($(wc -l < "$TRAJ2") lines)"
else
  echo "== Skip hsm-eval (set SMOKE_RUN_LLM=1 and configure an LLM to include it)"
fi

if [[ "${SMOKE_CHECK_LBUG:-}" == "1" ]]; then
  echo "== cargo check --features lbug (optional native graph; may fail without CMake)"
  # `full` keeps this the product composition; `--no-default-features` alone is
  # the core-only build (docs/company-os/PLUGIN_RING.md).
  cargo check -q -p hyper-stigmergy --no-default-features --features lbug,full || {
    echo "smoke_e2e: lbug check failed — install CMake / lbug deps or omit SMOKE_CHECK_LBUG=1" >&2
    exit 1
  }
else
  echo "== Skip lbug (set SMOKE_CHECK_LBUG=1 to compile with Ladybug primary feature)"
fi

echo "== Smoke OK"
