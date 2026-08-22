#!/usr/bin/env bash
set -euo pipefail

repo_root=$(cd "$(dirname "$0")/.." && pwd)
app_path='/Applications/tldraw offline.app'
fallback_doc="${CODEX_HOME:-$HOME/.codex}/visualizations/2026/07/22/019f8868-abf6-7ea3-959a-c08abe413ba6/br-bv-ledger-map.tldraw"
server_json='/Users/cno/Library/Application Support/tldraw/server.json'
payload_generator="$repo_root/scripts/generate-br-bv-tldraw-payload.mjs"
company_sync="$repo_root/scripts/sync-br-bv-company-os.mjs"
company_binding="$repo_root/.env.br-bv.local"
tmp_dir=$(mktemp -d /tmp/hsm-br-bv-tldraw.XXXXXX)
payload_file="$tmp_dir/payload.js"
trap 'rm -rf "$tmp_dir"' EXIT

# Software compositing saves roughly 250-300 MB of physical footprint for this
# small operator map on tldraw offline 1.11.0. Opt back into hardware GPU mode
# with HSM_TLDRAW_ENABLE_GPU=1 if a different canvas needs it.
tldraw_launch_args=(--args --disable-gpu)
if [[ "${HSM_TLDRAW_ENABLE_GPU:-0}" == 1 ]]; then
  tldraw_launch_args=()
fi

for required in br bv node jq curl openssl osascript open ps awk kill; do
  command -v "$required" >/dev/null || { printf 'missing required command: %s\n' "$required" >&2; exit 1; }
done
[[ -d "$app_path" ]] || { printf 'tldraw offline is not installed at %s\n' "$app_path" >&2; exit 1; }

cd "$repo_root"

# Match the canonical Company OS launcher: repo configuration and an optional
# gitignored project binding must be visible before the Flywheel envelope is
# generated. Explicit caller values still win.
caller_console_url="${HSM_CONSOLE_URL:-}"
caller_company_id="${HSM_COMPANY_ID:-}"
caller_principal_token="${HSM_PRINCIPAL_TOKEN:-}"
caller_agent_ref="${HSM_FLYWHEEL_AGENT_REF:-}"
# Env files come from the shared contract (config/env-files.txt) rather than a
# list hardcoded here, so this opener and company-os-up.sh can never disagree
# about which files exist — the disagreement that previously left a launched
# server without the Beads executor credential.
env_list="$repo_root/config/env-files.txt"
if [[ -f "$env_list" ]]; then
  while IFS= read -r env_rel; do
    env_rel="${env_rel%%#*}"
    env_rel="$(printf '%s' "$env_rel" | awk '{$1=$1;print}')"
    [[ -n "$env_rel" ]] || continue
    [[ -f "$repo_root/$env_rel" ]] || continue
    set -a
    # shellcheck disable=SC1090
    . "$repo_root/$env_rel"
    set +a
  done < "$env_list"
else
  printf 'warning: %s is missing; falling back to the historical three-file list\n' "$env_list" >&2
  for env_file in "$repo_root/.env" "$repo_root/web/company-console/.env.local" "$repo_root/.env.br-bv.local"; do
    if [[ -f "$env_file" ]]; then
      set -a
      # shellcheck disable=SC1090
      . "$env_file"
      set +a
    fi
  done
fi
[[ -z "$caller_console_url" ]] || export HSM_CONSOLE_URL="$caller_console_url"
[[ -z "$caller_company_id" ]] || export HSM_COMPANY_ID="$caller_company_id"
[[ -z "$caller_principal_token" ]] || export HSM_PRINCIPAL_TOKEN="$caller_principal_token"
[[ -z "$caller_agent_ref" ]] || export HSM_FLYWHEEL_AGENT_REF="$caller_agent_ref"

export HSM_CONSOLE_URL="${HSM_CONSOLE_URL:-http://127.0.0.1:3847}"
# This command builds an advisory visualization mirror. Its projection tasks
# must never enter the autonomous Company OS execution frontier.
export HSM_FRONTIER_MAX_DISPATCH=0

