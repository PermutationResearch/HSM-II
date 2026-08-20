#!/usr/bin/env bash
set -euo pipefail

# Regression wrapper for the measurable minimal-runtime budgets. It is
# intentionally stricter than the descriptive measurement command: a denied
# syscall tracer is reported as blocked, and a cold-start budget regression is
# a failure rather than a warning.

repo_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
binary_path="${1:-$repo_dir/target/release/hsm_agent}"
budget_ms="${HSM_AGENT_STARTUP_BUDGET_MS:-20}"
rss_budget_kib="${HSM_AGENT_RSS_BUDGET_KIB:-9216}"
require_syscall_trace="${HSM_AGENT_REQUIRE_SYSCALL_TRACE:-0}"
output_path="$(mktemp "${TMPDIR:-/tmp}/hsm-agent-minimal-regression.XXXXXX")"
cleanup() { rm -f "$output_path"; }
trap cleanup EXIT

set +e
HSM_AGENT_STARTUP_TRACE=1 bash "$repo_dir/scripts/hsm-agent-minimal-measure.sh" "$binary_path" >"$output_path" 2>&1
measure_status=$?
set -e
cat "$output_path"
if [[ "$measure_status" -ne 0 ]]; then
  printf 'minimal regression: measurement command failed (status=%s)\n' "$measure_status" >&2
  exit "$measure_status"
fi

binary_sha256="$(sed -n 's/^binary.sha256=//p' "$output_path" | tail -n 1)"
if [[ ! "$binary_sha256" =~ ^[0-9a-f]{64}$ ]]; then
  printf 'minimal regression: measurement did not bind a SHA-256 artifact digest\n' >&2
  exit 1
fi
source_fingerprint="$(sed -n 's/^source.release_graph_fingerprint=//p' "$output_path" | tail -n 1)"
if [[ ! "$source_fingerprint" =~ ^[0-9a-f]{64}$ ]]; then
  printf 'minimal regression: measurement did not fingerprint the direct source graph\n' >&2
  exit 1
fi
git_revision="$(sed -n 's/^source.git_revision=//p' "$output_path" | tail -n 1)"
if [[ ! "$git_revision" =~ ^[0-9a-f]{40}$ ]]; then
  printf 'minimal regression: measurement did not record a Git revision\n' >&2
  exit 1
fi
git_dirty="$(sed -n 's/^source.git_dirty=//p' "$output_path" | tail -n 1)"
if [[ "$git_dirty" != "true" && "$git_dirty" != "false" ]]; then
  printf 'minimal regression: measurement did not classify source dirtiness\n' >&2
  exit 1
fi
stripped="$(sed -n 's/^binary.stripped=//p' "$output_path" | tail -n 1)"
if [[ "$stripped" != "true" && "$stripped" != "false" && "$stripped" != "unknown" ]]; then
  printf 'minimal regression: measurement did not classify stripped state\n' >&2
  exit 1
fi

sampled_command="$(sed -n 's/^pre_input.command=//p' "$output_path" | tail -n 1)"
binary_name="$(basename "$binary_path")"
if [[ "$sampled_command" != *"$binary_name"* ]]; then
  printf 'minimal regression: pre-input probe sampled the wrong process: %s\n' "${sampled_command:-missing}" >&2
  exit 1
fi
probe_pid="$(sed -n 's/^pre_input.pid=//p' "$output_path" | tail -n 1)"
ready_pid="$(sed -n 's/^pre_input.ready_pid=//p' "$output_path" | tail -n 1)"
pid_verified="$(sed -n 's/^pre_input.pid_verified=//p' "$output_path" | tail -n 1)"
if [[ ! "$probe_pid" =~ ^[0-9]+$ || "$ready_pid" != "$probe_pid" || "$pid_verified" != "true" ]]; then
  printf 'minimal regression: pre-input PID self-verification failed (probe=%s ready=%s verified=%s)\n' \
    "${probe_pid:-missing}" "${ready_pid:-missing}" "${pid_verified:-missing}" >&2
  exit 1
fi

rss_kib="$(sed -n 's/^pre_input.rss_kib=//p' "$output_path" | tail -n 1)"
if [[ ! "$rss_kib" =~ ^[0-9]+$ ]]; then
  printf 'minimal regression: pre-input RSS was not reported for hsm_agent\n' >&2
  exit 1
fi
if (( rss_kib > rss_budget_kib )); then
  printf 'minimal regression: pre-input RSS=%s KiB exceeds budget=%s KiB\n' "$rss_kib" "$rss_budget_kib" >&2
  exit 1
fi

threads="$(sed -n 's/^pre_input.threads=//p' "$output_path" | tail -n 1)"
if [[ "$threads" != "1" ]]; then
  printf 'minimal regression: pre-input thread count=%s, expected one\n' "${threads:-missing}" >&2
  exit 1
fi

