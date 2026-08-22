#!/usr/bin/env bash
# eval_scheduler.sh — per-company scheduled eval dispatcher (Phase 2).
#
# Enumerates every company that has at least one ENABLED row in
# company_eval_packs, fetches its pack YAML from the live serializer endpoint,
# and runs it via run_company_eval.sh. Heavy runs are serialized by that
# script's mkdir mutex, so overlapping schedules queue instead of contending
# for the shared worker (the 422s-contamination fix).
#
# Wire to cron (example — daily 02:00, do NOT install automatically):
#   0 2 * * *  /path/to/repo/scripts/eval_scheduler.sh >> ~/.hsm/meta-harness/scheduler/cron.log 2>&1
#
# Flags:
#   --dry-run   enumerate + fetch + validate, but do NOT execute any eval
#
# Env:
#   HSM_COMPANY_API_BASE          default http://127.0.0.1:3847
#   HSM_COMPANY_OS_DATABASE_URL   read from .env if unset

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"
# shellcheck disable=SC1091
. "${SCRIPT_DIR}/meta-harness/ensure_venv.sh"
PYTHON="$(meta_harness_python "${REPO_ROOT}")"

DRY_RUN=0
for a in "$@"; do
    case "$a" in
        --dry-run) DRY_RUN=1 ;;
        *) echo "unknown arg: $a" >&2; exit 2 ;;
    esac
done

API_BASE="${HSM_COMPANY_API_BASE:-http://127.0.0.1:3847}"
DBURL="${HSM_COMPANY_OS_DATABASE_URL:-}"
if [[ -z "${DBURL}" && -f "${REPO_ROOT}/.env" ]]; then
    DBURL="$(grep -hoE '^HSM_COMPANY_OS_DATABASE_URL=.*' "${REPO_ROOT}/.env" | head -1 | cut -d= -f2-)"
fi
if [[ -z "${DBURL}" ]]; then
    echo "error: HSM_COMPANY_OS_DATABASE_URL not set and not in .env" >&2
    exit 1
fi

DATA_ROOT="${HOME}/.hsm/meta-harness"
PACK_DIR="${DATA_ROOT}/packs"
LOG_DIR="${DATA_ROOT}/scheduler"
mkdir -p "${PACK_DIR}" "${LOG_DIR}"

# Append one company_eval_runs row from the run's summary.json. Stamps the
# harness git sha (provenance) and a pass verdict vs the threshold. Best-effort:
# a recording failure must never fail the eval itself.
# Sample HSM_EVAL_REVIEW_SAMPLE_PCT% of this run's tasks into the human-review
# queue (pending). The automated scorer can be confidently wrong; a sampled
# human check is the only thing that catches the verifier being fooled.
# Best-effort — never fails the eval.
sample_reviews() {
    local cid="$1" candidate="$2" sver="$3" pack_file="$4"
    local pct="${HSM_EVAL_REVIEW_SAMPLE_PCT:-25}"
    local sql
    sql="$("${PYTHON}" - "${cid}" "${candidate}" "${sver}" "${pack_file}" "${DATA_ROOT}" "${pct}" <<'PY'
import json, os, random, sys
sys.path.insert(0, "scripts/meta-harness")
from pack_loader import load_pack
from kpi_verifier import _extract_final_answer
cid, candidate, sver, pack_file, data_root, pct = sys.argv[1:7]
try:
    results = json.load(open(os.path.join(data_root, "candidates", candidate, "results.json")))
except Exception:
    sys.exit(0)
if not isinstance(results, list) or not results:
    sys.exit(0)
try:
    packmap = {t["label"]: t["scorer"] for t in load_pack(pack_file)["tasks"]}
except Exception:
    packmap = {}
n = len(results)
k = min(n, max(1, round(float(pct) / 100.0 * n)))
def esc(s):
    return str(s).replace("'", "''")
rows = []
for r in random.sample(results, k):
    label = r.get("label") or ""
    if not label:
        continue
    scorer = packmap.get(label) or (label.split("_", 1)[1] if "_" in label else label)
    prompt = (r.get("prompt") or "")[:2000]
    score = r.get("kpi_score")
    answer = ""
    try:
        nd = os.path.join(data_root, "candidates", candidate, "results", label + ".ndjson")
        lines = [json.loads(x) for x in open(nd) if x.strip()]
        answer = (_extract_final_answer(lines) or "")[:4000]
    except Exception:
        answer = ""
    sver_sql = "NULL" if not sver else "'" + esc(sver) + "'"
    if score is None:
        score_sql, passed_sql = "NULL", "NULL"
    else:
        score_sql = repr(float(score))
        passed_sql = "TRUE" if float(score) >= 0.75 else "FALSE"
    run_sub = ("(SELECT id FROM company_eval_runs WHERE company_id='" + cid +
               "' AND candidate='" + esc(candidate) +
               "' ORDER BY finished_at DESC LIMIT 1)")
    rows.append("('" + cid + "'," + run_sub + ",'" + esc(candidate) + "','" +
                esc(label) + "','" + esc(scorer) + "'," + sver_sql + ",'" +
                esc(prompt) + "','" + esc(answer) + "'," + score_sql + "," +
                passed_sql + ")")
if rows:
    print("INSERT INTO company_eval_reviews "
          "(company_id,run_id,candidate,task_label,scorer,scorer_version,"
          "prompt,agent_answer,auto_score,auto_passed) VALUES "
          + ",".join(rows) + ";")
PY
)"
    if [[ -n "${sql}" ]]; then
        if psql "${DBURL}" -v ON_ERROR_STOP=1 -q -c "${sql}" >/dev/null 2>&1; then
            echo "[scheduler] ${cid} — sampled ${pct}% of tasks into review queue"
        else
            echo "[scheduler] ${cid} — review sampling insert failed" >&2
        fi
    fi
}