company_api_ready() {
  curl -fsS --max-time 1 "${HSM_CONSOLE_URL%/}/api/company/health" >/dev/null 2>&1
}

if ! company_api_ready; then
  # When this opener owns the Company OS process, it may safely mint one
  # credential and share it with both the server and the governed sync client.
  # Never invent a credential for an already-running server: it cannot match
  # that server's configured authority and would turn a refresh into a 401.
  if [[ -z "${HSM_BEADS_OUTBOX_EXECUTOR_TOKEN:-}" ]]; then
    export HSM_BEADS_OUTBOX_EXECUTOR_TOKEN="$(openssl rand -hex 32)"
  fi
  company_log="/tmp/hsm-company-os-br-bv.log"
  printf '%s\n' "Company OS is not running; starting it for Flywheel data (log: $company_log)..."
  HSM_COMPANY_OS_ALLOW_DEGRADED=1 HSM_COMPANY_OS_SKIP_DOCKER=1 HSM_CARGO_NO_DEFAULT_FEATURES=1 \
    nohup bash "$repo_root/scripts/company-os-up.sh" >"$company_log" 2>&1 &
  for _attempt in {1..2400}; do
    company_api_ready && break
    if grep -q 'no reachable Company OS Postgres endpoint is available' "$company_log" 2>/dev/null; then
      printf '%s\n' 'Company OS bootstrap is degraded; falling back to the cached br/bv canvas.'
      break
    fi
    sleep 0.25
  done
fi

degraded_mode=0
if company_api_ready; then
  sync_result='skipped (trusted Beads executor credential is not configured)'
  if [[ -n "${HSM_BEADS_OUTBOX_EXECUTOR_TOKEN:-}" ]]; then
    sync_error="$tmp_dir/company-sync.err"
    if ! sync_result=$(node "$company_sync" 2>"$sync_error"); then
      sync_result='failed (existing Company OS evidence retained)'
      printf '%s\n' 'warning: governed Company OS evidence sync was rejected; rendering the existing read-only ledger state.' >&2
    fi
  fi
  if [[ -f "$company_binding" ]]; then
    set -a
    # shellcheck disable=SC1090
    . "$company_binding"
    set +a
  fi
  printf 'Company OS Flywheel synchronized: %s\n' "$sync_result"

  node "$payload_generator" > "$payload_file"
else
  degraded_mode=1
  printf '%s\n' 'Company OS is unavailable; opening the cached br/bv board instead.'
fi

# Window raising is cosmetic. Exact-window AXRaise needs macOS Accessibility
# for the process running osascript; when that grant is absent, fall back to
# app-level activation (no assistive access required) instead of failing the
# whole run after the canvas has already been rendered.
raise_map_window() {
  local window_index="$1"
  if ! osascript \
    -e "tell application \"System Events\" to tell process \"tldraw offline\" to perform action \"AXRaise\" of window ${window_index}" \
    -e 'tell application "System Events" to tell process "tldraw offline" to set frontmost to true' >/dev/null 2>&1; then
    open -a "$app_path"
    printf '%s\n' "note: exact-window raise needs Accessibility access for this process; activated the app instead (window ${window_index} may not be frontmost)." >&2
  fi
}

read_server() {
  [[ -f "$server_json" ]] || return 1
  canvas_port=$(jq -r '.port // empty' "$server_json")
  canvas_token=$(jq -r '.token // empty' "$server_json")
  [[ -n "$canvas_port" && -n "$canvas_token" ]]
}

api_ready() {
  read_server || return 1
  curl -fsS --max-time 1 "http://127.0.0.1:${canvas_port}/" >/dev/null 2>&1
}

if ! api_ready; then
  if [[ "$degraded_mode" -eq 1 && -f "$fallback_doc" ]]; then
    open -a "$app_path" "$fallback_doc" "${tldraw_launch_args[@]}"
  else
    open -a "$app_path" "${tldraw_launch_args[@]}"
  fi
  for _attempt in {1..100}; do
    api_ready && break
    sleep 0.1
  done
