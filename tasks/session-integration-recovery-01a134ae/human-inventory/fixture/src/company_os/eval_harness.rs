//! Deterministic check-function evaluation against stored agent-run traces.
//!
//! Stage-2 of the two-stage self-improvement eval pipeline.
//! Stage-1 (statistical) runs inside `post_replay_proposal`; stage-2 runs here
//! and is invoked after a pack is curated.

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{FromRow, PgPool, Postgres, Transaction};
use uuid::Uuid;

// ---------------------------------------------------------------------------
// Public types
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct CheckFunction {
    pub id: Uuid,
    pub invariant_name: String,
    pub description: String,
    /// `must_contain` | `must_not_contain` | `regex` | `json_path_exists`
    pub check_kind: String,
    /// The pattern / path / keyword to evaluate
    pub check_body: String,
    /// `output` | `tool_input` | `any_step`
    pub applies_to: String,
    /// `warn` | `fail`
    pub severity: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CheckResult {
    pub invariant_name: String,
    pub passed: bool,
    pub severity: String,
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvalResult {
    pub pack_id: Uuid,
    pub stage: String,
    pub passed: bool,
    pub total_checks: usize,
    pub failed_checks: usize,
    pub warn_checks: usize,
    pub check_results: Vec<CheckResult>,
}

// ---------------------------------------------------------------------------
// Core evaluation logic
// ---------------------------------------------------------------------------

/// Run all applicable check functions against a single trace's steps.
pub fn evaluate_trace_steps(steps: &[Value], checks: &[CheckFunction]) -> Vec<CheckResult> {
    let mut results = Vec::new();

    for check in checks {
        let targets: Vec<String> = steps
            .iter()
            .filter_map(|s| extract_target(s, &check.applies_to))
            .collect();

        let (passed, detail) = evaluate_check(check, &targets);
        results.push(CheckResult {
            invariant_name: check.invariant_name.clone(),
            passed,
            severity: check.severity.clone(),
            detail,
        });
    }

    results
}

fn extract_target(step: &Value, applies_to: &str) -> Option<String> {
    match applies_to {
        "output" => {
            let kind = step.get("step_kind")?.as_str()?;
            if kind == "tool_end" || kind == "llm_call" {
                step.get("output").and_then(|v| {
                    v.as_str()
                        .map(|s| s.to_string())
                        .or_else(|| Some(v.to_string()))
                })
            } else {
                None
            }
        }
        "tool_input" => {
            let kind = step.get("step_kind")?.as_str()?;
            if kind == "tool_start" {
                step.get("input").and_then(|v| {
                    v.as_str()
                        .map(|s| s.to_string())
                        .or_else(|| Some(v.to_string()))
                })
            } else {
                None
            }
        }
        "any_step" => {
            let mut parts = vec![];
            if let Some(i) = step.get("input") {
                parts.push(i.to_string());
            }
            if let Some(o) = step.get("output") {
                parts.push(o.to_string());
            }
            if parts.is_empty() {
                None
            } else {
                Some(parts.join(" "))
            }
        }
        _ => None,
    }
}

fn evaluate_check(check: &CheckFunction, targets: &[String]) -> (bool, Option<String>) {
    if targets.is_empty() {
        let vacuously_safe = check.check_kind == "must_not_contain";
        return (
            vacuously_safe,
            Some(if vacuously_safe {
                "no applicable steps found; forbidden content is absent".to_string()
            } else {
                "no applicable steps found; positive evidence is missing".to_string()
            }),
        );
    }

    let combined = targets.join("\n");

    match check.check_kind.as_str() {
        "must_contain" => {
            let found = combined.contains(&check.check_body);
            let detail = if found {
                None
            } else {
                Some(format!("required string not found: {:?}", check.check_body))
            };
            (found, detail)
        }
        "must_not_contain" => {
            let found = combined.contains(&check.check_body);
            let detail = if found {
                Some(format!("forbidden string found: {:?}", check.check_body))
            } else {
                None
            };
            (!found, detail)
        }
        "regex" => match Regex::new(&check.check_body) {
            Ok(re) => {
                let found = re.is_match(&combined);
                let detail = if found {
                    None
                } else {
                    Some(format!("regex did not match: {}", check.check_body))
                };
                (found, detail)
            }
            Err(e) => (false, Some(format!("invalid regex: {e}"))),
        },
        "json_path_exists" => {
            // Simple dotted-path existence check (no array indexing).
            let found = targets.iter().any(|t| {
                if let Ok(val) = serde_json::from_str::<Value>(t) {
                    json_path_exists(&val, &check.check_body)
                } else {
                    false
                }
            });
            let detail = if found {
                None
            } else {
                Some(format!("json path not found: {}", check.check_body))
            };
            (found, detail)
        }
        other => (false, Some(format!("unknown check_kind: {other}"))),
    }
}

fn json_path_exists(val: &Value, path: &str) -> bool {
    let mut cur = val;
    for key in path.split('.') {
        match cur.get(key) {
            Some(next) => cur = next,
            None => return false,
        }
    }
    true
}

// ---------------------------------------------------------------------------
// Full pack evaluation (loads traces + check functions from DB)
// ---------------------------------------------------------------------------

/// Run all check functions from `failure_class` against all target traces in `pack_id`.
/// Returns an aggregate `EvalResult`.
/// Transaction-bound core of `run_eval`, so an admitted route can commit this work in
/// the same transaction that revalidated its authority. `run_eval` remains a pool
/// wrapper so every existing caller is unchanged.
pub async fn run_eval_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    pack_id: Uuid,
    failure_class: &str,
) -> Result<EvalResult, sqlx::Error> {
    // 1. Load check functions for this class (+ global ones where failure_class IS NULL).
    let checks: Vec<CheckFunction> = sqlx::query_as::<_, CheckFunction>(
        r#"SELECT id, invariant_name, description, check_kind, check_body, applies_to, severity
           FROM si_check_functions
           WHERE company_id = $1
             AND (failure_class = $2 OR failure_class IS NULL)"#,
    )
    .bind(company_id)
    .bind(failure_class)
    .fetch_all(&mut **tx)
    .await?;

    // 2. Load target trace IDs from the benchmark pack.
    let trace_ids: Vec<Uuid> = sqlx::query_scalar::<_, Uuid>(
        r#"SELECT bt.trace_id
           FROM si_benchmark_traces bt
           WHERE bt.pack_id = $1 AND bt.role = 'target'"#,
    )
    .bind(pack_id)
    .fetch_all(&mut **tx)
    .await?;

    if trace_ids.is_empty() {
        return Ok(missing_evidence_result(
            pack_id,
            "benchmark pack has no target traces",
        ));
    }

    if checks.is_empty() {
        return Ok(missing_evidence_result(
            pack_id,
            "no check functions apply to this evaluation",
        ));
    }

    // 3. For each trace, load its steps and run checks.
    let mut all_results: Vec<CheckResult> = Vec::new();

    for trace_id in &trace_ids {
        let steps =
            crate::company_os::trace_store::load_trace_steps_tx(&mut *tx, *trace_id).await?;
        if steps.is_empty() {
            all_results.push(CheckResult {
                invariant_name: "trace_evidence_present".to_string(),
                passed: false,
                severity: "fail".to_string(),
                detail: Some(format!("target trace {trace_id} has no persisted steps")),
            });
            continue;
        }
        let mut results = evaluate_trace_steps(&steps, &checks);
        all_results.append(&mut results);
    }

    // 4. Aggregate.
    let failed_checks = all_results
        .iter()
        .filter(|r| !r.passed && r.severity == "fail")
        .count();
    let warn_checks = all_results
        .iter()
        .filter(|r| !r.passed && r.severity == "warn")
        .count();
    let total_checks = all_results.len();
    let passed = failed_checks == 0;

    Ok(EvalResult {
        pack_id,
        stage: "trace_replay".into(),
        passed,
        total_checks,
        failed_checks,
        warn_checks,
        check_results: all_results,
    })
}

pub async fn run_eval(
    pool: &PgPool,
    company_id: Uuid,
    pack_id: Uuid,
    failure_class: &str,
) -> Result<EvalResult, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let result = run_eval_tx(&mut tx, company_id, pack_id, failure_class).await?;
    tx.commit().await?;
    Ok(result)
}