record_run() {
    local cid="$1" log_file="$2" started="$3" pack_file="$4" dataset_hash="$5"
    local candidate summary_file sver thr sql
    candidate="$(grep -oE 'Evaluating candidate: [^ ]+' "${log_file}" 2>/dev/null | tail -1 | sed 's/.*: //')"
    if [[ -z "${candidate}" ]]; then
        echo "[scheduler] ${cid} — no candidate id in log; run not recorded" >&2
        return 0
    fi
    summary_file="${DATA_ROOT}/candidates/${candidate}/summary.json"
    if [[ ! -f "${summary_file}" ]]; then
        echo "[scheduler] ${cid} — summary.json missing (${candidate}); run not recorded" >&2
        return 0
    fi
    sver="$(git -C "${REPO_ROOT}" rev-parse --short HEAD 2>/dev/null || echo unknown)"
    thr="${HSM_EVAL_PASS_THRESHOLD:-0.75}"
    sql="$("${PYTHON}" - "${cid}" "${candidate}" "${sver}" "${thr}" "${started}" "${summary_file}" "${dataset_hash}" <<'PY'
import json, sys
cid, candidate, sver, thr, started, path, dataset_hash = sys.argv[1:8]
s = json.load(open(path))
def num(x):
    try: return float(x)
    except (TypeError, ValueError): return None
mean, fin, err = num(s.get("mean_score")), num(s.get("finalize_rate")), num(s.get("error_rate"))
n = int(s.get("n") or 0)
thrf = float(thr)
passed = mean is not None and mean >= thrf
lit = lambda v: "NULL" if v is None else repr(v)
summ = json.dumps(s).replace("'", "''")
# Dataset pin captured at pack-export time (see company_eval_dataset_content_hash).
# Strict hex-64 validation: anything else (psql failure, empty) records NULL.
dh = dataset_hash.strip().lower()
dhlit = f"'{dh}'" if len(dh) == 64 and all(c in "0123456789abcdef" for c in dh) else "NULL"
print(
    "INSERT INTO company_eval_runs "
    "(company_id,candidate,scorer_version,n_tasks,mean_score,finalize_rate,"
    "error_rate,pass_threshold,passed,summary,started_at,finished_at,dataset_content_hash) VALUES ("
    f"'{cid}','{candidate}','{sver}',{n},{lit(mean)},{lit(fin)},{lit(err)},"
    f"{thrf},{str(passed).upper()}::bool,'{summ}'::jsonb,"
    f"NULLIF('{started}','')::timestamptz,now(),{dhlit});"
)
PY
)"
    if [[ -z "${sql}" ]]; then
        echo "[scheduler] ${cid} — could not build run record SQL" >&2
        return 0
    fi
    if psql "${DBURL}" -v ON_ERROR_STOP=1 -q -c "${sql}" >/dev/null 2>&1; then
        echo "[scheduler] ${cid} — recorded run ${candidate} (scorer ${sver})"
        # Governance: re-evaluate kill-criteria against the fresh run history.
        # Best-effort — a firing criterion is surfaced on the dashboard; the
        # scheduler only logs it, it never auto-reverts (human-in-the-loop).
        local fired
        fired="$(psql "${DBURL}" -tAc "SELECT eval_company_kill_criteria('${cid}');" 2>/dev/null | tr -d '[:space:]')"
        if [[ -n "${fired}" && "${fired}" != "0" ]]; then
            echo "[scheduler] ${cid} — ⚠ ${fired} kill-criteria FIRING (see dashboard)"
        fi
        # Queue a sampled subset of this run's tasks for human review.
        sample_reviews "${cid}" "${candidate}" "${sver}" "${pack_file}"
    else
        echo "[scheduler] ${cid} — failed to persist run record" >&2
    fi
}

