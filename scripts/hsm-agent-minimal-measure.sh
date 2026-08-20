#!/usr/bin/env bash
set -euo pipefail

# Reproducible measurements for the focused native hsm_agent path. This is
# deliberately separate from the Company OS/runtime inventory: loading the
# root crate would make the measurements answer a different question.

repo_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
binary_path="${1:-$repo_dir/target/release/hsm_agent}"

if [[ ! -x "$binary_path" ]]; then
  printf 'minimal measure: binary is missing or not executable: %s\n' "$binary_path" >&2
  printf 'build it with: RUSTC_WRAPPER= bash scripts/cargo-reliable.sh build -p hsm-agent-cli --bin hsm_agent --release\n' >&2
  exit 2
fi

now_seconds() {
  perl -MTime::HiRes -e 'printf "%.9f", Time::HiRes::time'
}

sha256_stream() {
  if command -v shasum >/dev/null 2>&1; then
    shasum -a 256 | awk '{print $1}'
  elif command -v sha256sum >/dev/null 2>&1; then
    sha256sum | awk '{print $1}'
  else
    printf 'unavailable\n'
  fi
}

binary_bytes="$(stat -f%z "$binary_path" 2>/dev/null || stat -c%s "$binary_path")"
binary_format="$(file -b "$binary_path" 2>/dev/null || true)"
if command -v shasum >/dev/null 2>&1; then
  binary_sha256="$(shasum -a 256 "$binary_path" | awk '{print $1}')"
elif command -v sha256sum >/dev/null 2>&1; then
  binary_sha256="$(sha256sum "$binary_path" | awk '{print $1}')"
else
  binary_sha256="unavailable"
fi
git_revision="$(git -C "$repo_dir" rev-parse HEAD 2>/dev/null || printf 'unavailable')"
if [[ -n "$(git -C "$repo_dir" status --porcelain -- Cargo.toml Cargo.lock \
  crates/hsm-agent-core crates/hsm-agent-context crates/hsm-agent-tools \
  crates/hsm-agent-transport crates/hsm-agent-provider-http \
  crates/hsm-agent-runtime crates/hsm-agent-cli 2>/dev/null || true)" ]]; then
  git_dirty="true"
else
  git_dirty="false"
fi
source_fingerprint="$(
  (
    cd "$repo_dir"
    {
      printf '%s\n' Cargo.toml Cargo.lock
      rg --files crates/hsm-agent-core/src crates/hsm-agent-context/src \
        crates/hsm-agent-transport/src crates/hsm-agent-provider-http/src \
        crates/hsm-agent-runtime/src crates/hsm-agent-cli/src \
        | rg -v '/js_fetch\.rs$'
      printf '%s\n' crates/hsm-agent-core/Cargo.toml \
        crates/hsm-agent-context/Cargo.toml crates/hsm-agent-transport/Cargo.toml \
        crates/hsm-agent-provider-http/Cargo.toml crates/hsm-agent-runtime/Cargo.toml \
        crates/hsm-agent-cli/Cargo.toml crates/hsm-agent-tools/Cargo.toml \
        crates/hsm-agent-tools/src/lib.rs crates/hsm-agent-tools/src/skills.rs
    } | LC_ALL=C sort -u | while IFS= read -r source_path; do
      printf '%s %s\n' "$(git hash-object "$source_path")" "$source_path"
    done
  ) | sha256_stream
)"
if [[ "$binary_format" == *"not stripped"* ]]; then
  binary_stripped="false"
  stripped_method="file"
elif [[ "$binary_format" == *"stripped"* ]]; then
  binary_stripped="true"
  stripped_method="file"
elif command -v nm >/dev/null 2>&1; then
  symbol_dump="$(nm -a "$binary_path" 2>/dev/null || true)"
  if printf '%s\n' "$symbol_dump" | rg -q '_ZN|_R[NvCs]|\$LT\$|hsm_agent'; then
    binary_stripped="false"
  elif [[ -n "$symbol_dump" ]]; then
    binary_stripped="true"
  else
    binary_stripped="unknown"
  fi
  stripped_method="rust-symbol-scan"
else
  binary_stripped="unknown"
  stripped_method="unavailable"
