#!/usr/bin/env bash
# Repair: 3cbb8289 committed src/company_os/intelligence_operator.rs whole and
# swept up another session's in-flight hunks that reference an uncommitted
# helper (memory_arbitrator::canonical_memory_body), so HEAD does not compile.
# Stage the pre-commit base plus ONLY this session's idempotency guard; the
# working tree (their merged version) is left as it is.
set -euo pipefail
cd "$(dirname "$0")/.."
[[ -f .git/index.lock ]] && ! pgrep -f "git (commit|add|rebase|merge|update-index|apply)" >/dev/null && rm -f .git/index.lock
python3.12 - <<'PY'
import subprocess
base = subprocess.run(["git","show","3cbb8289~1:src/company_os/intelligence_operator.rs"],capture_output=True,text=True,check=True).stdout
old='''    for (company_id, weights) in by_company {
        let body = serde_json::to_string_pretty(&weights).unwrap_or_else(|_| "[]".into());
        let title = format!(
            "Dream routing snapshot · {}",
            chrono::Utc::now().format("%Y-%m-%d")
        );
        let mem_req = super::memory_arbitrator::MemoryWriteRequest::dream_episodic(
'''
new='''    for (company_id, weights) in by_company {
        let body = serde_json::to_string_pretty(&weights).unwrap_or_else(|_| "[]".into());
        let title = format!(
            "Dream routing snapshot · {}",
            chrono::Utc::now().format("%Y-%m-%d")
        );
        // Idempotency guard. This tick runs many times a day and, before this
        // check, appended a new memory row and a governance event on every
        // run even when nothing changed: by 2026-09-15 the shared database
        // held 182,108 "Dream routing snapshot" memory rows (99.8% of all
        // company memory) with a handful of distinct bodies, which drowned
        // vector retrieval in exact duplicates. A snapshot is written only
        // when today's title+body for this company is not already recorded.
        if dream_snapshot_already_recorded(pool, company_id, &title, &body).await? {
            continue;
        }
        let mem_req = super::memory_arbitrator::MemoryWriteRequest::dream_episodic(
'''
assert base.count(old)==1, "loop anchor"
s = base.replace(old,new,1)
anchor='fn db_err(e: sqlx::Error) -> (StatusCode, Json<Value>) {'
helper='''/// True when an identical dream routing snapshot (same company, same day title,
/// same body) already exists, so the tick must not append another copy.
async fn dream_snapshot_already_recorded(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    title: &str,
    body: &str,
) -> Result<bool, sqlx::Error> {
    let exists: Option<i32> = sqlx::query_scalar(
        r#"SELECT 1
           FROM company_memory_entries_stored
           WHERE company_id = $1
             AND source = 'dream_engine'
             AND title = $2
             AND md5(coalesce(body, '')) = md5($3)
           LIMIT 1"#,
    )
    .bind(company_id)
    .bind(title)
    .bind(body)
    .fetch_optional(pool)
    .await?;
    Ok(exists.is_some())
}

'''
assert s.count(anchor)==1, "helper anchor"
s = s.replace(anchor, helper+anchor,1)
blob = subprocess.run(["git","hash-object","-w","--stdin"],input=s,capture_output=True,text=True,check=True).stdout.strip()
subprocess.run(["git","update-index","--cacheinfo",f"100644,{blob},src/company_os/intelligence_operator.rs"],check=True)
print("staged repaired intelligence_operator.rs (base + guard only)")
PY
git diff --cached --stat
git commit -q -m "fix(company-os): keep only this session's dedupe guard in intelligence_operator.rs

3cbb8289 committed the file whole and captured another session's in-flight
hunks that call memory_arbitrator::canonical_memory_body, which is not
committed, so HEAD did not compile. This restores the pre-commit base plus
the dream_snapshot_already_recorded guard. The working tree is unchanged.

Co-Authored-By: Claude Fable 5.1 <noreply@anthropic.com>"
git log --oneline -1
echo "HEAD references canonical_memory_body: $(git show HEAD:src/company_os/intelligence_operator.rs | grep -c canonical_memory_body)"
