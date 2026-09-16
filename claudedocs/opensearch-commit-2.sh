#!/usr/bin/env bash
# Round 2 (2026-09-15): judge scorer, ledger time-zone migration, sweep dedupe.
set -euo pipefail
cd "$(dirname "$0")/.."
if [[ -f .git/index.lock ]]; then
  pgrep -f "git (commit|add|rebase|merge|update-index|apply)" >/dev/null && { echo "git busy" >&2; exit 1; }
  rm -f .git/index.lock
fi
python3.12 - <<'PY'
import subprocess
def head(p): return subprocess.run(["git","show",f"HEAD:{p}"],capture_output=True,text=True,check=True).stdout
def stage(p, c):
    blob=subprocess.run(["git","hash-object","-w","--stdin"],input=c,capture_output=True,text=True,check=True).stdout.strip()
    subprocess.run(["git","update-index","--add","--cacheinfo",f"100644,{blob},{p}"],check=True); print("staged (partial):",p)
p="src/company_os/eval_packs.rs"; s=head(p)
old='''            {
                "scorer": "composite",'''
new='''            {
                "scorer": "judge",
                "purpose": "Semantic grade of the final answer against a rubric by a pinned judge model (HSM_EVAL_JUDGE_MODEL); fails closed, never a free backend, cached, cannot outvote deterministic scorers.",
                "kpis": {
                    "judge_rubric": "str",
                    "judge_expected": "str (optional reference answer)",
                    "judge_min_score": "float 0-1 (default 0.7)"
                }
            },
            {
                "scorer": "composite",'''
assert s.count(old)==1, "catalog anchor"; stage(p, s.replace(old,new,1))
PY
git add migrations/20260915030000__memory_entry_ledger_timezone_normalize.sql \
  scripts/meta-harness/kpi_verifier.py scripts/meta-harness/test_kpi_verifier_judge.py \
  scripts/pgvector-sweep.sh docs/company-os/eval-pack-and-scoring-contract.md docs/company-os/OPENSEARCH_AGENT_TRACES.md
git diff --cached --stat
git commit -F - <<'MSG'
feat(eval): LLM-as-judge scorer, memory-ledger time-zone normalization, deduped vector sweep

- kpi_verifier: `judge` scorer pinned by HSM_EVAL_JUDGE_MODEL, fail-closed,
  refuses free backends, strict JSON, cached, judge_min_score gate, provenance;
  composite hook only when judge_rubric is declared; 6 fake-judge tests; docs
  and Rust scorer catalog entry
- migration 20260915030000: company_memory_snapshot_normalize + normalized
  comparison in company_memory_entry_append_transition / projection_drift,
  from_snapshot taken from the ledger's own previous event (replay byte-exact
  rule). Proven red/green in a rolled-back transaction under
  SET TIME ZONE 'America/Toronto' (bead hsm-n5v7)
- pgvector sweep: DEDUPE=1 (one row per distinct body) and distance-based recall;
  deduped corpus is 398 vectors, every index config recall 1.0 at sub-ms

Co-Authored-By: Claude Fable 5.1 <noreply@anthropic.com>
MSG
git log --oneline -1