fi
printf 'binary.path=%s\n' "$binary_path"
printf 'binary.bytes=%s\n' "$binary_bytes"
printf 'binary.format=%s\n' "$binary_format"
printf 'binary.sha256=%s\n' "$binary_sha256"
printf 'binary.stripped=%s\n' "$binary_stripped"
printf 'binary.stripped_method=%s\n' "$stripped_method"
printf 'source.git_revision=%s\n' "$git_revision"
printf 'source.git_dirty=%s\n' "$git_dirty"
printf 'source.release_graph_fingerprint=%s\n' "$source_fingerprint"
printf 'binary.source_binding=unverified\n'

printf '\n[dependencies]\n'
(cd "$repo_dir" && RUSTC_WRAPPER= cargo tree -p hsm-agent-cli --edges no-dev) \
  | rg '^(hsm-agent-cli|├── hsm-agent|├── (tokio|reqwest|rustls|hyper)|├── (company-os|sqlx|wasmtime))' \
  || true

printf '\n[pygount]\n'
if command -v pygount >/dev/null 2>&1; then
  printf 'profile=release-source\n'
  provider_native_sources="$(cd "$repo_dir" && rg --files \
    crates/hsm-agent-provider-http/src | rg -v '/js_fetch\.rs$')"
  (cd "$repo_dir" && pygount --format=summary --suffix=rs \
    --folders-to-skip='.git,node_modules,target,venv,.venv,__pycache__,.cache,dist,build' \
    crates/hsm-agent-core/src crates/hsm-agent-context/src \
    crates/hsm-agent-tools/src/lib.rs crates/hsm-agent-tools/src/skills.rs \
    crates/hsm-agent-transport/src $provider_native_sources \
    crates/hsm-agent-runtime/src crates/hsm-agent-cli/src)
  printf 'profile=optional-hosted-wasm-fetch\n'
  (cd "$repo_dir" && pygount --format=summary --suffix=rs \
    crates/hsm-agent-provider-http/src/js_fetch.rs)
  printf 'profile=optional-tool-features\n'
  (cd "$repo_dir" && pygount --format=summary --suffix=rs \
    --folders-to-skip='.git,node_modules,target,venv,.venv,__pycache__,.cache,dist,build' \
    crates/hsm-agent-tools/src/code_mode.rs \
    crates/hsm-agent-tools/src/mcp_config.rs \
    crates/hsm-agent-tools/src/mcp_host.rs \
    crates/hsm-agent-tools/src/mcp_protocol.rs \
    crates/hsm-agent-tools/src/tool_search.rs \
    crates/hsm-agent-tools/src/web_search_wire.rs)
else
  printf 'pygount=unavailable\n'
fi

probe_dir="$(mktemp -d "${TMPDIR:-/tmp}/hsm-agent-minimal-measure.XXXXXX")"
fifo_path="$probe_dir/input"
stderr_path="$probe_dir/stderr"
stdout_path="$probe_dir/stdout"
trace_path="$probe_dir/syscalls"
bounded_trace_path="$probe_dir/syscalls-before-acceptance"
probe_pid=""
fifo_open="false"
cleanup() {
  if [[ -n "$probe_pid" ]] && kill -0 "$probe_pid" 2>/dev/null; then
    kill "$probe_pid" 2>/dev/null || true
    wait "$probe_pid" 2>/dev/null || true
  fi
  if [[ "$fifo_open" == "true" ]]; then
    exec 9>&- || true
  fi
  rm -f "$fifo_path" "$stderr_path" "$stdout_path" "$trace_path" "$bounded_trace_path"
  rmdir "$probe_dir"
}
trap cleanup EXIT

printf '\n[pre-input]\n'
mkfifo "$fifo_path"
# Hold the FIFO open read/write before launching the child. Without this
# writer, the shell blocks while opening the redirection and `$!` identifies
# that shell rather than an exec'd hsm_agent process.
exec 9<>"$fifo_path"
fifo_open="true"
HSM_AGENT_STARTUP_TRACE=1 HSM_AGENT_STARTUP_ONLY=1 "$binary_path" \
  --provider-base-url http://127.0.0.1:1/v1 \
  --model minimal-measure \
  <&9 9>&- >"$stdout_path" 2>"$stderr_path" &
probe_pid=$!
ready_marker=""
for _ in $(seq 1 400); do
  ready_marker="$(rg 'pre-input-ready-at=' "$stderr_path" 2>/dev/null | tail -n 1 || true)"
  if [[ -n "$ready_marker" ]]; then break; fi
  if ! kill -0 "$probe_pid" 2>/dev/null; then break; fi
  sleep 0.005
