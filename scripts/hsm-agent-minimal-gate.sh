#!/usr/bin/env bash
set -euo pipefail

repo_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
binary_path="${1:-$repo_dir/target/release/hsm_agent}"

if [[ ! -x "$binary_path" ]]; then
  printf 'minimal gate: binary is missing or not executable: %s\n' "$binary_path" >&2
  printf 'build it with: RUSTC_WRAPPER= bash scripts/cargo-reliable.sh build -p hsm-agent-cli --bin hsm_agent --release\n' >&2
  exit 2
fi

tree_output="$(cd "$repo_dir" && RUSTC_WRAPPER= cargo tree -p hsm-agent-cli --edges no-dev)"
for forbidden in hyper-stigmergy company-os-core company-os-api sqlx wasmtime schemars hsm-agent-tools-macros; do
  if [[ "$tree_output" == *"$forbidden"* ]]; then
    printf 'minimal gate: forbidden dependency found: %s\n' "$forbidden" >&2
    exit 1
  fi
done

core_tree="$(cd "$repo_dir" && RUSTC_WRAPPER= cargo tree -p hsm-agent-core --edges normal)"
if [[ "$core_tree" == *"tokio v"* ]]; then
  printf 'minimal gate: hsm-agent-core normal dependency graph contains Tokio\n' >&2
  exit 1
fi

if ! rg -q '^default = \[\]$' "$repo_dir/crates/hsm-agent-tools/Cargo.toml"; then
  printf 'minimal gate: hsm-agent-tools must default to the typed ABI only\n' >&2
  exit 1
fi
tools_default_tree="$(cd "$repo_dir" && RUSTC_WRAPPER= cargo tree -p hsm-agent-tools --edges normal)"
for forbidden in schemars hsm-agent-tools-macros; do
  if [[ "$tools_default_tree" == *"$forbidden"* ]]; then
    printf 'minimal gate: default tool ABI includes optional schema dependency: %s\n' "$forbidden" >&2
    exit 1
  fi
done

if rg -q '\.emit\(' \
  "$repo_dir/crates/hsm-agent-core/src/agent.rs" \
  "$repo_dir/crates/hsm-agent-transport/src/executor.rs" \
  "$repo_dir/crates/hsm-agent-transport/src/replay.rs" \
  "$repo_dir/crates/hsm-agent-transport/src/retry.rs"; then
  printf 'minimal gate: baseline event path eagerly constructs payloads; use EventSink::emit_lazy\n' >&2
  exit 1
fi

cli_direct_tree="$(cd "$repo_dir" && RUSTC_WRAPPER= cargo tree -p hsm-agent-cli --edges normal --depth 1)"
if [[ "$cli_direct_tree" == *"reqwest v"* ]]; then
  printf 'minimal gate: hsm-agent-cli directly owns Reqwest instead of a provider adapter\n' >&2
  exit 1
fi
if [[ "$cli_direct_tree" != *"hsm-agent-provider-http"* ]]; then
  printf 'minimal gate: canonical HTTP provider adapter is missing from the CLI seam\n' >&2
  exit 1
fi

binary_bytes="$(stat -f%z "$binary_path" 2>/dev/null || stat -c%s "$binary_path")"
if (( binary_bytes > 12 * 1024 * 1024 )); then
  printf 'minimal gate: release binary is %s bytes, above 12 MiB\n' "$binary_bytes" >&2
  exit 1
fi

probe_dir="$(mktemp -d "${TMPDIR:-/tmp}/hsm-agent-minimal.XXXXXX")"
trap 'rm -f "$probe_dir/journal.jsonl" "$probe_dir/no-config.err" "$probe_dir/provider.err"; rmdir "$probe_dir"' EXIT

set +e
no_config_output="$(printf 'stdin accepted\n' | "$binary_path" --session-id minimal-no-config 2>"$probe_dir/no-config.err")"
no_config_status=$?
set -e
if [[ "$no_config_status" -ne 2 || "$no_config_output" != *'provider-base-url'* ]]; then
  printf 'minimal gate: stdin/config acceptance contract failed\n' >&2
  exit 1
fi

# A raw model must fail admission before the loopback provider is contacted.
provider_args=(
  --provider-base-url http://127.0.0.1:1/v1
  --model minimal-gate
  --session-id minimal-compact
  --max-attempts 1
)
unset HSM_AGENT_VERIFIED_HOST_MODEL_BINDING HSM_ACP_VERIFIED_HOST_MODEL_BINDING
set +e
unbound_output="$(printf 'stdin accepted\n' | "$binary_path" "${provider_args[@]}" 2>"$probe_dir/provider.err")"
unbound_status=$?
set -e
if [[ "$unbound_status" -ne 2 || "$unbound_output" != *'HSM_AGENT_VERIFIED_HOST_MODEL_BINDING is required'* ]]; then
  printf 'minimal gate: expected rejection of a raw model without a host binding\n' >&2
  exit 1
fi

# Only the local refused-connection probe gets this synthetic host fixture.
binding='{
  "schema":"hsm.company_os.host_model_binding.v1",
  "provider":"ollama",
  "model":"minimal-gate",
  "effective_model":"minimal-gate",
  "source":"company_adopted_fallback",
  "attestation":{"authority":"company_os","reference":"fixture:minimal-gate"},
  "fallback_policy":"company_adopted",
  "fallback_reason":"loopback-only compact event test"
}'
set +e
provider_output="$(printf 'stdin accepted\n' | HSM_AGENT_VERIFIED_HOST_MODEL_BINDING="$binding" \
  "$binary_path" "${provider_args[@]}" 2>"$probe_dir/provider.err")"
provider_status=$?
set -e
if [[ "$provider_status" -ne 1 || "$provider_output" != *'"event_detail":"compact"'* ]]; then
  printf 'minimal gate: compact event contract failed\n' >&2
  exit 1
fi
if [[ "$provider_output" == *'"input":'* ]]; then
  printf 'minimal gate: full model input leaked into compact events\n' >&2
  exit 1
fi
if [[ -e "$probe_dir/journal.jsonl" ]]; then
  printf 'minimal gate: journal was created without explicit --journal-path\n' >&2
  exit 1
fi

printf 'minimal gate: passed (binary=%s bytes, stdin-before-runtime contract, dependency isolation, compact events, opt-in journal)\n' "$binary_bytes"
