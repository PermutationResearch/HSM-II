#!/usr/bin/env bash
# Verify extracted harness packages: claude-harness (@ax-llm/ax) + agent-chat-harness.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

echo "== claude-harness (Ax LLM + Claude CLI) =="
npm --prefix "$ROOT/services/claude-harness" install --silent
npm --prefix "$ROOT/services/claude-harness" run -s typecheck
node -e "const p=require('$ROOT/services/claude-harness/package.json'); if(!p.dependencies['@ax-llm/ax']) process.exit(1)"
test -f "$ROOT/services/claude-harness/src/ax_runner.ts"
test -f "$ROOT/services/claude-harness/src/runner.ts"
echo "ok   @ax-llm/ax present; ax_runner.ts + runner.ts"

echo "== agent-chat-harness (Console NDJSON proxy) =="
npm --prefix "$ROOT/services/agent-chat-harness" install --silent
npm --prefix "$ROOT/services/agent-chat-harness" run -s typecheck
test -f "$ROOT/services/agent-chat-harness/src/runner.ts"
echo "ok   agent-chat-harness typecheck"

echo "== Rust worker_intent (collaborative planning) =="
python3 "$ROOT/scripts/rust-test-feedback.py" --module worker_intent --full

echo "All extracted harness checks passed."