done
ready_pid="$(printf '%s\n' "$ready_marker" | sed -n 's/.* pid=\([0-9][0-9]*\).*/\1/p')"
ready_at="$(printf '%s\n' "$ready_marker" | sed -n 's/.*pre-input-ready-at=\([0-9.]*\).*/\1/p')"
if [[ -z "$ready_pid" || "$ready_pid" != "$probe_pid" ]] || ! kill -0 "$probe_pid" 2>/dev/null; then
  printf 'pre_input.status=readiness-marker-or-pid-mismatch expected=%s observed=%s\n' \
    "$probe_pid" "${ready_pid:-missing}" >&2
  exit 1
fi
sampled_command="$(ps -o command= -p "$probe_pid" 2>/dev/null | sed -n '1p' | sed 's/^[[:space:]]*//' || true)"
rss_kib="$(ps -o rss= -p "$probe_pid" 2>/dev/null | tr -d ' ' || true)"
if [[ -z "$rss_kib" ]]; then rss_kib="unavailable"; fi
if [[ -r "/proc/$probe_pid/status" ]]; then
  threads="$(awk '/^Threads:/ {print $2}' "/proc/$probe_pid/status")"
else
  threads="$(ps -M -p "$probe_pid" 2>/dev/null | tail -n +2 | wc -l | tr -d ' ' || true)"
fi
if [[ -z "$threads" || "$threads" == "0" ]]; then threads="unavailable"; fi
printf 'pre_input.pid=%s\n' "$probe_pid"
printf 'pre_input.ready_pid=%s\n' "$ready_pid"
printf 'pre_input.pid_verified=true\n'
printf 'pre_input.ready_at=%s\n' "$ready_at"
printf 'pre_input.command=%s\n' "${sampled_command:-unavailable}"
printf 'pre_input.rss_kib=%s\n' "$rss_kib"
printf 'pre_input.threads=%s\n' "$threads"
printf 'minimal input\n' >&9
wait "$probe_pid"
accepted_at="$(sed -n 's/.*input-accepted-at=\([0-9.]*\).*/\1/p' "$stderr_path" | tail -n 1)"
if [[ -z "$accepted_at" ]]; then
  printf 'pre_input.status=input-acceptance-marker-missing\n' >&2
  exit 1
fi
probe_pid=""
exec 9>&-
fifo_open="false"
rm -f "$fifo_path" "$stderr_path" "$stdout_path"

printf '\n[cold-launch]\n'
sample_count="${HSM_AGENT_STARTUP_SAMPLES:-5}"
if [[ ! "$sample_count" =~ ^[1-9][0-9]*$ ]]; then
  printf 'cold_launch.status=invalid-sample-count value=%s\n' "$sample_count" >&2
  exit 2
fi
latencies=()
for ((sample = 1; sample <= sample_count; sample += 1)); do
  rm -f "$stderr_path" "$stdout_path"
  sent_at="$(now_seconds)"
  printf 'minimal input\n' \
    | HSM_AGENT_STARTUP_TRACE=1 HSM_AGENT_STARTUP_ONLY=1 "$binary_path" \
      --provider-base-url http://127.0.0.1:1/v1 \
      --model minimal-measure \
      >"$stdout_path" 2>"$stderr_path"
  accepted_at="$(sed -n 's/.*input-accepted-at=\([0-9.]*\).*/\1/p' "$stderr_path" | tail -n 1)"
  if [[ -z "$accepted_at" ]]; then
    printf 'startup.status=input-acceptance-marker-missing\n' >&2
    exit 1
  fi
  latencies+=("$(awk -v start="$sent_at" -v end="$accepted_at" 'BEGIN { printf "%.3f", (end-start)*1000 }')")
done

sorted_latencies="$(printf '%s\n' "${latencies[@]}" | sort -n)"
p95_index=$(( (sample_count * 95 + 99) / 100 ))
p95_ms="$(printf '%s\n' "$sorted_latencies" | sed -n "${p95_index}p")"
printf 'samples=%s\n' "$sample_count"
printf 'cold_launch.input_kind=stdin\n'
printf 'cold_launch.metric=process-launch-to-input-acceptance\n'
printf 'cold_launch.cache_state=uncontrolled\n'
printf 'cold_launch.samples_ms=%s\n' "$(printf '%s,' "${latencies[@]}" | sed 's/,$//')"
printf 'cold_launch.first_ms=%s\n' "${latencies[0]}"
printf 'cold_launch.p95_ms=%s\n' "$p95_ms"