STAMP="$(date -u +%Y-%m-%dT%H:%M:%SZ)"
echo "[scheduler] ${STAMP} api=${API_BASE} dry_run=${DRY_RUN}"

# Liveness heartbeat (bead hsm-scheduled-workflow-health-alarm-1ss): a cron
# that silently stops firing looks healthy on every dashboard. Each pass
# stamps this file; scripts/agent-red-squigglies.sh warns when a machine that
# HAS run the scheduler goes stale (absent file = scheduler never installed
# here, and silence is correct). Best-effort by design.
HEARTBEAT_FILE="${HSM_EVAL_SCHEDULER_HEARTBEAT:-${HOME}/.hsm/meta-harness/scheduler/heartbeat}"
mkdir -p "$(dirname "${HEARTBEAT_FILE}")" 2>/dev/null || true
date -u +%s > "${HEARTBEAT_FILE}" 2>/dev/null || true

# Companies with at least one enabled eval task.
# (portable: macOS ships bash 3.2 — no `mapfile`)
COMPANIES=()
while IFS= read -r _row; do
    [[ -n "${_row}" ]] && COMPANIES+=("${_row}")
done < <(psql "${DBURL}" -tAc \
    "SELECT DISTINCT company_id FROM company_eval_packs WHERE enabled = TRUE ORDER BY company_id")

if [[ "${#COMPANIES[@]}" -eq 0 ]]; then
    echo "[scheduler] no companies with enabled eval packs — nothing to do"
    exit 0
fi
echo "[scheduler] ${#COMPANIES[@]} company(ies) with enabled packs"

rc_any=0
for cid in "${COMPANIES[@]}"; do
    [[ -z "${cid}" ]] && continue
    pack_file="${PACK_DIR}/${cid}.yaml"
    if ! curl -fsS "${API_BASE}/api/company/companies/${cid}/eval-pack" -o "${pack_file}"; then
        echo "[scheduler] ${cid} — pack fetch FAILED, skipping" >&2
        rc_any=1
        continue
    fi
    # Pin the dataset content the run is about to score against, captured NOW
    # (run start) so a mid-run pack edit is visible as drift against this pin.
    # Best-effort: an empty hash records NULL, never fails the run.
    dataset_hash="$(psql "${DBURL}" -tAc "SELECT company_eval_dataset_content_hash('${cid}');" 2>/dev/null | tr -d '[:space:]')"
    # Validate the fetched pack and report task count.
    if ! ntasks="$("${PYTHON}" - "${pack_file}" <<'PY'
import json, sys
sys.path.insert(0, "scripts/meta-harness")
from pack_loader import load_pack
p = load_pack(sys.argv[1])
print(len(p["tasks"]))
PY
)"; then
        echo "[scheduler] ${cid} — pack INVALID, skipping" >&2
        rc_any=1
        continue
    fi

    if [[ "${DRY_RUN}" -eq 1 ]]; then
        echo "[scheduler] ${cid} — would run ${ntasks} task(s) (dry-run)"
        continue
    fi

    log_file="${LOG_DIR}/${cid}.$(date -u +%Y%m%dT%H%M%SZ).log"
    run_started="$(date -u +%Y-%m-%dT%H:%M:%SZ)"
    echo "[scheduler] ${cid} — running ${ntasks} task(s) → ${log_file}"
    # run_company_eval.sh holds the serialization lock; overlapping companies
    # queue here rather than contend for the shared worker.
    if ! "${SCRIPT_DIR}/run_company_eval.sh" --pack "${pack_file}" >> "${log_file}" 2>&1; then
        # Non-zero is expected when the quality gate fails; record and continue.
        echo "[scheduler] ${cid} — finished non-zero (see ${log_file})"
        rc_any=1
    else
        echo "[scheduler] ${cid} — finished OK"
    fi
    # Record the run regardless of pass/fail (a failing run is still history).
    record_run "${cid}" "${log_file}" "${run_started}" "${pack_file}" "${dataset_hash}"
done

echo "[scheduler] done"
exit "${rc_any}"