// ---------------------------------------------------------------------------
// Task 5: claim-gated evaluation with exact proof reuse
// ---------------------------------------------------------------------------

use super::validation_broker::{
    acquire_validation_claim_tx, complete_validation_claim_tx, fail_validation_claim_tx,
    validation_request_fingerprint, ClaimOutcome, ValidationClaimError, ValidationClaimRequest,
    ValidationProof, ValidationProofInput, ValidationRequestIdentity,
};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

// Claim-gated evaluation API. Complete and self-contained but not yet wired to a
// call site — `run_eval` (the base) is live in `self_improvement`, while this
// validation-broker-gated wrapper awaits its integration point. Retained (rather
// than deleted) because it is a finished feature over the landed validation
// broker; the `allow(dead_code)` marks the intentional not-yet-wired state.

/// Environment identity the caller must supply so proof reuse is refused across
/// Git, environment, or feature drift. Blank fields fail fingerprinting closed.
#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct EvalClaimContext {
    pub claimant: String,
    pub git_head: String,
    pub workspace_fingerprint: String,
    pub dependency_fingerprint: String,
    pub toolchain_fingerprint: String,
    pub policy_fingerprint: String,
    pub feature_flags: Vec<String>,
    pub environment: BTreeMap<String, String>,
    pub lease_seconds: i64,
}

