#!/usr/bin/env bash
# Reproducible parity/security-regression gate for the pinned nanocodex adoption.
#
# The source-anchor checks prevent a green local suite from being described as
# "upstream parity" after the vendored reference or the mapped behaviors move.
# The package suites then exercise the HSM implementations of those observable
# contracts plus the deliberate Company OS safety deviations.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PIN="81386c9885c96c91fba235d634e391b198e660f1"

cd "${ROOT_DIR}"

require_text() {
  local file="$1"
  local text="$2"
  local contract="$3"
  if ! grep -Fq -- "${text}" "${file}"; then
    echo "FAIL: ${contract}: expected source anchor is absent from ${file}" >&2
    exit 1
  fi
}

echo "[1/7] verifying pinned upstream tree"
bash scripts/check-vendored-nanocodex.sh
require_text third_party/nanocodex/PROVENANCE.md "${PIN}" "pinned provenance"

echo "[2/7] verifying upstream-to-local contract anchors"
# Event loop: bounded queue; prompt validation before enqueue; Turn via oneshot;
# driver-owned sequential execution; dropping the result receiver is harmless.
require_text third_party/nanocodex/crates/nanocodex/src/agent.rs \
  'const COMMAND_CAPACITY: usize = 8;' "event-loop queue"
require_text third_party/nanocodex/crates/nanocodex/src/agent.rs \
  'drop(result.send(outcome));' "drop-safe turn delivery"
require_text crates/hsm-agent-core/src/agent.rs \
  'const COMMAND_CAPACITY: usize = 8;' "local event-loop queue"
require_text crates/hsm-agent-core/src/agent.rs \
  'turns_execute_strictly_in_submission_order' "local sequential driver proof"
require_text crates/hsm-agent-core/src/agent.rs \
  'dropping_the_turn_handle_does_not_stop_the_driver' "local drop-safe turn proof"

# Context: cap tool text while preserving non-text parts; synthesize aborted
# outputs for missing calls; discard orphan outputs; track server usage + tail.
require_text third_party/nanocodex/crates/nanocodex/src/model/context_manager.rs \
  'fn prompt_repairs_do_not_mutate_raw_history()' "upstream prompt repair"
require_text third_party/nanocodex/crates/nanocodex/src/model/context_manager.rs \
  'fn history_truncates_tool_text_but_preserves_images()' "upstream tool truncation"
require_text crates/hsm-agent-context/tests/budgeting.rs \
  'fn prompt_repair_synthesizes_aborted_outputs_and_drops_orphans()' "local prompt repair"
require_text crates/hsm-agent-context/tests/budgeting.rs \
  'fn tool_output_text_is_capped_at_record_time_with_receipts()' "local receipted truncation"
require_text crates/hsm-agent-context/tests/budgeting.rs \
  'fn active_tokens_combine_reported_total_with_local_tail()' "local token accounting"

# Tool calling: one heterogeneous validated registry, typed JSON decode, async
# execution, serialized result, and failed (not panicking) invalid calls.
require_text third_party/nanocodex/crates/nanocodex-tools/src/runtime.rs \
  'async fn registered_tool_is_described_and_receives_typed_input()' "upstream tool dispatch"
require_text crates/hsm-agent-tools/tests/macro_tools.rs \
  'async fn execute_decodes_awaits_and_serializes()' "local typed tool dispatch"
require_text crates/hsm-agent-tools/tests/macro_tools.rs \
  'async fn unknown_fields_and_bad_types_are_decode_errors_not_panics()' "local invalid-call handling"
require_text crates/hsm-agent-tools/tests/macro_tools.rs \
  'fn registry_validates_names_at_build_time()' "local registry validation"

# Deliberate stronger HSM deviations: raw Node execution is replaced by the
# governed executor, and ambiguous provider outcomes cannot be blindly replayed.
require_text crates/hsm-agent-tools/src/code_mode.rs \
  'No raw `node` host.' "governed code-mode boundary"
require_text crates/hsm-agent-transport/tests/stack.rs \
  'async fn ambiguous_failure_fails_closed_for_reconcile_only()' "ambiguous-dispatch fail-closed proof"
require_text crates/hsm-agent-transport/tests/stack.rs \
  'async fn ambiguous_failure_retries_with_same_key_for_idempotency_capable()' "idempotent retry proof"

echo "[3/7] event-loop lifecycle parity"
cargo test -p hsm-agent-core

echo "[4/7] context-management parity"
cargo test -p hsm-agent-context

echo "[5/7] typed tool-calling and governed code-mode protocol parity"
cargo test -p hsm-agent-tools --all-features

echo "[6/7] shared runtime and capability-gated transport regression"
cargo test -p hsm-agent-runtime -p hsm-agent-transport

echo "[7/7] governed executor boundary regression"
npm --prefix services/executor test

echo "OK: nanocodex parity/security regression passed at ${PIN}"