fi

if ! api_ready; then
  printf '%s\n' 'tldraw is running without a healthy Editor API; quit that instance and retry instead of starting a memory-heavy peer.' >&2
  exit 1
fi

search_api() {
  curl -fsS -X POST "http://127.0.0.1:${canvas_port}/api/search" \
    -H 'content-type: text/plain' \
    -H "Authorization: Bearer ${canvas_token}" \
    --data-binary "$1"
}

tldraw_process_stats() {
  ps -axo rss=,command= | awk '
    index($0, "/Applications/tldraw offline.app/") && $0 !~ /awk/ {
      rss += $1
      processes += 1
      if (index($0, "--type=renderer")) renderers += 1
    }
    END { printf "%d %d %d\n", processes + 0, renderers + 0, rss + 0 }
  '
}

tldraw_main_pids() {
  ps -axo pid=,command= | awk '$0 ~ /\/Applications\/tldraw offline\.app\/Contents\/MacOS\/tldraw offline( --.*)?$/ { print $1 }'
}

restart_disposable_tldraw_session() {
  local main_pid
  while read -r main_pid; do
    [[ "$main_pid" =~ ^[0-9]+$ ]] || continue
    kill "$main_pid"
  done < <(tldraw_main_pids)

  for _attempt in {1..100}; do
    [[ -z "$(tldraw_main_pids)" ]] && break
    sleep 0.1
  done
  [[ -z "$(tldraw_main_pids)" ]] || {
    printf '%s\n' 'tldraw did not exit cleanly during the safe BR/BV memory recycle' >&2
    exit 1
  }

  if [[ "$degraded_mode" -eq 1 && -f "$fallback_doc" ]]; then
    open -a "$app_path" "$fallback_doc" "${tldraw_launch_args[@]}"
  else
    open -a "$app_path" "${tldraw_launch_args[@]}"
  fi
  for _attempt in {1..150}; do
    api_ready && break
    sleep 0.1
  done
  api_ready || { printf '%s\n' 'tldraw Editor API did not return after the safe memory recycle' >&2; exit 1; }
}

# The BR/BV canvas is generated from the ledger and is reproducible. Recycle
# Electron only when every open document is either this map or blank. Unrelated
# drawings are never closed. This is necessary because tldraw offline 1.11.0
# retains renderers after Close Window, while old new-instance retries accumulated
# whole peer instances.
document_inventory_code='const docs = await api.getDocs(); const items = []; for (const doc of docs) { const page = await api.getShapes(doc.id); const sentinel = page.shapes.some(shape => shape.id === "shape:br-bv-now-title"); items.push({ documentId: doc.documentId ?? doc.id, focusOrder: doc.focusOrder, shapeCount: page.shapes.length, sentinel }); } return { items, allDisposable: items.every(item => item.sentinel || item.shapeCount === 0), sentinelCount: items.filter(item => item.sentinel).length }'
document_inventory=$(search_api "$document_inventory_code")
document_count=$(printf '%s' "$document_inventory" | jq -r '.result.items | length')
sentinel_count=$(printf '%s' "$document_inventory" | jq -r '.result.sentinelCount // 0')
all_disposable=$(printf '%s' "$document_inventory" | jq -r '.result.allDisposable // false')
read -r _process_count renderer_count _rss_kb < <(tldraw_process_stats)
expected_renderers=$((document_count + 1))

if [[ "$all_disposable" == true && "$sentinel_count" -gt 0 ]] && \
   { [[ "$document_count" -gt 1 ]] || [[ "$renderer_count" -gt "$expected_renderers" ]]; }; then
  printf 'Recycling disposable tldraw session: documents=%s renderers=%s (expected <= %s)\n' \
    "$document_count" "$renderer_count" "$expected_renderers"
  restart_disposable_tldraw_session