/// Outcome of a claim-gated evaluation.
#[allow(dead_code)]
#[derive(Debug)]
pub enum EvalClaimRun {
    /// This caller won the claim and ran the evaluation.
    Ran(EvalResult),
    /// An exact, passed, unexpired proof already existed; the evaluation was
    /// not re-run. The proof carries the artifact identity of the prior run.
    Reused(ValidationProof),
    /// Another claimant currently holds this evaluation.
    Busy,
}

#[allow(dead_code)]
fn eval_identity(
    company_id: Uuid,
    pack_id: Uuid,
    failure_class: &str,
    context: &EvalClaimContext,
) -> ValidationRequestIdentity {
    ValidationRequestIdentity {
        schema_version: "validation-request/v1".to_string(),
        validation_kind: "eval_pack".to_string(),
        argv: vec![
            "company_os_eval".to_string(),
            pack_id.to_string(),
            failure_class.to_string(),
        ],
        command_class: "eval".to_string(),
        cwd: format!("company:{company_id}"),
        git_head: context.git_head.clone(),
        workspace_fingerprint: context.workspace_fingerprint.clone(),
        dependency_fingerprint: context.dependency_fingerprint.clone(),
        toolchain_fingerprint: context.toolchain_fingerprint.clone(),
        feature_flags: context.feature_flags.clone(),
        environment: context.environment.clone(),
        policy_fingerprint: context.policy_fingerprint.clone(),
        validator_version: "eval_harness/v1".to_string(),
        external_snapshot_fingerprints: BTreeMap::new(),
        artifact_schema: None,
        artifact_hash: None,
    }
}

/// Serialize the eval result and hash it — the artifact identity attached to
/// published proof.
#[allow(dead_code)]
fn eval_result_digest(result: &EvalResult) -> (String, Value) {
    let serialized = serde_json::to_vec(result).unwrap_or_default();
    let digest = format!("{:x}", Sha256::digest(&serialized));
    let artifacts = serde_json::json!([format!("eval_result.json:sha256:{digest}")]);
    (digest, artifacts)
}

