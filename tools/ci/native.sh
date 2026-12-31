#!/usr/bin/env bash
# Offline agent, project, cache and transport checks. No live provider probes.
set -euo pipefail
: "${KNOWLEDGE_BIN_DIR:?Set KNOWLEDGE_BIN_DIR to the trusted built tools}"
: "${HSM_AGENT_BIN:?Set HSM_AGENT_BIN to the built Rust transport}"
agent=${AGENT_BIN:-$KNOWLEDGE_BIN_DIR/code-agent}
web=${BLOOD_WEB_BIN:-$KNOWLEDGE_BIN_DIR/blood-web}
for exe in "$agent" "$web" "$HSM_AGENT_BIN" "$KNOWLEDGE_BIN_DIR"/{checkout,flywheel,issues,blood-knowledge}; do
  [[ $exe = /* && -f $exe && -x $exe ]] || { echo "Need absolute executable path: $exe" >&2; exit 2; }
done
cd "$(dirname "$0")/../.."
# Inventory supplies its tracked selection. Direct use includes all offline integrations.
if [ "$#" -eq 0 ]; then
  set -- tools/agent/{engines,inference-cache,knowledge,native-reader,project}.test.mjs \
    tools/knowledge/*.test.mjs tools/flywheel/*.test.mjs
fi
home=$(mktemp -d)
trap 'rm -rf "$home"' EXIT
node=$(command -v node)
env -i HOME="$home" PATH="$(dirname "$node"):/usr/bin:/bin:/usr/sbin:/sbin" \
  AGENT_BIN="$agent" CODE_AGENT_BIN="$agent" HSM_AGENT_BIN="$HSM_AGENT_BIN" BLOOD_WEB_BIN="$web" \
  KNOWLEDGE_BIN_DIR="$KNOWLEDGE_BIN_DIR" CHECKOUT_BIN="$KNOWLEDGE_BIN_DIR/checkout" \
  FLYWHEEL_BIN="$KNOWLEDGE_BIN_DIR/flywheel" ISSUES_BIN="$KNOWLEDGE_BIN_DIR/issues" \
  BLOOD_REQUIRE_COMPLETE=1 "$node" --test --test-reporter="$PWD/tools/ci/reporter.mjs" \
  --test-concurrency=1 --test-timeout=120000 "$@"