printf '\n[post-input-pre-provider]\n'
rm -f "$fifo_path" "$stderr_path" "$stdout_path"
mkfifo "$fifo_path"
exec 9<>"$fifo_path"
fifo_open="true"
HSM_AGENT_STARTUP_TRACE=1 HSM_AGENT_PRE_PROVIDER_PROBE=1 "$binary_path" \
  --provider-base-url http://127.0.0.1:1/v1 \
  --model minimal-measure \
  <&9 9>&- >"$stdout_path" 2>"$stderr_path" &
probe_pid=$!
printf 'minimal input\n' >&9
pre_provider_marker=""
for _ in $(seq 1 400); do
  pre_provider_marker="$(rg 'pre-provider-ready-at=' "$stderr_path" 2>/dev/null | tail -n 1 || true)"
  if [[ -n "$pre_provider_marker" ]]; then break; fi
  if ! kill -0 "$probe_pid" 2>/dev/null; then break; fi
  sleep 0.005
done
pre_provider_pid="$(printf '%s\n' "$pre_provider_marker" | sed -n 's/.* pid=\([0-9][0-9]*\).*/\1/p')"
pre_provider_ready_at="$(printf '%s\n' "$pre_provider_marker" | sed -n 's/.*pre-provider-ready-at=\([0-9.]*\).*/\1/p')"
post_input_accepted_at="$(sed -n 's/.*input-accepted-at=\([0-9.]*\).*/\1/p' "$stderr_path" | tail -n 1)"
if [[ -z "$pre_provider_pid" || "$pre_provider_pid" != "$probe_pid" \
  || -z "$pre_provider_ready_at" || -z "$post_input_accepted_at" ]] \
  || ! kill -0 "$probe_pid" 2>/dev/null; then
  printf 'post_input_pre_provider.status=marker-or-pid-mismatch expected=%s observed=%s\n' \
    "$probe_pid" "${pre_provider_pid:-missing}" >&2
  exit 1
fi
post_input_command="$(ps -o command= -p "$probe_pid" 2>/dev/null | sed -n '1p' | sed 's/^[[:space:]]*//' || true)"
post_input_rss_kib="$(ps -o rss= -p "$probe_pid" 2>/dev/null | tr -d ' ' || true)"
if [[ -z "$post_input_rss_kib" ]]; then post_input_rss_kib="unavailable"; fi
if [[ -r "/proc/$probe_pid/status" ]]; then
  post_input_threads="$(awk '/^Threads:/ {print $2}' "/proc/$probe_pid/status")"
else
  post_input_threads="$(ps -M -p "$probe_pid" 2>/dev/null | tail -n +2 | wc -l | tr -d ' ' || true)"
fi
if [[ -z "$post_input_threads" || "$post_input_threads" == "0" ]]; then
  post_input_threads="unavailable"
fi
post_input_marker_latency_ms="$(awk -v start="$post_input_accepted_at" -v end="$pre_provider_ready_at" \
  'BEGIN { printf "%.3f", (end-start)*1000 }')"
printf 'post_input_pre_provider.status=measured\n'
printf 'post_input_pre_provider.pid=%s\n' "$probe_pid"
printf 'post_input_pre_provider.ready_pid=%s\n' "$pre_provider_pid"
printf 'post_input_pre_provider.pid_verified=true\n'
printf 'post_input_pre_provider.accepted_at=%s\n' "$post_input_accepted_at"
printf 'post_input_pre_provider.ready_at=%s\n' "$pre_provider_ready_at"
printf 'post_input_pre_provider.marker_latency_ms=%s\n' "$post_input_marker_latency_ms"
printf 'post_input_pre_provider.command=%s\n' "${post_input_command:-unavailable}"
printf 'post_input_pre_provider.rss_kib=%s\n' "$post_input_rss_kib"
printf 'post_input_pre_provider.threads=%s\n' "$post_input_threads"
printf 'release\n' >&9
wait "$probe_pid"
probe_pid=""
exec 9>&-
fifo_open="false"
rm -f "$fifo_path" "$stderr_path" "$stdout_path"

printf '\n[syscalls]\n'
if [[ "$(uname -s)" == "Darwin" ]]; then
  printf 'probe=dtruss-unavailable\n'
  printf 'reason=macOS dtruss does not provide an unprivileged marker-bounded stdin startup proof\n'