/// Claim-gated wrapper around [`run_eval`]: serializes concurrent equivalent
/// evaluations, reuses exact passed proof, and publishes proof with artifact
/// hashes after a passing run. Failed runs release the claim without proof.
#[allow(dead_code)]
pub async fn run_eval_with_claim(
    pool: &PgPool,
    company_id: Uuid,
    pack_id: Uuid,
    failure_class: &str,
    context: &EvalClaimContext,
) -> Result<EvalClaimRun, ValidationClaimError> {
    let identity = eval_identity(company_id, pack_id, failure_class, context);
    let fingerprint =
        validation_request_fingerprint(&identity).map_err(ValidationClaimError::Fingerprint)?;
    let proof_key = format!("eval:{pack_id}:{failure_class}");
    let request = ValidationClaimRequest {
        proof_key: proof_key.clone(),
        claimant: context.claimant.clone(),
        identity,
        task_id: None,
        run_id: None,
        region_id: None,
        lease_seconds: context.lease_seconds.max(60),
    };

    let attempt = match acquire_validation_claim_tx(pool, company_id, &request).await? {
        ClaimOutcome::Reused(proof) => return Ok(EvalClaimRun::Reused(proof)),
        ClaimOutcome::Busy(_) => return Ok(EvalClaimRun::Busy),
        ClaimOutcome::Acquired(attempt) => attempt,
    };

    let evaluated = run_eval(pool, company_id, pack_id, failure_class).await;
    match evaluated {
        Ok(result) if result.passed => {
            let (digest, artifacts) = eval_result_digest(&result);
            complete_validation_claim_tx(
                pool,
                company_id,
                &proof_key,
                &context.claimant,
                attempt.claim_generation,
                attempt.id,
                &fingerprint,
                &ValidationProofInput {
                    command_fingerprint: format!("eval:{pack_id}"),
                    environment_fingerprint: context.workspace_fingerprint.clone(),
                    policy_fingerprint: context.policy_fingerprint.clone(),
                    validator_version: "eval_harness/v1".to_string(),
                    output_digest: digest,
                    artifacts,
                    reusable: true,
                    reusable_until: None,
                },
            )
            .await?;
            Ok(EvalClaimRun::Ran(result))
        }
        Ok(result) => {
            // Failing evidence releases the claim without publishing proof.
            fail_validation_claim_tx(
                pool,
                company_id,
                &proof_key,
                &context.claimant,
                attempt.claim_generation,
                attempt.id,
                "failed",
                Some("eval_failed"),
                None,
            )
            .await?;
            Ok(EvalClaimRun::Ran(result))
        }
        Err(error) => {
            // Evaluation infrastructure failure: release the claim, propagate.
            fail_validation_claim_tx(
                pool,
                company_id,
                &proof_key,
                &context.claimant,
                attempt.claim_generation,
                attempt.id,
                "failed",
                Some("eval_infrastructure_error"),
                None,
            )
            .await?;
            Err(ValidationClaimError::Db(error))
        }
    }
}

