#!/usr/bin/env bash
# Run one APEX-Agents task (or a directory of tasks) through Harbor with the
# Claude Agent SDK agent in scripts/apex_claude_sdk_agent.py.  The agent runs
# on this machine and uses the local `claude` login (subscription), so no
# model API key is needed for the agent; the grader still reads .env.
#
#   scripts/apex-claude-sdk-run.sh <task-dir> [run-name] [extra harbor args...]
#
#   APEX_MODEL     model for harbor -m (default anthropic/claude-opus-5)
#   APEX_ENV_FILE  .env for the grader (default ~/apex_loop_truncated_tools_agent/.env)
#
# Output: runs/apex/<run-name>/{harbor.log,jobs/}
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TASK="${1:?usage: $0 <task-dir> [run-name] [harbor args...]}"
shift
RUN="${1:-$(basename "$TASK")-claude-sdk-$(date +%Y%m%d-%H%M%S)}"
[ $# -gt 0 ] && shift
OUT="$ROOT/runs/apex/$RUN"
MODEL="${APEX_MODEL:-anthropic/claude-opus-5}"
ENV_FILE="${APEX_ENV_FILE:-$HOME/apex_loop_truncated_tools_agent/.env}"

mkdir -p "$OUT"
# A shell that is itself inside Claude Code exports session variables the
# benchmark's claude must not inherit.
for v in $(env | grep -E '^(CLAUDECODE|CLAUDE_PID|CLAUDE_EFFORT|CLAUDE_CODE_|CLAUDE_AGENT_SDK|CLAUDE_PREVIEW)' | cut -d= -f1); do
  [ "$v" = "CLAUDE_CODE_OAUTH_TOKEN" ] || unset "$v"
done

# Overlays: publish the world MCP port to the host, and stretch the world's
# MCP warm-up for QEMU emulation (the hook must sit in a VM-mounted dir).
export APEX_RUNS_DIR="$ROOT/runs/apex"
mkdir -p "$APEX_RUNS_DIR/_overlays"
cp "$ROOT/scripts/apex-world-timeout-sitecustomize.py" "$APEX_RUNS_DIR/_overlays/"
OVERLAYS="[\"$ROOT/scripts/apex-world-port-overlay.yaml\", \"$ROOT/scripts/apex-world-qemu-timeout-overlay.yaml\"]"

# Harbor bounds `compose up --wait` by the task's build_timeout_sec (600 s);
# an emulated world needs longer than that to pass its healthcheck.
BUILD_TIMEOUT_MULTIPLIER="${APEX_BUILD_TIMEOUT_MULTIPLIER:-3}"

args=(run -p "$TASK"
  -a scripts.apex_claude_sdk_agent:ApexClaudeSdkAgent -m "$MODEL"
  --ek "extra_docker_compose=$OVERLAYS"
  --environment-build-timeout-multiplier "$BUILD_TIMEOUT_MULTIPLIER"
  -n 1 -y --job-name "$RUN" -o "$OUT/jobs")
[ -f "$ENV_FILE" ] && args+=(--env-file "$ENV_FILE")

cd "$ROOT"
echo "[apex-claude-sdk-run] $RUN -> $OUT" | tee "$OUT/harbor.log"
PYTHONPATH="$ROOT" harbor "${args[@]}" "$@" 2>&1 | tee -a "$OUT/harbor.log"
exit "${PIPESTATUS[0]}"