fi

find_map_code='const docs = await api.getDocs(); for (const doc of docs) { const page = await api.getShapes(doc.id); if (page.shapes.some(shape => shape.id === "shape:br-bv-now-title")) return doc; } return null'
map_doc=$(search_api "$find_map_code")
document_id=$(printf '%s' "$map_doc" | jq -r '.result.documentId // empty')

if [[ -z "$document_id" ]]; then
  osascript \
    -e 'tell application "tldraw offline" to activate' \
    -e 'tell application "System Events" to keystroke "n" using command down'

  for _attempt in {1..40}; do
    docs=$(search_api 'return await api.getDocs()')
    document_id=$(printf '%s' "$docs" | jq -r '.result[0].documentId // empty')
    [[ -n "$document_id" ]] && break
    sleep 0.1
  done
fi

if [[ -z "$document_id" ]]; then
  printf '%s\n' 'tldraw is healthy but could not create an addressable document; refusing to start a duplicate Electron instance.' >&2
  exit 1
fi

[[ -n "$document_id" ]] || { printf '%s\n' 'tldraw created no addressable document' >&2; exit 1; }

if [[ "$degraded_mode" -eq 1 ]]; then
  document_literal=$(printf '%s' "$document_id" | jq -Rs .)
  focus_doc=$(search_api "const docs = await api.getDocs(); return docs.find(doc => doc.documentId === ${document_literal}) ?? null")
  focus_order=$(printf '%s' "$focus_doc" | jq -r '.result.focusOrder // empty')
  [[ "$focus_order" =~ ^[0-9]+$ ]] || { printf '%s\n' 'tldraw could not resolve the cached BR/BV window' >&2; exit 1; }
  window_index=$((focus_order + 1))
  raise_map_window "$window_index"
  read -r final_processes final_renderers final_rss_kb < <(tldraw_process_stats)
  final_rss_mb=$(((final_rss_kb + 1023) / 1024))
  printf 'cached br/bv tldraw opened: window=%s · processes=%s · renderers=%s · rss≈%sMB\n' \
    "$window_index" "$final_processes" "$final_renderers" "$final_rss_mb"
  exit 0
fi

load_result=$(curl -fsS -X POST "http://127.0.0.1:${canvas_port}/api/doc/${document_id}/exec" \
  -H 'content-type: text/plain' \
  -H "Authorization: Bearer ${canvas_token}" \
  --data-binary "@${payload_file}")

success=$(printf '%s' "$load_result" | jq -r '.success // false')
[[ "$success" == true ]] || { printf '%s\n' "$load_result" >&2; exit 1; }

created=$(printf '%s' "$load_result" | jq -r '.result | "\(.renderedActive)/\(.expectedActive) active beads · lenses \([.lenses[] | "\(.id)=\(.cards)"] | join(", ")) · \(.createdArrows) arrows · \(.totalShapes) shapes · \(.lintCount) lints · dossier=\(.dossierOpen) · calibration=\(.calibrationStatus) · Signifier=\(.signifierLoaded)"')
document_literal=$(printf '%s' "$document_id" | jq -Rs .)
focus_doc=$(search_api "const docs = await api.getDocs(); return docs.find(doc => doc.documentId === ${document_literal}) ?? null")
focus_order=$(printf '%s' "$focus_doc" | jq -r '.result.focusOrder // empty')
[[ "$focus_order" =~ ^[0-9]+$ ]] || { printf '%s\n' 'tldraw could not resolve the populated document window' >&2; exit 1; }
window_index=$((focus_order + 1))
raise_map_window "$window_index"
read -r final_processes final_renderers final_rss_kb < <(tldraw_process_stats)
final_rss_mb=$(((final_rss_kb + 1023) / 1024))
printf 'br/bv tldraw opened: %s · window=%s · processes=%s · renderers=%s · rss≈%sMB\n' \
  "$created" "$window_index" "$final_processes" "$final_renderers" "$final_rss_mb"
