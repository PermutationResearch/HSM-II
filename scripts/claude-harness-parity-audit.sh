#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
CLAUDE_UNPACKED="$ROOT/external/claude-code-from-npm/package/unpacked/src"
CLAUDE_CLI="$ROOT/external/claude-code-from-npm/package/cli.js"
HARNESS_RUNNER="$ROOT/services/claude-harness/src/runner.ts"
HARNESS_SERVER="$ROOT/services/claude-harness/src/server.ts"
UP_SCRIPT="$ROOT/scripts/company-os-up.sh"

required_files=(
  "$CLAUDE_UNPACKED/query.ts"
  "$CLAUDE_UNPACKED/services/tools/toolOrchestration.ts"
  "$CLAUDE_UNPACKED/services/tools/toolExecution.ts"
  "$CLAUDE_UNPACKED/services/tools/StreamingToolExecutor.ts"
  "$CLAUDE_UNPACKED/services/tools/toolHooks.ts"
  "$CLAUDE_UNPACKED/services/mcp/client.ts"
  "$CLAUDE_UNPACKED/services/mcp/config.ts"
  "$CLAUDE_UNPACKED/services/mcp/elicitationHandler.ts"
  "$CLAUDE_UNPACKED/Tool.ts"
  "$CLAUDE_UNPACKED/query/deps.ts"
)

echo "== Claude Harness Parity Audit =="
echo "root: $ROOT"

echo ""
echo "-- required unpacked Claude files --"
missing=0
for f in "${required_files[@]}"; do
  if [[ -f "$f" ]]; then
    echo "ok   $f"
  else
    echo "MISS $f"
    missing=1
  fi
done

echo ""
echo "-- runtime wiring checks --"
if [[ -f "$CLAUDE_CLI" ]]; then
  echo "ok   claude cli exists: $CLAUDE_CLI"
else
  echo "MISS claude cli: $CLAUDE_CLI"
  missing=1
fi

if rg -q "HSM_CLAUDE_CLI_PATH" "$HARNESS_RUNNER"; then
  echo "ok   runner uses HSM_CLAUDE_CLI_PATH"
else
  echo "MISS runner does not use HSM_CLAUDE_CLI_PATH"
  missing=1
fi

if rg -q "writeMcpConfig" "$HARNESS_RUNNER" && rg -q -- "--mcp-config" "$HARNESS_RUNNER"; then
  echo "ok   runner injects MCP config"
else
  echo "MISS runner MCP config injection"
  missing=1
fi

if rg -q "/elicit/respond/" "$HARNESS_SERVER"; then
  echo "ok   server exposes elicitation response proxy"
else
  echo "MISS server elicitation response proxy"
  missing=1
fi

# Company task execution answers 410 for claude_harness/ax_harness, so the
# claude backend must keep this sidecar opt-in rather than force or require it.
if rg -q 'HSM_CLAUDE_HARNESS_REQUIRED="\$\{HSM_CLAUDE_HARNESS_REQUIRED:-0\}"' "$UP_SCRIPT" \
  && ! rg -q '^  export HSM_CLAUDE_HARNESS_REQUIRED=1$' "$UP_SCRIPT" \
  && rg -q '^  export HSM_EXECUTOR=1$' "$UP_SCRIPT" \
  && rg -q '^  export HSM_CLAUDE_CLI_REQUIRE_LOCAL=1$' "$UP_SCRIPT"; then
  echo "ok   launcher defaults: sidecar opt-in + executor on + local claude cli required"
else
  echo "MISS launcher defaults: claude backend must keep the sidecar opt-in"
  missing=1
fi

echo ""
echo "-- typed builds --"
npm --prefix "$ROOT/services/claude-harness" run -s typecheck >/dev/null
echo "ok   claude-harness typecheck"
"$ROOT/web/company-console/node_modules/.bin/tsc" --noEmit -p "$ROOT/web/company-console/tsconfig.json" >/dev/null
echo "ok   company-console typecheck"

if [[ "$missing" -ne 0 ]]; then
  echo ""
  echo "RESULT: FAIL (missing requirements)"
  exit 1
fi

echo ""
echo "RESULT: PASS"