post_input_status="$(sed -n 's/^post_input_pre_provider.status=//p' "$output_path" | tail -n 1)"
post_input_pid="$(sed -n 's/^post_input_pre_provider.pid=//p' "$output_path" | tail -n 1)"
post_input_ready_pid="$(sed -n 's/^post_input_pre_provider.ready_pid=//p' "$output_path" | tail -n 1)"
post_input_pid_verified="$(sed -n 's/^post_input_pre_provider.pid_verified=//p' "$output_path" | tail -n 1)"
if [[ "$post_input_status" != "measured" || ! "$post_input_pid" =~ ^[0-9]+$ \
  || "$post_input_ready_pid" != "$post_input_pid" || "$post_input_pid_verified" != "true" ]]; then
  printf 'minimal regression: post-input pre-provider PID self-verification failed (status=%s probe=%s ready=%s verified=%s)\n' \
    "${post_input_status:-missing}" "${post_input_pid:-missing}" \
    "${post_input_ready_pid:-missing}" "${post_input_pid_verified:-missing}" >&2
  exit 1
fi
post_input_rss_kib="$(sed -n 's/^post_input_pre_provider.rss_kib=//p' "$output_path" | tail -n 1)"
if [[ ! "$post_input_rss_kib" =~ ^[0-9]+$ ]]; then
  printf 'minimal regression: post-input pre-provider RSS was not reported for hsm_agent\n' >&2
  exit 1
fi
if (( post_input_rss_kib > rss_budget_kib )); then
  printf 'minimal regression: post-input pre-provider RSS=%s KiB exceeds budget=%s KiB\n' \
    "$post_input_rss_kib" "$rss_budget_kib" >&2
  exit 1
fi
post_input_threads="$(sed -n 's/^post_input_pre_provider.threads=//p' "$output_path" | tail -n 1)"
if [[ "$post_input_threads" != "1" ]]; then
  printf 'minimal regression: post-input pre-provider thread count=%s, expected one\n' \
    "${post_input_threads:-missing}" >&2
  exit 1
fi

p95="$(sed -n 's/^cold_launch.p95_ms=//p' "$output_path" | tail -n 1)"
if [[ -z "$p95" ]]; then
  printf 'minimal regression: startup p95 was not reported\n' >&2
  exit 1
fi
if awk -v actual="$p95" -v budget="$budget_ms" 'BEGIN { exit !(actual > budget) }'; then
  printf 'minimal regression: cold input acceptance p95=%s ms exceeds budget=%s ms\n' "$p95" "$budget_ms" >&2
  exit 1
fi

probe="$(sed -n 's/^probe=//p' "$output_path" | tail -n 1)"
if [[ "$probe" == *unavailable* || "$probe" == "unavailable" ]]; then
  printf 'minimal regression: measurable budgets passed, but syscall probe is unavailable; no syscall pass is claimed\n' >&2
  if [[ "$require_syscall_trace" == "1" ]]; then
    exit 2
  fi
  exit 0
fi

stdin_blocked_ready="$(sed -n 's/^syscalls.stdin_blocked_ready=//p' "$output_path" | tail -n 1)"
acceptance_observed="$(sed -n 's/^syscalls.acceptance_observed=//p' "$output_path" | tail -n 1)"
if [[ "$stdin_blocked_ready" != "true" || "$acceptance_observed" != "true" ]]; then
  printf 'minimal regression: syscall proof did not observe blocked stdin readiness and later input acceptance\n' >&2
  exit 1
fi

network_calls="$(sed -n 's/^network_calls_before_input_acceptance=//p' "$output_path" | tail -n 1)"
if [[ -z "$network_calls" ]]; then
  printf 'minimal regression: syscall tracer did not report network calls before input acceptance\n' >&2
  exit 1
fi
if [[ "$network_calls" != "0" ]]; then
  printf 'minimal regression: %s network syscalls observed before input acceptance\n' "$network_calls" >&2
  exit 1
fi

syscall_scope="$(sed -n 's/^syscalls.scope=//p' "$output_path" | tail -n 1)"
if [[ "$syscall_scope" != "stdin-blocked-process-launch-through-input-acceptance" ]]; then
  printf 'minimal regression: syscall scope is missing or weaker than marker-bounded stdin acceptance\n' >&2
  exit 1
fi

filesystem_mutations="$(sed -n 's/^filesystem_mutation_calls_before_input_acceptance=//p' "$output_path" | tail -n 1)"
if [[ -z "$filesystem_mutations" || "$filesystem_mutations" != "0" ]]; then
  printf 'minimal regression: filesystem mutation calls before input acceptance=%s, expected zero\n' \
    "${filesystem_mutations:-missing}" >&2
  exit 1
fi

application_file_calls="$(sed -n 's/^unexpected_application_file_calls_before_input_acceptance=//p' "$output_path" | tail -n 1)"
if [[ -z "$application_file_calls" ]]; then
  printf 'minimal regression: syscall tracer did not classify application filesystem calls\n' >&2
  exit 1
fi
if [[ "$application_file_calls" != "0" ]]; then
  printf 'minimal regression: %s application filesystem syscalls observed before input acceptance\n' "$application_file_calls" >&2
  exit 1
fi
printf 'minimal regression: passed (stdin-acceptance p95=%s ms, pre-input RSS=%s KiB, post-input RSS=%s KiB, threads=%s/%s, network=%s, application files=%s)\n' \
  "$p95" "$rss_kib" "$post_input_rss_kib" "$threads" "$post_input_threads" \
  "$network_calls" "$application_file_calls"