elif command -v strace >/dev/null 2>&1; then
  rm -f "$fifo_path" "$stderr_path" "$stdout_path" "$trace_path" "$bounded_trace_path"
  mkfifo "$fifo_path"
  exec 9<>"$fifo_path"
  fifo_open="true"
  set +e
  HSM_AGENT_STARTUP_TRACE=1 HSM_AGENT_STARTUP_ONLY=1 \
    strace -f -ttt -s 256 -e trace=%network,%file,write -o "$trace_path" \
    "$binary_path" \
    --provider-base-url http://127.0.0.1:1/v1 --model minimal-measure \
    <&9 9>&- >"$stdout_path" 2>"$stderr_path" &
  probe_pid=$!
  set -e
  syscall_ready_marker=""
  for _ in $(seq 1 400); do
    syscall_ready_marker="$(rg 'pre-input-ready-at=' "$stderr_path" 2>/dev/null | tail -n 1 || true)"
    if [[ -n "$syscall_ready_marker" ]]; then break; fi
    if ! kill -0 "$probe_pid" 2>/dev/null; then break; fi
    sleep 0.005
  done
  syscall_stdin_blocked_ready="false"
  if [[ -n "$syscall_ready_marker" ]] && kill -0 "$probe_pid" 2>/dev/null; then
    syscall_stdin_blocked_ready="true"
    printf 'startup-probe\n' >&9
  elif kill -0 "$probe_pid" 2>/dev/null; then
    # Release a child that is blocked on stdin even though its ready marker was
    # not observable. The proof remains unavailable, but no traced child is
    # orphaned by killing only the tracer.
    printf 'startup-probe\n' >&9
  fi
  set +e
  wait "$probe_pid"
  strace_status=$?
  set -e
  probe_pid=""
  exec 9>&-
  fifo_open="false"
  accepted_at="$(sed -n 's/.*input-accepted-at=\([0-9.]*\).*/\1/p' "$stderr_path" | tail -n 1)"
  if [[ "$strace_status" -eq 0 && "$syscall_stdin_blocked_ready" == "true" && -n "$accepted_at" ]]; then
    awk -v boundary="$accepted_at" \
      '$2 ~ /^[0-9]+\.[0-9]+$/ && ($2 + 0) <= (boundary + 0) { print }' \
      "$trace_path" >"$bounded_trace_path"
    network_calls="$(rg -c 'connect\(|socket\(|sendto\(|recvfrom\(' "$bounded_trace_path" 2>/dev/null || true)"
    filesystem_calls="$(rg -c 'openat\(|open\(|statx\(|newfstatat\(|access\(|readlink\(' "$bounded_trace_path" 2>/dev/null || true)"
    filesystem_mutation_calls="$(rg -c 'unlink(at)?\(|rename(at2)?\(|mkdir(at)?\(|rmdir\(|truncate\(' "$bounded_trace_path" 2>/dev/null || true)"
    unexpected_application_file_calls="$(rg 'openat\(|open\(|statx\(|newfstatat\(|access\(|readlink\(' "$bounded_trace_path" 2>/dev/null \
      | rg -c "$repo_dir|/\\.hsm|/\\.config|journal|workspace|replay" \
      || true)"
    printf 'probe=strace\n'
    printf 'syscalls.scope=stdin-blocked-process-launch-through-input-acceptance\n'
    printf 'syscalls.stdin_blocked_ready=true\n'
    printf 'syscalls.acceptance_observed=true\n'
    printf 'network_calls_before_input_acceptance=%s\n' "${network_calls:-0}"
    printf 'filesystem_calls_before_input_acceptance=%s\n' "${filesystem_calls:-0}"
    printf 'filesystem_mutation_calls_before_input_acceptance=%s\n' "${filesystem_mutation_calls:-0}"
    printf 'unexpected_application_file_calls_before_input_acceptance=%s\n' "${unexpected_application_file_calls:-0}"
  else
    printf 'probe=strace-unavailable\n'
    printf 'reason=stdin-blocked-ready=%s acceptance-observed=%s status=%s detail=%s\n' \
      "$syscall_stdin_blocked_ready" "$([[ -n "$accepted_at" ]] && printf true || printf false)" \
      "$strace_status" "$(tr '\n' ' ' <"$stderr_path" | cut -c1-160)"
  fi
else
  printf 'probe=unavailable\n'
  printf 'reason=no dtruss or strace found\n'
fi

printf '\nmeasurement.note=Cold launch uses fresh processes with uncontrolled loader cache. Pre-input and post-input/pre-provider RSS/thread samples are self-identified hsm_agent processes blocked on stdin; provider/TLS/model peak is a separate budget.\n'
