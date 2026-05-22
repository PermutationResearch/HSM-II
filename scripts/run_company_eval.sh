#!/usr/bin/env bash
# run_company_eval.sh — Turnkey Company OS eval pack runner.
#
# Usage:
#   ./scripts/run_company_eval.sh --pack eval-packs/your-company.yaml
#   ./scripts/run_company_eval.sh --pack eval-packs/acme.yaml --iterations 3
#   ./scripts/run_company_eval.sh --pack eval-packs/acme.yaml --single-turn   # smoke test
#
# Required env vars (or hardcode them in your pack YAML):
#   HSM_COMPANY_ID        — company UUID
#   HSM_COMPANY_API_BASE  — Company OS API base URL (default: http://127.0.0.1:3847)
#
# The pack YAML may reference ${ENV_VAR} — pack_loader.py resolves them at runtime.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"
# shellcheck disable=SC1091
. "${SCRIPT_DIR}/meta-harness/ensure_venv.sh"
PYTHON="$(meta_harness_python "${REPO_ROOT}")"

# ── Argument parsing — pass everything through to meta_harness.py ────────────

PACK_ARG=""
NO_WAIT=0
PASS_ARGS=()

while [[ $# -gt 0 ]]; do
    case "$1" in
        --pack)
            PACK_ARG="$2"
            PASS_ARGS+=("--pack" "$2")
            shift 2
            ;;
        --no-wait)
            # Fail fast instead of queuing if another eval holds the lock.
            NO_WAIT=1
            shift
            ;;
        *)
            PASS_ARGS+=("$1")
            shift
            ;;
    esac
done

if [[ -z "${PACK_ARG}" ]]; then
    echo "usage: $0 --pack <eval-packs/your-company.yaml> [meta_harness args...]" >&2
    echo "" >&2
    echo "Available packs:" >&2
    ls "${REPO_ROOT}/eval-packs/"*.yaml 2>/dev/null | sed 's|.*/|  |' || echo "  (none yet — copy eval-packs/_template.yaml)" >&2
    exit 1
fi

# Resolve relative paths from repo root
if [[ "${PACK_ARG}" != /* ]]; then
    PACK_ARG="${REPO_ROOT}/${PACK_ARG}"
fi

if [[ ! -f "${PACK_ARG}" ]]; then
    echo "error: pack not found: ${PACK_ARG}" >&2
    exit 1
fi

# ── Validate pack before running ─────────────────────────────────────────────

echo "Validating pack: ${PACK_ARG}"
"${PYTHON}" "${SCRIPT_DIR}/meta-harness/pack_loader.py" "${PACK_ARG}" > /dev/null
echo "Pack OK."
echo ""

# ── Serialization lock ───────────────────────────────────────────────────────
# The harness drives a single shared worker (HSM_COMPANY_API_BASE). Two
# concurrent runs contend for it and produce timeout-truncated, contaminated
# results — observed live as 422s latency ceilings and inferred-finalize.
# Serialize with a portable mkdir mutex (flock is absent on macOS), with
# stale-lock reclaim if the prior holder died.

LOCK_DIR="${HOME}/.hsm/meta-harness/.run.lock"
WAIT_SECS="${HSM_EVAL_LOCK_WAIT_SECS:-7200}"

acquire_lock() {
    mkdir -p "$(dirname "${LOCK_DIR}")"
    local start=${SECONDS}
    while ! mkdir "${LOCK_DIR}" 2>/dev/null; do
        local owner_pid owner_info
        owner_pid="$(cat "${LOCK_DIR}/pid" 2>/dev/null || true)"
        owner_info="$(cat "${LOCK_DIR}/info" 2>/dev/null || echo unknown)"
        if [[ -n "${owner_pid}" ]] && ! kill -0 "${owner_pid}" 2>/dev/null; then
            echo "[lock] stale lock (pid ${owner_pid} dead) — reclaiming" >&2
            rm -rf "${LOCK_DIR}"
            continue
        fi
        if [[ "${NO_WAIT}" == "1" ]]; then
            echo "error: another eval is running (pid ${owner_pid:-?}: ${owner_info}); --no-wait set" >&2
            exit 3
        fi
        if (( SECONDS - start >= WAIT_SECS )); then
            echo "error: timed out after ${WAIT_SECS}s waiting for the eval lock (held by pid ${owner_pid:-?})" >&2
            exit 3
        fi
        echo "[lock] another eval running (pid ${owner_pid:-?}: ${owner_info}); waiting…" >&2
        sleep $(( 5 + RANDOM % 10 ))
    done
    echo "$$" > "${LOCK_DIR}/pid"
    echo "pack=$(basename "${PACK_ARG}") started=$(date -u +%Y-%m-%dT%H:%M:%SZ)" > "${LOCK_DIR}/info"
    # Release on any exit (incl. signals). Not `exec`d, so this trap fires.
    trap 'rm -rf "${LOCK_DIR}"' EXIT INT TERM
}

# ── Run ──────────────────────────────────────────────────────────────────────

acquire_lock
cd "${REPO_ROOT}"
set +e
"${PYTHON}" scripts/meta-harness/meta_harness.py "${PASS_ARGS[@]}"
status=$?
set -e
exit "${status}"   # EXIT trap releases the lock