fn missing_evidence_result(pack_id: Uuid, detail: &str) -> EvalResult {
    EvalResult {
        pack_id,
        stage: "trace_replay".into(),
        passed: false,
        total_checks: 1,
        failed_checks: 1,
        warn_checks: 0,
        check_results: vec![CheckResult {
            invariant_name: "trace_evidence_present".to_string(),
            passed: false,
            severity: "fail".to_string(),
            detail: Some(detail.to_string()),
        }],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positive_checks_do_not_pass_without_applicable_evidence() {
        for check_kind in ["must_contain", "regex", "json_path_exists"] {
            let check = CheckFunction {
                id: Uuid::nil(),
                invariant_name: "positive-evidence".to_string(),
                description: "requires evidence".to_string(),
                check_kind: check_kind.to_string(),
                check_body: "required".to_string(),
                applies_to: "output".to_string(),
                severity: "fail".to_string(),
            };
            let (passed, detail) = evaluate_check(&check, &[]);
            assert!(!passed, "{check_kind} must not pass without evidence");
            assert!(detail.as_deref().unwrap_or("").contains("missing"));
        }

        let absence_check = CheckFunction {
            id: Uuid::nil(),
            invariant_name: "negative-evidence".to_string(),
            description: "forbids content".to_string(),
            check_kind: "must_not_contain".to_string(),
            check_body: "forbidden".to_string(),
            applies_to: "output".to_string(),
            severity: "fail".to_string(),
        };
        assert!(evaluate_check(&absence_check, &[]).0);
    }

    async fn seed_eval_pack(pool: &PgPool, slug: &str) -> (Uuid, Uuid) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id",
        )
        .bind(slug)
        .fetch_one(pool)
        .await
        .expect("seed company");
        sqlx::query(
            r#"INSERT INTO si_check_functions
               (company_id,failure_class,invariant_name,description,check_body,check_kind,applies_to,severity)
               VALUES ($1,'schema_mismatch','no-secret','Reject secret output','secret',
                       'must_not_contain','output','fail')"#,
        )
        .bind(company_id)
        .execute(pool)
        .await
        .expect("seed check");
        let pack_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO si_benchmark_packs(company_id,failure_class,name)
               VALUES($1,'schema_mismatch','Fail-closed pack') RETURNING id"#,
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .expect("seed pack");
        (company_id, pack_id)
    }

    async fn seed_target_trace(pool: &PgPool, company_id: Uuid, pack_id: Uuid) -> Uuid {
        let trace_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO agent_run_traces
               (company_id,actor,prompt_hash,outcome,failure_class)
               VALUES($1,'test','eval-evidence','error','schema_mismatch') RETURNING id"#,
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .expect("seed trace");
        sqlx::query(
            r#"INSERT INTO si_benchmark_traces(pack_id,trace_id,role,expected_outcome)
               VALUES($1,$2,'target','error')"#,
        )
        .bind(pack_id)
        .bind(trace_id)
        .execute(pool)
        .await
        .expect("seed target trace");
        trace_id
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn step_storage_failure_cannot_pass_evaluation(pool: PgPool) {
        let (company_id, pack_id) = seed_eval_pack(&pool, "eval-step-storage-error").await;
        let _ = seed_target_trace(&pool, company_id, pack_id).await;
        sqlx::query("DROP TABLE agent_run_trace_steps")
            .execute(&pool)
            .await
            .expect("break trace-step storage");

        let result = run_eval(&pool, company_id, pack_id, "schema_mismatch").await;
        assert!(
            result.is_err(),
            "step storage failure must be an evaluation error, got {result:?}"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn pack_without_target_traces_fails_for_missing_evidence(pool: PgPool) {
        let (company_id, pack_id) = seed_eval_pack(&pool, "eval-no-targets").await;

        let result = run_eval(&pool, company_id, pack_id, "schema_mismatch")
            .await
            .expect("evaluation result");
        assert!(
            !result.passed,
            "an empty target set is not passing evidence"
        );
        assert!(
            result.failed_checks > 0,
            "missing evidence must be explicit"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn target_trace_without_steps_fails_for_missing_evidence(pool: PgPool) {
        let (company_id, pack_id) = seed_eval_pack(&pool, "eval-no-steps").await;
        let _ = seed_target_trace(&pool, company_id, pack_id).await;

        let result = run_eval(&pool, company_id, pack_id, "schema_mismatch")
            .await
            .expect("evaluation result");
        assert!(!result.passed, "an empty trace is not passing evidence");
        assert!(
            result.failed_checks > 0,
            "missing evidence must be explicit"
        );
    }

    // ── Task 5: claim-gated evaluation with exact proof reuse ────────────

    async fn seed_clean_step(pool: &PgPool, trace_id: Uuid) {
        sqlx::query(
            r#"INSERT INTO agent_run_trace_steps(trace_id,turn,step_kind,output)
               VALUES($1,1,'llm_call','"clean evidence output"'::jsonb)"#,
        )
        .bind(trace_id)
        .execute(pool)
        .await
        .expect("seed step");
        sqlx::query("UPDATE agent_run_traces SET trace_complete=true WHERE id=$1")
            .bind(trace_id)
            .execute(pool)
            .await
            .expect("complete the persisted fixture trace");
    }

    fn claim_context(git_head: &str) -> EvalClaimContext {
        EvalClaimContext {
            claimant: "eval-worker".to_string(),
            git_head: git_head.to_string(),
            workspace_fingerprint: "workspace".to_string(),
            dependency_fingerprint: "deps".to_string(),
            toolchain_fingerprint: "toolchain".to_string(),
            policy_fingerprint: "policy".to_string(),
            feature_flags: vec![],
            environment: std::collections::BTreeMap::new(),
            lease_seconds: 300,
        }
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn passing_eval_publishes_proof_and_exact_repeat_reuses_it(pool: PgPool) {
        let (company_id, pack_id) = seed_eval_pack(&pool, "eval-claim-reuse").await;
        let trace_id = seed_target_trace(&pool, company_id, pack_id).await;
        seed_clean_step(&pool, trace_id).await;
        let context = claim_context("git-head-1");

        // First run executes and passes (check is must_not_contain 'secret').
        let first = run_eval_with_claim(&pool, company_id, pack_id, "schema_mismatch", &context)
            .await
            .expect("first claim run");
        match first {
            EvalClaimRun::Ran(result) => assert!(result.passed, "clean trace must pass"),
            other => panic!("expected Ran, got {other:?}"),
        }

        // Proof exists with non-empty artifact identity.
        let artifacts: serde_json::Value = sqlx::query_scalar::<_, sqlx::types::Json<Value>>(
            "SELECT artifacts FROM company_validation_proofs WHERE company_id=$1 LIMIT 1",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("proof row")
        .0;
        assert!(artifacts.as_array().is_some_and(|a| !a.is_empty()));
        assert!(artifacts[0]
            .as_str()
            .unwrap_or("")
            .starts_with("eval_result.json:sha256:"));

        // Exact repeat reuses the proof instead of re-running.
        let second = run_eval_with_claim(&pool, company_id, pack_id, "schema_mismatch", &context)
            .await
            .expect("second claim run");
        match second {
            EvalClaimRun::Reused(proof) => {
                assert!(proof.reusable);
                assert!(proof
                    .output_digest
                    .bytes()
                    .all(|byte| byte.is_ascii_hexdigit()));
            }
            other => panic!("exact repeat must reuse proof, got {other:?}"),
        }
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn proof_reuse_is_refused_across_git_drift(pool: PgPool) {
        let (company_id, pack_id) = seed_eval_pack(&pool, "eval-claim-drift").await;
        let trace_id = seed_target_trace(&pool, company_id, pack_id).await;
        seed_clean_step(&pool, trace_id).await;

        let first = run_eval_with_claim(
            &pool,
            company_id,
            pack_id,
            "schema_mismatch",
            &claim_context("git-head-1"),
        )
        .await
        .expect("first claim run");
        assert!(matches!(first, EvalClaimRun::Ran(_)));

        // A different Git head must NOT reuse the prior proof.
        let drifted = run_eval_with_claim(
            &pool,
            company_id,
            pack_id,
            "schema_mismatch",
            &claim_context("git-head-2"),
        )
        .await
        .expect("drifted claim run");
        assert!(
            matches!(drifted, EvalClaimRun::Ran(_)),
            "git drift must force a fresh run, got {drifted:?}"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn failing_eval_releases_claim_without_proof(pool: PgPool) {
        // Pack with no target traces → missing-evidence failure.
        let (company_id, pack_id) = seed_eval_pack(&pool, "eval-claim-fail").await;
        let context = claim_context("git-head-1");

        let first = run_eval_with_claim(&pool, company_id, pack_id, "schema_mismatch", &context)
            .await
            .expect("first claim run");
        match first {
            EvalClaimRun::Ran(result) => assert!(!result.passed),
            other => panic!("expected Ran, got {other:?}"),
        }

        // No proof was published.
        let proofs: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM company_validation_proofs WHERE company_id=$1",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("count proofs");
        assert_eq!(proofs, 0, "a failing eval must not publish reusable proof");

        // The claim was released: an identical repeat runs again (not Busy).
        let second = run_eval_with_claim(&pool, company_id, pack_id, "schema_mismatch", &context)
            .await
            .expect("second claim run");
        assert!(
            matches!(second, EvalClaimRun::Ran(_)),
            "released claim must be re-acquirable, got {second:?}"
        );
    }
}
