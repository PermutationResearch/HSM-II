use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::types::Json as SqlxJson;
use sqlx::{PgPool, Postgres, Transaction};
use std::collections::BTreeMap;
use std::error::Error;
use std::fmt;
use uuid::Uuid;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ValidationRequestIdentity {
    pub schema_version: String,
    pub validation_kind: String,
    pub argv: Vec<String>,
    pub command_class: String,
    pub cwd: String,
    pub git_head: String,
    pub workspace_fingerprint: String,
    pub dependency_fingerprint: String,
    pub toolchain_fingerprint: String,
    pub feature_flags: Vec<String>,
    pub environment: BTreeMap<String, String>,
    pub policy_fingerprint: String,
    pub validator_version: String,
    pub external_snapshot_fingerprints: BTreeMap<String, String>,
    pub artifact_schema: Option<String>,
    pub artifact_hash: Option<String>,
}

#[derive(Debug)]
pub enum ValidationFingerprintError {
    MissingIdentityField(&'static str),
    BlankMapKey(&'static str),
    BlankMapValue(&'static str),
    BlankFeatureFlag,
    IncompleteArtifactIdentity,
    Serialization(serde_json::Error),
}

impl fmt::Display for ValidationFingerprintError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingIdentityField(field) => {
                write!(
                    formatter,
                    "validation identity field `{field}` must not be blank"
                )
            }
            Self::BlankMapKey(field) => {
                write!(
                    formatter,
                    "validation identity map `{field}` has a blank key"
                )
            }
            Self::BlankMapValue(field) => {
                write!(
                    formatter,
                    "validation identity map `{field}` has a blank value"
                )
            }
            Self::BlankFeatureFlag => {
                formatter.write_str("validation identity feature flags must not be blank")
            }
            Self::IncompleteArtifactIdentity => formatter.write_str(
                "validation artifact identity requires both artifact_schema and artifact_hash",
            ),
            Self::Serialization(message) => {
                write!(
                    formatter,
                    "failed to serialize validation identity: {message}"
                )
            }
        }
    }
}

impl Error for ValidationFingerprintError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Serialization(error) => Some(error),
            _ => None,
        }
    }
}

#[derive(Serialize)]
struct CanonicalValidationRequestIdentity<'a> {
    schema_version: &'a str,
    validation_kind: &'a str,
    argv: &'a [String],
    command_class: &'a str,
    cwd: &'a str,
    git_head: &'a str,
    workspace_fingerprint: &'a str,
    dependency_fingerprint: &'a str,
    toolchain_fingerprint: &'a str,
    feature_flags: Vec<&'a str>,
    environment: &'a BTreeMap<String, String>,
    policy_fingerprint: &'a str,
    validator_version: &'a str,
    external_snapshot_fingerprints: &'a BTreeMap<String, String>,
    artifact_schema: &'a Option<String>,
    artifact_hash: &'a Option<String>,
}

pub fn validation_request_fingerprint(
    identity: &ValidationRequestIdentity,
) -> Result<String, ValidationFingerprintError> {
    validate_required("schema_version", &identity.schema_version)?;
    validate_required("validation_kind", &identity.validation_kind)?;
    if identity.argv.is_empty() {
        return Err(ValidationFingerprintError::MissingIdentityField("argv"));
    }
    for value in &identity.argv {
        validate_required("argv item", value)?;
    }
    validate_required("command_class", &identity.command_class)?;
    validate_required("cwd", &identity.cwd)?;
    validate_required("git_head", &identity.git_head)?;
    validate_required("workspace_fingerprint", &identity.workspace_fingerprint)?;
    validate_required("dependency_fingerprint", &identity.dependency_fingerprint)?;
    validate_required("toolchain_fingerprint", &identity.toolchain_fingerprint)?;
    validate_required("policy_fingerprint", &identity.policy_fingerprint)?;
    validate_required("validator_version", &identity.validator_version)?;

    if identity.environment.keys().any(|key| key.trim().is_empty()) {
        return Err(ValidationFingerprintError::BlankMapKey("environment"));
    }
    if identity
        .external_snapshot_fingerprints
        .keys()
        .any(|key| key.trim().is_empty())
    {
        return Err(ValidationFingerprintError::BlankMapKey(
            "external_snapshot_fingerprints",
        ));
    }
    if identity
        .external_snapshot_fingerprints
        .values()
        .any(|value| value.trim().is_empty())
    {
        return Err(ValidationFingerprintError::BlankMapValue(
            "external_snapshot_fingerprints",
        ));
    }

    if let Some(schema) = &identity.artifact_schema {
        validate_required("artifact_schema", schema)?;
    }
    if let Some(hash) = &identity.artifact_hash {
        validate_required("artifact_hash", hash)?;
    }
    if identity.artifact_schema.is_some() != identity.artifact_hash.is_some() {
        return Err(ValidationFingerprintError::IncompleteArtifactIdentity);
    }

    let mut feature_flags = identity
        .feature_flags
        .iter()
        .map(|flag| flag.trim())
        .collect::<Vec<_>>();
    if feature_flags.iter().any(|flag| flag.is_empty()) {
        return Err(ValidationFingerprintError::BlankFeatureFlag);
    }
    feature_flags.sort_unstable();
    feature_flags.dedup();

    let canonical = CanonicalValidationRequestIdentity {
        schema_version: &identity.schema_version,
        validation_kind: &identity.validation_kind,
        argv: &identity.argv,
        command_class: &identity.command_class,
        cwd: &identity.cwd,
        git_head: &identity.git_head,
        workspace_fingerprint: &identity.workspace_fingerprint,
        dependency_fingerprint: &identity.dependency_fingerprint,
        toolchain_fingerprint: &identity.toolchain_fingerprint,
        feature_flags,
        environment: &identity.environment,
        policy_fingerprint: &identity.policy_fingerprint,
        validator_version: &identity.validator_version,
        external_snapshot_fingerprints: &identity.external_snapshot_fingerprints,
        artifact_schema: &identity.artifact_schema,
        artifact_hash: &identity.artifact_hash,
    };
    let serialized =
        serde_json::to_vec(&canonical).map_err(ValidationFingerprintError::Serialization)?;

    Ok(format!("{:x}", Sha256::digest(serialized)))
}

fn validate_required(field: &'static str, value: &str) -> Result<(), ValidationFingerprintError> {
    if value.trim().is_empty() {
        Err(ValidationFingerprintError::MissingIdentityField(field))
    } else {
        Ok(())
    }
}

// ── Task 3: atomic claim / heartbeat / complete / fail coordination ─────────

/// Row projection of a coordination key.
#[derive(Clone, Debug, sqlx::FromRow, Serialize)]
pub struct ValidationKeyRow {
    pub company_id: Uuid,
    pub proof_key: String,
    pub status: String,
    pub claimed_by: Option<String>,
    pub claim_generation: i64,
    pub lease_expires_at: Option<DateTime<Utc>>,
}

/// Row projection of a validation attempt.
#[derive(Clone, Debug, sqlx::FromRow, Serialize)]
pub struct ValidationAttempt {
    pub id: Uuid,
    pub company_id: Uuid,
    pub proof_key: String,
    pub claim_generation: i64,
    pub state: String,
}

/// Row projection of reusable terminal proof.
#[derive(Clone, Debug, sqlx::FromRow, Serialize)]
pub struct ValidationProof {
    pub id: Uuid,
    pub company_id: Uuid,
    pub proof_key: String,
    pub attempt_id: Uuid,
    pub input_fingerprint: String,
    pub output_digest: String,
    pub reusable: bool,
    pub reusable_until: Option<DateTime<Utc>>,
}

/// The three mutually-exclusive results of asking for a validation claim.
#[derive(Debug)]
pub enum ClaimOutcome {
    /// The caller now owns the claim and must heartbeat/complete/fail it.
    Acquired(ValidationAttempt),
    /// An exact, passed, unexpired proof already exists — no work needed.
    Reused(ValidationProof),
    /// Someone else currently holds the claim.
    Busy(ValidationKeyRow),
}

/// Inputs required to publish reusable proof after a passed validation.
#[derive(Clone, Debug)]
pub struct ValidationProofInput {
    pub command_fingerprint: String,
    pub environment_fingerprint: String,
    pub policy_fingerprint: String,
    pub validator_version: String,
    pub output_digest: String,
    /// Non-empty JSON array of artifact references/hashes.
    pub artifacts: Value,
    pub reusable: bool,
    pub reusable_until: Option<DateTime<Utc>>,
}

/// Errors returned by the coordination operations. Database failures propagate
/// as [`ValidationClaimError::Db`] rather than being flattened into `Busy`.
#[derive(Debug)]
pub enum ValidationClaimError {
    Db(sqlx::Error),
    Fingerprint(ValidationFingerprintError),
    /// The caller's owner/generation no longer matches the live claim.
    StaleOrUnowned,
    /// The attempt is not in `running` state under this claim generation.
    AttemptNotRunning,
    /// `terminal_state` was not one of the recognized terminal values.
    InvalidTerminalState(String),
}

impl fmt::Display for ValidationClaimError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Db(error) => write!(formatter, "validation claim database error: {error}"),
            Self::Fingerprint(error) => write!(formatter, "validation identity error: {error}"),
            Self::StaleOrUnowned => {
                formatter.write_str("validation claim is stale or owned by another principal")
            }
            Self::AttemptNotRunning => {
                formatter.write_str("validation attempt is not running under this claim generation")
            }
            Self::InvalidTerminalState(value) => {
                write!(formatter, "invalid terminal_state: {value}")
            }
        }
    }
}

impl Error for ValidationClaimError {}

impl From<sqlx::Error> for ValidationClaimError {
    fn from(error: sqlx::Error) -> Self {
        Self::Db(error)
    }
}

/// Everything the caller supplies to acquire a claim.
#[derive(Clone, Debug)]
pub struct ValidationClaimRequest {
    pub proof_key: String,
    pub claimant: String,
    pub identity: ValidationRequestIdentity,
    pub task_id: Option<Uuid>,
    pub run_id: Option<Uuid>,
    pub region_id: Option<String>,
    pub lease_seconds: i64,
}

async fn insert_validation_receipt_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    actor: &str,
    action: &str,
    proof_key: &str,
    payload: Value,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        r#"INSERT INTO governance_events
           (company_id, actor, action, subject_type, subject_id, payload, origin)
           VALUES ($1, $2, $3, 'validation_key', $4, $5, 'system')"#,
    )
    .bind(company_id)
    .bind(actor)
    .bind(action)
    .bind(proof_key)
    .bind(SqlxJson(payload))
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Acquire a validation claim, reuse exact proof, or report the current holder.
///
/// One transaction: reuse check → stale-lease expiry → fenced claim → attempt
/// insert → governance receipt. A blank lease is clamped to at least one second.
pub async fn acquire_validation_claim_tx(
    pool: &PgPool,
    company_id: Uuid,
    request: &ValidationClaimRequest,
) -> Result<ClaimOutcome, ValidationClaimError> {
    let mut tx = pool.begin().await?;
    let outcome = acquire_validation_claim_in_tx(&mut tx, company_id, request).await?;
    tx.commit().await?;
    Ok(outcome)
}

/// Core of [`acquire_validation_claim_tx`] on a caller-owned transaction, so
/// the governed HTTP route can run it on the same transaction its admission
/// guard locked. Every outcome commits at the caller: `Reused` wrote nothing,
/// and `Busy` still persists the key upsert and stale-lease expiry exactly as
/// the pool wrapper always has.
pub(crate) async fn acquire_validation_claim_in_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    request: &ValidationClaimRequest,
) -> Result<ClaimOutcome, ValidationClaimError> {
    let request_fingerprint = validation_request_fingerprint(&request.identity)
        .map_err(ValidationClaimError::Fingerprint)?;
    let lease_seconds = request.lease_seconds.max(1);
    let mut canonical_request = serde_json::to_value(&request.identity)
        .map_err(|error| ValidationClaimError::Db(sqlx::Error::Decode(Box::new(error))))?;
    // company_validation_attempts.canonical_request is an append-only audit
    // record. Mirror validator_runner.rs's canonical_environment_keys: retain
    // only environment variable names, never their values, so a secret
    // carried in an env value is never durably stored in plaintext.
    if let Some(env_keys) = canonical_request
        .get("environment")
        .and_then(Value::as_object)
        .map(|env| env.keys().cloned().collect::<Vec<_>>())
    {
        if let Some(object) = canonical_request.as_object_mut() {
            object.insert("environment".to_owned(), json!(env_keys));
        }
    }

    // 1. Exact, passed, unexpired proof → reuse without touching the key.
    if let Some(proof) = sqlx::query_as::<_, ValidationProof>(
        r#"SELECT id, company_id, proof_key, attempt_id, input_fingerprint, output_digest,
                  reusable, reusable_until
           FROM company_validation_proofs
           WHERE company_id = $1 AND proof_key = $2 AND outcome = 'passed'
             AND reusable = TRUE AND input_fingerprint = $3
             AND (reusable_until IS NULL OR reusable_until > now())
           ORDER BY created_at DESC
           LIMIT 1"#,
    )
    .bind(company_id)
    .bind(&request.proof_key)
    .bind(&request_fingerprint)
    .fetch_optional(&mut **tx)
    .await?
    {
        return Ok(ClaimOutcome::Reused(proof));
    }

    // 2. Ensure a coordination row exists.
    sqlx::query(
        "INSERT INTO company_validation_keys (company_id, proof_key) VALUES ($1, $2)
         ON CONFLICT (company_id, proof_key) DO NOTHING",
    )
    .bind(company_id)
    .bind(&request.proof_key)
    .execute(&mut **tx)
    .await?;

    // 3. Mark a stale live claim as expired before replacing it.
    sqlx::query(
        "UPDATE company_validation_keys
         SET status = 'expired', updated_at = now()
         WHERE company_id = $1 AND proof_key = $2
           AND status = 'claimed' AND lease_expires_at <= now()",
    )
    .bind(company_id)
    .bind(&request.proof_key)
    .execute(&mut **tx)
    .await?;

    // 4. Fenced claim: only idle/expired keys can be taken; row lock serializes
    //    concurrent claimants so exactly one wins the generation bump.
    let claim_generation: Option<i64> = sqlx::query_scalar(
        r#"UPDATE company_validation_keys
           SET status = 'claimed', claimed_by = $3,
               claim_generation = claim_generation + 1,
               lease_expires_at = now() + make_interval(secs => $4::double precision),
               heartbeat_at = now(), cancel_requested_at = NULL, updated_at = now()
           WHERE company_id = $1 AND proof_key = $2 AND status IN ('idle', 'expired')
           RETURNING claim_generation"#,
    )
    .bind(company_id)
    .bind(&request.proof_key)
    .bind(&request.claimant)
    .bind(lease_seconds as f64)
    .fetch_optional(&mut **tx)
    .await?;

    let Some(generation) = claim_generation else {
        // Someone else holds it — report the current holder.
        let holder = sqlx::query_as::<_, ValidationKeyRow>(
            "SELECT company_id, proof_key, status, claimed_by, claim_generation, lease_expires_at
             FROM company_validation_keys WHERE company_id = $1 AND proof_key = $2",
        )
        .bind(company_id)
        .bind(&request.proof_key)
        .fetch_one(&mut **tx)
        .await?;
        return Ok(ClaimOutcome::Busy(holder));
    };

    // 5. Record the attempt bound to this generation.
    let attempt = sqlx::query_as::<_, ValidationAttempt>(
        r#"INSERT INTO company_validation_attempts
           (company_id, proof_key, task_id, run_id, region_id, claim_generation, canonical_request, state)
           VALUES ($1, $2, $3, $4, $5, $6, $7, 'running')
           RETURNING id, company_id, proof_key, claim_generation, state"#,
    )
    .bind(company_id)
    .bind(&request.proof_key)
    .bind(request.task_id)
    .bind(request.run_id)
    .bind(&request.region_id)
    .bind(generation)
    .bind(SqlxJson(canonical_request))
    .fetch_one(&mut **tx)
    .await?;

    insert_validation_receipt_tx(
        tx,
        company_id,
        &request.claimant,
        "validation.claim.acquired",
        &request.proof_key,
        json!({
            "attempt_id": attempt.id,
            "claim_generation": generation,
            "input_fingerprint": request_fingerprint,
        }),
    )
    .await?;

    Ok(ClaimOutcome::Acquired(attempt))
}

/// Extend a held claim's lease. Fails for wrong owners or stale generations.
pub async fn heartbeat_validation_claim_tx(
    pool: &PgPool,
    company_id: Uuid,
    proof_key: &str,
    claimant: &str,
    claim_generation: i64,
    lease_seconds: i64,
) -> Result<(), ValidationClaimError> {
    let mut tx = pool.begin().await?;
    heartbeat_validation_claim_in_tx(
        &mut tx,
        company_id,
        proof_key,
        claimant,
        claim_generation,
        lease_seconds,
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

/// Core of [`heartbeat_validation_claim_tx`] on a caller-owned transaction.
pub(crate) async fn heartbeat_validation_claim_in_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    proof_key: &str,
    claimant: &str,
    claim_generation: i64,
    lease_seconds: i64,
) -> Result<(), ValidationClaimError> {
    let lease_seconds = lease_seconds.max(1);
    let updated = sqlx::query(
        r#"UPDATE company_validation_keys
           SET lease_expires_at = now() + make_interval(secs => $5::double precision),
               heartbeat_at = now(), updated_at = now()
           WHERE company_id = $1 AND proof_key = $2 AND status = 'claimed'
             AND claimed_by = $3 AND claim_generation = $4"#,
    )
    .bind(company_id)
    .bind(proof_key)
    .bind(claimant)
    .bind(claim_generation)
    .bind(lease_seconds as f64)
    .execute(&mut **tx)
    .await?;
    if updated.rows_affected() == 1 {
        Ok(())
    } else {
        Err(ValidationClaimError::StaleOrUnowned)
    }
}

/// Complete a claim: mark the attempt passed, publish reusable proof, release
/// the key — all fenced on the captured generation, all in one transaction.
pub async fn complete_validation_claim_tx(
    pool: &PgPool,
    company_id: Uuid,
    proof_key: &str,
    claimant: &str,
    claim_generation: i64,
    attempt_id: Uuid,
    input_fingerprint: &str,
    proof: &ValidationProofInput,
) -> Result<ValidationProof, ValidationClaimError> {
    let mut tx = pool.begin().await?;
    let published = complete_validation_claim_in_tx(
        &mut tx,
        company_id,
        proof_key,
        claimant,
        claim_generation,
        attempt_id,
        input_fingerprint,
        proof,
    )
    .await?;
    tx.commit().await?;
    Ok(published)
}

/// Core of [`complete_validation_claim_tx`] on a caller-owned transaction.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn complete_validation_claim_in_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    proof_key: &str,
    claimant: &str,
    claim_generation: i64,
    attempt_id: Uuid,
    input_fingerprint: &str,
    proof: &ValidationProofInput,
) -> Result<ValidationProof, ValidationClaimError> {
    // Re-fence and release the key. A stale worker cannot pass this gate.
    let released = sqlx::query(
        r#"UPDATE company_validation_keys
           SET status = 'idle', claimed_by = NULL, lease_expires_at = NULL,
               cancel_requested_at = NULL, updated_at = now()
           WHERE company_id = $1 AND proof_key = $2 AND status = 'claimed'
             AND claimed_by = $3 AND claim_generation = $4"#,
    )
    .bind(company_id)
    .bind(proof_key)
    .bind(claimant)
    .bind(claim_generation)
    .execute(&mut **tx)
    .await?;
    if released.rows_affected() != 1 {
        return Err(ValidationClaimError::StaleOrUnowned);
    }

    // Transition the attempt to passed, fenced on the same generation.
    let attempt_updated = sqlx::query(
        r#"UPDATE company_validation_attempts
           SET state = 'passed', exit_code = 0, finished_at = now()
           WHERE id = $1 AND company_id = $2 AND proof_key = $3
             AND claim_generation = $4 AND state = 'running'"#,
    )
    .bind(attempt_id)
    .bind(company_id)
    .bind(proof_key)
    .bind(claim_generation)
    .execute(&mut **tx)
    .await?;
    if attempt_updated.rows_affected() != 1 {
        return Err(ValidationClaimError::AttemptNotRunning);
    }

    // Publish append-only reusable proof (trigger verifies the passed attempt).
    let published = sqlx::query_as::<_, ValidationProof>(
        r#"INSERT INTO company_validation_proofs
           (company_id, proof_key, attempt_id, outcome, input_fingerprint, command_fingerprint,
            environment_fingerprint, policy_fingerprint, validator_version, output_digest,
            artifacts, reusable, reusable_until)
           VALUES ($1, $2, $3, 'passed', $4, $5, $6, $7, $8, $9, $10, $11, $12)
           RETURNING id, company_id, proof_key, attempt_id, input_fingerprint, output_digest,
                     reusable, reusable_until"#,
    )
    .bind(company_id)
    .bind(proof_key)
    .bind(attempt_id)
    .bind(input_fingerprint)
    .bind(&proof.command_fingerprint)
    .bind(&proof.environment_fingerprint)
    .bind(&proof.policy_fingerprint)
    .bind(&proof.validator_version)
    .bind(&proof.output_digest)
    .bind(SqlxJson(proof.artifacts.clone()))
    .bind(proof.reusable)
    .bind(proof.reusable_until)
    .fetch_one(&mut **tx)
    .await?;

    insert_validation_receipt_tx(
        tx,
        company_id,
        claimant,
        "validation.claim.completed",
        proof_key,
        json!({ "attempt_id": attempt_id, "proof_id": published.id, "reusable": proof.reusable }),
    )
    .await?;

    Ok(published)
}

/// Fail/cancel/timeout a claim: mark the attempt terminal (no proof) and release
/// the key, fenced on the captured generation.
pub async fn fail_validation_claim_tx(
    pool: &PgPool,
    company_id: Uuid,
    proof_key: &str,
    claimant: &str,
    claim_generation: i64,
    attempt_id: Uuid,
    terminal_state: &str,
    failure_class: Option<&str>,
    exit_code: Option<i32>,
) -> Result<(), ValidationClaimError> {
    let mut tx = pool.begin().await?;
    fail_validation_claim_in_tx(
        &mut tx,
        company_id,
        proof_key,
        claimant,
        claim_generation,
        attempt_id,
        terminal_state,
        failure_class,
        exit_code,
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

/// Core of [`fail_validation_claim_tx`] on a caller-owned transaction.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn fail_validation_claim_in_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    proof_key: &str,
    claimant: &str,
    claim_generation: i64,
    attempt_id: Uuid,
    terminal_state: &str,
    failure_class: Option<&str>,
    exit_code: Option<i32>,
) -> Result<(), ValidationClaimError> {
    if !matches!(terminal_state, "failed" | "cancelled" | "timed_out") {
        return Err(ValidationClaimError::InvalidTerminalState(
            terminal_state.to_owned(),
        ));
    }

    let released = sqlx::query(
        r#"UPDATE company_validation_keys
           SET status = 'idle', claimed_by = NULL, lease_expires_at = NULL,
               cancel_requested_at = NULL, updated_at = now()
           WHERE company_id = $1 AND proof_key = $2 AND status = 'claimed'
             AND claimed_by = $3 AND claim_generation = $4"#,
    )
    .bind(company_id)
    .bind(proof_key)
    .bind(claimant)
    .bind(claim_generation)
    .execute(&mut **tx)
    .await?;
    if released.rows_affected() != 1 {
        return Err(ValidationClaimError::StaleOrUnowned);
    }

    let attempt_updated = sqlx::query(
        r#"UPDATE company_validation_attempts
           SET state = $5, failure_class = $6, exit_code = $7, finished_at = now()
           WHERE id = $1 AND company_id = $2 AND proof_key = $3
             AND claim_generation = $4 AND state = 'running'"#,
    )
    .bind(attempt_id)
    .bind(company_id)
    .bind(proof_key)
    .bind(claim_generation)
    .bind(terminal_state)
    .bind(failure_class)
    .bind(exit_code)
    .execute(&mut **tx)
    .await?;
    if attempt_updated.rows_affected() != 1 {
        return Err(ValidationClaimError::AttemptNotRunning);
    }

    insert_validation_receipt_tx(
        tx,
        company_id,
        claimant,
        "validation.claim.failed",
        proof_key,
        json!({ "attempt_id": attempt_id, "terminal_state": terminal_state, "failure_class": failure_class }),
    )
    .await?;

    Ok(())
}

// ── Task 4: governed HTTP surface ───────────────────────────────────────────
//
// Authenticated agents acquire/heartbeat/complete/fail validation claims without
// bypassing policy. Every route resolves a principal token, builds a governance
// context under `company_os:validation`, and denies unscoped bearers when the
// company enforces delegation. Public projections never include environment
// values or secrets.

use crate::console::ConsoleState;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::post;
use axum::{Json, Router};

use super::http_helpers::{db_err, no_db, verify_company};
use super::work_package_governance::{
    delegation_enforced_tx, governance_context_tx, resolve_principal_tx, with_governance,
    SCOPE_VALIDATION,
};

const RECEIPT_VALIDATION_DENIED: &str = "receipt.validation.delegation_denied";

fn claim_error_response(error: ValidationClaimError) -> (StatusCode, Json<Value>) {
    match error {
        ValidationClaimError::Fingerprint(inner) => (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "invalid validation identity", "detail": inner.to_string() })),
        ),
        ValidationClaimError::StaleOrUnowned => (
            StatusCode::CONFLICT,
            Json(json!({ "error": "validation claim is stale or owned by another principal" })),
        ),
        ValidationClaimError::AttemptNotRunning => (
            StatusCode::CONFLICT,
            Json(
                json!({ "error": "validation attempt is not running under this claim generation" }),
            ),
        ),
        ValidationClaimError::InvalidTerminalState(value) => (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "invalid terminal_state", "terminal_state": value })),
        ),
        ValidationClaimError::Db(inner) => db_err("validation_broker.claim", inner),
    }
}

/// Resolve the principal + governance context and enforce delegation for the
/// validation scope. Returns the effective actor and the governance context.
/// Transaction-owned admission for the validation-claim family
/// (hsm-self-resolving-principal-admission-zwzy): takes the canonical
/// authority lock FIRST, then re-performs on this same transaction the
/// properties the central guard used to hold its connection for — in-tx
/// principal resolution, governance context, delegation enforcement. Takes
/// the transaction BY VALUE because a denial writes a receipt that must
/// COMMIT before the 403; on success the caller receives the transaction
/// back and runs its claim DML on it. The mutation-auth inventory verifies
/// this body via REVALIDATION_EQUIVALENTS rather than trusting the name.
async fn authorize_validation_tx<'a>(
    mut tx: Transaction<'a, Postgres>,
    company_id: Uuid,
    headers: &HeaderMap,
    claimed_actor: Option<&str>,
) -> Result<(Transaction<'a, Postgres>, String, Value), (StatusCode, Json<Value>)> {
    super::http_api::lock_mutation_authority_tx(&mut tx, company_id, SCOPE_VALIDATION).await?;
    let (actor, auth) = resolve_principal_tx(
        &mut tx,
        company_id,
        headers,
        claimed_actor.unwrap_or(""),
        "operator",
    )
    .await?;
    let governance =
        governance_context_tx(&mut tx, company_id, &actor, SCOPE_VALIDATION, auth.as_ref())
            .await
            .map_err(|e| db_err("validation_broker.authorize.governance", e))?;
    let enforced = delegation_enforced_tx(&mut tx, company_id)
        .await
        .map_err(|e| db_err("validation_broker.authorize.enforcement", e))?;
    let unscoped = governance
        .get("delegation")
        .and_then(|d| d.get("mode"))
        .and_then(Value::as_str)
        == Some("unscoped_bearer");
    if enforced && unscoped {
        sqlx::query(
            r#"INSERT INTO governance_events
               (company_id, actor, action, subject_type, subject_id, payload, origin)
               VALUES ($1, $2, $3, 'validation_scope', $4, $5, 'system')"#,
        )
        .bind(company_id)
        .bind(&actor)
        .bind(RECEIPT_VALIDATION_DENIED)
        .bind(SCOPE_VALIDATION)
        .bind(SqlxJson(with_governance(
            json!({ "reason": "delegation enforcement active and no delegation covers this actor/scope" }),
            &governance,
        )))
        .execute(&mut *tx)
        .await
        .map_err(|e| db_err("validation_broker.authorize.denial", e))?;
        tx.commit()
            .await
            .map_err(|e| db_err("validation_broker.authorize.denial.commit", e))?;
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({
                "error": "delegation required",
                "detail": "this company enforces scoped delegation; grant `company_os:validation` to this actor",
                "denial_receipt": RECEIPT_VALIDATION_DENIED,
            })),
        ));
    }
    Ok((tx, actor, governance))
}

/// Pool-facing admission for read routes (the GET claim listing): same
/// checks as `authorize_validation_tx`, committed immediately since no
/// mutation follows on the transaction.
async fn authorize_validation(
    pool: &PgPool,
    company_id: Uuid,
    headers: &HeaderMap,
    claimed_actor: Option<&str>,
) -> Result<(String, Value), (StatusCode, Json<Value>)> {
    let tx = pool
        .begin()
        .await
        .map_err(|e| db_err("validation_broker.authorize.begin", e))?;
    let (tx, actor, governance) =
        authorize_validation_tx(tx, company_id, headers, claimed_actor).await?;
    tx.commit()
        .await
        .map_err(|e| db_err("validation_broker.authorize.commit", e))?;
    Ok((actor, governance))
}

#[derive(Deserialize)]
struct AcquireClaimBody {
    proof_key: String,
    identity: ValidationRequestIdentity,
    #[serde(default)]
    task_id: Option<Uuid>,
    #[serde(default)]
    run_id: Option<Uuid>,
    #[serde(default)]
    region_id: Option<String>,
    #[serde(default)]
    lease_seconds: Option<i64>,
    #[serde(default)]
    actor: Option<String>,
}

async fn acquire_claim_route(
    State(state): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<AcquireClaimBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(ref pool) = state.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let tx = pool
        .begin()
        .await
        .map_err(|e| db_err("validation_broker.acquire.begin", e))?;
    let (mut tx, actor, governance) =
        authorize_validation_tx(tx, company_id, &headers, body.actor.as_deref()).await?;

    let request = ValidationClaimRequest {
        proof_key: body.proof_key,
        claimant: actor,
        identity: body.identity,
        task_id: body.task_id,
        run_id: body.run_id,
        region_id: body.region_id,
        lease_seconds: body.lease_seconds.unwrap_or(300),
    };
    let outcome = acquire_validation_claim_in_tx(&mut tx, company_id, &request)
        .await
        .map_err(claim_error_response)?;
    tx.commit()
        .await
        .map_err(|e| db_err("validation_broker.acquire.commit", e))?;
    match outcome {
        ClaimOutcome::Acquired(attempt) => Ok((
            StatusCode::CREATED,
            Json(json!({ "outcome": "acquired", "attempt": attempt, "governance": governance })),
        )),
        ClaimOutcome::Reused(proof) => Ok((
            StatusCode::OK,
            Json(json!({ "outcome": "reused", "proof": proof, "governance": governance })),
        )),
        ClaimOutcome::Busy(key) => Ok((
            StatusCode::CONFLICT,
            Json(json!({ "outcome": "busy", "key": key, "governance": governance })),
        )),
    }
}

#[derive(Deserialize)]
struct HeartbeatBody {
    proof_key: String,
    claim_generation: i64,
    #[serde(default)]
    lease_seconds: Option<i64>,
    #[serde(default)]
    actor: Option<String>,
}

async fn heartbeat_claim_route(
    State(state): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<HeartbeatBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(ref pool) = state.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let tx = pool
        .begin()
        .await
        .map_err(|e| db_err("validation_broker.heartbeat.begin", e))?;
    let (mut tx, actor, governance) =
        authorize_validation_tx(tx, company_id, &headers, body.actor.as_deref()).await?;
    heartbeat_validation_claim_in_tx(
        &mut tx,
        company_id,
        &body.proof_key,
        &actor,
        body.claim_generation,
        body.lease_seconds.unwrap_or(300),
    )
    .await
    .map_err(claim_error_response)?;
    tx.commit()
        .await
        .map_err(|e| db_err("validation_broker.heartbeat.commit", e))?;
    Ok((
        StatusCode::OK,
        Json(json!({ "outcome": "heartbeat", "governance": governance })),
    ))
}

#[derive(Deserialize)]
struct CompleteBody {
    proof_key: String,
    claim_generation: i64,
    attempt_id: Uuid,
    input_fingerprint: String,
    command_fingerprint: String,
    environment_fingerprint: String,
    policy_fingerprint: String,
    validator_version: String,
    output_digest: String,
    artifacts: Value,
    #[serde(default = "default_true")]
    reusable: bool,
    #[serde(default)]
    reusable_until: Option<DateTime<Utc>>,
    #[serde(default)]
    actor: Option<String>,
}

fn default_true() -> bool {
    true
}

async fn complete_claim_route(
    State(state): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<CompleteBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(ref pool) = state.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let tx = pool
        .begin()
        .await
        .map_err(|e| db_err("validation_broker.complete.begin", e))?;
    let (mut tx, actor, governance) =
        authorize_validation_tx(tx, company_id, &headers, body.actor.as_deref()).await?;
    let proof_input = ValidationProofInput {
        command_fingerprint: body.command_fingerprint,
        environment_fingerprint: body.environment_fingerprint,
        policy_fingerprint: body.policy_fingerprint,
        validator_version: body.validator_version,
        output_digest: body.output_digest,
        artifacts: body.artifacts,
        reusable: body.reusable,
        reusable_until: body.reusable_until,
    };
    let proof = complete_validation_claim_in_tx(
        &mut tx,
        company_id,
        &body.proof_key,
        &actor,
        body.claim_generation,
        body.attempt_id,
        &body.input_fingerprint,
        &proof_input,
    )
    .await
    .map_err(claim_error_response)?;
    tx.commit()
        .await
        .map_err(|e| db_err("validation_broker.complete.commit", e))?;
    Ok((
        StatusCode::OK,
        Json(json!({ "outcome": "completed", "proof": proof, "governance": governance })),
    ))
}

#[derive(Deserialize)]
struct FailBody {
    proof_key: String,
    claim_generation: i64,
    attempt_id: Uuid,
    terminal_state: String,
    #[serde(default)]
    failure_class: Option<String>,
    #[serde(default)]
    exit_code: Option<i32>,
    #[serde(default)]
    actor: Option<String>,
}

async fn fail_claim_route(
    State(state): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<FailBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(ref pool) = state.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let tx = pool
        .begin()
        .await
        .map_err(|e| db_err("validation_broker.fail.begin", e))?;
    let (mut tx, actor, governance) =
        authorize_validation_tx(tx, company_id, &headers, body.actor.as_deref()).await?;
    fail_validation_claim_in_tx(
        &mut tx,
        company_id,
        &body.proof_key,
        &actor,
        body.claim_generation,
        body.attempt_id,
        &body.terminal_state,
        body.failure_class.as_deref(),
        body.exit_code,
    )
    .await
    .map_err(claim_error_response)?;
    tx.commit()
        .await
        .map_err(|e| db_err("validation_broker.fail.commit", e))?;
    Ok((
        StatusCode::OK,
        Json(
            json!({ "outcome": "failed", "terminal_state": body.terminal_state, "governance": governance }),
        ),
    ))
}

async fn list_claims_route(
    State(state): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = state.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let (_actor, governance) = authorize_validation(pool, company_id, &headers, None).await?;
    let keys = sqlx::query_as::<_, ValidationKeyRow>(
        "SELECT company_id, proof_key, status, claimed_by, claim_generation, lease_expires_at
         FROM company_validation_keys WHERE company_id = $1 ORDER BY updated_at DESC LIMIT 200",
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(|e| db_err("validation_broker.list", e))?;
    Ok(Json(
        json!({ "claims": keys, "count": keys.len(), "governance": governance }),
    ))
}

/// Router for the governed validation-broker surface.
pub fn router() -> Router<ConsoleState> {
    let base = "/api/company/companies/:company_id/validation/claims";
    Router::new()
        .route(base, post(acquire_claim_route).get(list_claims_route))
        .route(&format!("{base}/heartbeat"), post(heartbeat_claim_route))
        .route(&format!("{base}/complete"), post(complete_claim_route))
        .route(&format!("{base}/fail"), post(fail_claim_route))
}

#[cfg(test)]
mod tests {
    use super::{
        validation_request_fingerprint, ValidationFingerprintError, ValidationRequestIdentity,
    };
    use sha2::{Digest, Sha256};
    use std::collections::BTreeMap;

    fn identity() -> ValidationRequestIdentity {
        ValidationRequestIdentity {
            schema_version: "validation-request/v1".to_string(),
            validation_kind: "rust-test".to_string(),
            argv: vec!["cargo".to_string(), "test".to_string(), "--lib".to_string()],
            command_class: "test".to_string(),
            cwd: "/workspace/hsm".to_string(),
            git_head: "0123456789abcdef".to_string(),
            workspace_fingerprint: "workspace-sha256".to_string(),
            dependency_fingerprint: "dependencies-sha256".to_string(),
            toolchain_fingerprint: "toolchain-sha256".to_string(),
            feature_flags: vec!["postgres".to_string(), "runtime".to_string()],
            environment: BTreeMap::from([
                ("CARGO_INCREMENTAL".to_string(), "0".to_string()),
                ("RUST_BACKTRACE".to_string(), "1".to_string()),
            ]),
            policy_fingerprint: "policy-sha256".to_string(),
            validator_version: "validator/v1".to_string(),
            external_snapshot_fingerprints: BTreeMap::from([
                ("schema-registry".to_string(), "registry-sha256".to_string()),
                ("tool-catalog".to_string(), "catalog-sha256".to_string()),
            ]),
            artifact_schema: Some("test-report/v1".to_string()),
            artifact_hash: Some("artifact-sha256".to_string()),
        }
    }

    #[test]
    fn validation_request_fingerprint_normalizes_only_maps_and_feature_flags() {
        let mut first = identity();
        first.feature_flags = vec![
            " runtime ".to_string(),
            "postgres".to_string(),
            "runtime".to_string(),
        ];
        first.environment = [
            ("RUST_BACKTRACE".to_string(), "1".to_string()),
            ("CARGO_INCREMENTAL".to_string(), "0".to_string()),
        ]
        .into_iter()
        .collect();
        first.external_snapshot_fingerprints = [
            ("tool-catalog".to_string(), "catalog-sha256".to_string()),
            ("schema-registry".to_string(), "registry-sha256".to_string()),
        ]
        .into_iter()
        .collect();

        let second = identity();

        assert_eq!(
            validation_request_fingerprint(&first).unwrap(),
            validation_request_fingerprint(&second).unwrap()
        );
    }

    #[test]
    fn validation_request_fingerprint_changes_for_every_identity_field() {
        let baseline = identity();
        let baseline_fingerprint = validation_request_fingerprint(&baseline).unwrap();

        let mut changed_identities = Vec::new();

        let mut changed = baseline.clone();
        changed.schema_version = "validation-request/v2".to_string();
        changed_identities.push(changed);

        let mut changed = baseline.clone();
        changed.validation_kind = "rust-check".to_string();
        changed_identities.push(changed);

        let mut changed = baseline.clone();
        changed.argv.push("--nocapture".to_string());
        changed_identities.push(changed);

        let mut changed = baseline.clone();
        changed.command_class = "lint".to_string();
        changed_identities.push(changed);

        let mut changed = baseline.clone();
        changed.cwd = "/workspace/other".to_string();
        changed_identities.push(changed);

        let mut changed = baseline.clone();
        changed.git_head = "fedcba9876543210".to_string();
        changed_identities.push(changed);

        let mut changed = baseline.clone();
        changed.workspace_fingerprint = "different-workspace".to_string();
        changed_identities.push(changed);

        let mut changed = baseline.clone();
        changed.dependency_fingerprint = "different-dependencies".to_string();
        changed_identities.push(changed);

        let mut changed = baseline.clone();
        changed.toolchain_fingerprint = "different-toolchain".to_string();
        changed_identities.push(changed);

        let mut changed = baseline.clone();
        changed.feature_flags.push("new-feature".to_string());
        changed_identities.push(changed);

        let mut changed = baseline.clone();
        changed
            .environment
            .insert("RUST_BACKTRACE".to_string(), "full".to_string());
        changed_identities.push(changed);

        let mut changed = baseline.clone();
        changed.policy_fingerprint = "different-policy".to_string();
        changed_identities.push(changed);

        let mut changed = baseline.clone();
        changed.validator_version = "validator/v2".to_string();
        changed_identities.push(changed);

        let mut changed = baseline.clone();
        changed
            .external_snapshot_fingerprints
            .insert("tool-catalog".to_string(), "different-catalog".to_string());
        changed_identities.push(changed);

        let mut changed = baseline.clone();
        changed.artifact_schema = Some("test-report/v2".to_string());
        changed_identities.push(changed);

        let mut changed = baseline.clone();
        changed.artifact_hash = Some("different-artifact".to_string());
        changed_identities.push(changed);

        let mut changed = baseline;
        changed.artifact_schema = None;
        changed.artifact_hash = None;
        changed_identities.push(changed);

        for changed in changed_identities {
            assert_ne!(
                baseline_fingerprint,
                validation_request_fingerprint(&changed).unwrap()
            );
        }
    }

    #[test]
    fn validation_request_fingerprint_preserves_argv_order_and_value_bytes() {
        let baseline = identity();
        let baseline_fingerprint = validation_request_fingerprint(&baseline).unwrap();

        let mut reordered = baseline.clone();
        reordered.argv.swap(1, 2);
        assert_ne!(
            baseline_fingerprint,
            validation_request_fingerprint(&reordered).unwrap()
        );

        let mut changed_value = baseline;
        changed_value.argv[1] = " test ".to_string();
        assert_ne!(
            baseline_fingerprint,
            validation_request_fingerprint(&changed_value).unwrap()
        );
    }

    #[test]
    fn validation_request_fingerprint_rejects_incomplete_required_identity() {
        let required_string_fields: &[(
            &'static str,
            fn(&mut ValidationRequestIdentity) -> &mut String,
        )] = &[
            ("schema_version", |request| &mut request.schema_version),
            ("validation_kind", |request| &mut request.validation_kind),
            ("command_class", |request| &mut request.command_class),
            ("cwd", |request| &mut request.cwd),
            ("git_head", |request| &mut request.git_head),
            ("workspace_fingerprint", |request| {
                &mut request.workspace_fingerprint
            }),
            ("dependency_fingerprint", |request| {
                &mut request.dependency_fingerprint
            }),
            ("toolchain_fingerprint", |request| {
                &mut request.toolchain_fingerprint
            }),
            ("policy_fingerprint", |request| {
                &mut request.policy_fingerprint
            }),
            ("validator_version", |request| {
                &mut request.validator_version
            }),
        ];

        for (expected_field, clear_field) in required_string_fields {
            let mut incomplete = identity();
            *clear_field(&mut incomplete) = "   ".to_string();
            assert!(matches!(
                validation_request_fingerprint(&incomplete),
                Err(ValidationFingerprintError::MissingIdentityField(field))
                    if field == *expected_field
            ));
        }

        let mut missing_argv = identity();
        missing_argv.argv.clear();
        assert!(matches!(
            validation_request_fingerprint(&missing_argv),
            Err(ValidationFingerprintError::MissingIdentityField("argv"))
        ));

        let mut blank_argv_item = identity();
        blank_argv_item.argv[1] = " \t".to_string();
        assert!(matches!(
            validation_request_fingerprint(&blank_argv_item),
            Err(ValidationFingerprintError::MissingIdentityField(
                "argv item"
            ))
        ));

        let mut blank_flag = identity();
        blank_flag.feature_flags.push("  ".to_string());
        assert!(matches!(
            validation_request_fingerprint(&blank_flag),
            Err(ValidationFingerprintError::BlankFeatureFlag)
        ));

        let mut blank_environment_key = identity();
        blank_environment_key
            .environment
            .insert(" ".to_string(), "value".to_string());
        assert!(matches!(
            validation_request_fingerprint(&blank_environment_key),
            Err(ValidationFingerprintError::BlankMapKey("environment"))
        ));

        let mut blank_environment_value = identity();
        blank_environment_value
            .environment
            .insert("MEANINGFUL_EMPTY".to_string(), String::new());
        assert!(validation_request_fingerprint(&blank_environment_value).is_ok());

        let mut blank_external_snapshot_key = identity();
        blank_external_snapshot_key
            .external_snapshot_fingerprints
            .insert("\t".to_string(), "snapshot".to_string());
        assert!(matches!(
            validation_request_fingerprint(&blank_external_snapshot_key),
            Err(ValidationFingerprintError::BlankMapKey(
                "external_snapshot_fingerprints"
            ))
        ));
    }

    #[test]
    fn validation_request_fingerprint_rejects_blank_external_snapshot_values() {
        for blank in ["", " \t"] {
            let mut request = identity();
            request
                .external_snapshot_fingerprints
                .insert("tool-catalog".to_string(), blank.to_string());

            assert!(matches!(
                validation_request_fingerprint(&request),
                Err(ValidationFingerprintError::BlankMapValue(
                    "external_snapshot_fingerprints"
                ))
            ));
        }
    }

    #[test]
    fn validation_request_fingerprint_validates_artifact_identity_pair() {
        for blank in ["", " \t"] {
            let mut blank_schema = identity();
            blank_schema.artifact_schema = Some(blank.to_string());
            assert!(matches!(
                validation_request_fingerprint(&blank_schema),
                Err(ValidationFingerprintError::MissingIdentityField(
                    "artifact_schema"
                ))
            ));

            let mut blank_hash = identity();
            blank_hash.artifact_hash = Some(blank.to_string());
            assert!(matches!(
                validation_request_fingerprint(&blank_hash),
                Err(ValidationFingerprintError::MissingIdentityField(
                    "artifact_hash"
                ))
            ));
        }

        let mut schema_only = identity();
        schema_only.artifact_hash = None;
        assert!(matches!(
            validation_request_fingerprint(&schema_only),
            Err(ValidationFingerprintError::IncompleteArtifactIdentity)
        ));

        let mut hash_only = identity();
        hash_only.artifact_schema = None;
        assert!(matches!(
            validation_request_fingerprint(&hash_only),
            Err(ValidationFingerprintError::IncompleteArtifactIdentity)
        ));

        let mut no_artifact = identity();
        no_artifact.artifact_schema = None;
        no_artifact.artifact_hash = None;
        assert!(validation_request_fingerprint(&no_artifact).is_ok());
    }

    #[test]
    fn validation_request_fingerprint_matches_canonical_json_golden_digest() {
        const CANONICAL_JSON_FIXTURE: &str = r#"{"schema_version":"validation-request/v1","validation_kind":"rust-test","argv":["cargo","test","--lib"],"command_class":"test","cwd":"/workspace/hsm","git_head":"0123456789abcdef","workspace_fingerprint":"workspace-sha256","dependency_fingerprint":"dependencies-sha256","toolchain_fingerprint":"toolchain-sha256","feature_flags":["postgres","runtime"],"environment":{"CARGO_INCREMENTAL":"0","RUST_BACKTRACE":"1"},"policy_fingerprint":"policy-sha256","validator_version":"validator/v1","external_snapshot_fingerprints":{"schema-registry":"registry-sha256","tool-catalog":"catalog-sha256"},"artifact_schema":"test-report/v1","artifact_hash":"artifact-sha256"}"#;
        const EXPECTED_DIGEST: &str =
            "31405f77e1e63aa5a45af7bd87847e6f7b9186ca63f456326c1f573399427cc8";

        assert_eq!(
            format!("{:x}", Sha256::digest(CANONICAL_JSON_FIXTURE.as_bytes())),
            EXPECTED_DIGEST
        );
        assert_eq!(
            validation_request_fingerprint(&identity()).unwrap(),
            EXPECTED_DIGEST
        );
    }

    #[test]
    fn validation_request_fingerprint_is_lowercase_sha256() {
        let fingerprint = validation_request_fingerprint(&identity()).unwrap();

        assert_eq!(fingerprint.len(), 64);
        assert!(fingerprint
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)));
    }
}

#[cfg(test)]
mod schema_tests {
    //! Task 2 — schema-level invariants of the validation broker storage.
    //! These run against a fresh migrated PostgreSQL database provisioned by
    //! `#[sqlx::test]` (needs `DATABASE_URL`).
    use serde_json::json;
    use sqlx::types::Json as SqlxJson;
    use sqlx::PgPool;
    use uuid::Uuid;

    async fn seed_company(pool: &PgPool, slug: &str) -> Uuid {
        sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ($1, $2) RETURNING id",
        )
        .bind(slug)
        .bind(slug)
        .fetch_one(pool)
        .await
        .expect("seed company")
    }

    async fn seed_task(pool: &PgPool, company_id: Uuid) -> Uuid {
        sqlx::query_scalar::<_, Uuid>(
            r#"INSERT INTO tasks (company_id, title, display_number)
               VALUES ($1, 'validation task',
                       (SELECT COALESCE(MAX(display_number), 0) + 1 FROM tasks WHERE company_id = $1))
               RETURNING id"#,
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .expect("seed task")
    }

    async fn seed_key(pool: &PgPool, company_id: Uuid, proof_key: &str) {
        sqlx::query("INSERT INTO company_validation_keys (company_id, proof_key) VALUES ($1, $2)")
            .bind(company_id)
            .bind(proof_key)
            .execute(pool)
            .await
            .expect("seed key");
    }

    async fn insert_attempt(
        pool: &PgPool,
        company_id: Uuid,
        proof_key: &str,
        task_id: Option<Uuid>,
        state: &str,
    ) -> Result<Uuid, sqlx::Error> {
        sqlx::query_scalar::<_, Uuid>(
            r#"INSERT INTO company_validation_attempts
               (company_id, proof_key, task_id, claim_generation, canonical_request, state)
               VALUES ($1, $2, $3, 1, $4, $5) RETURNING id"#,
        )
        .bind(company_id)
        .bind(proof_key)
        .bind(task_id)
        .bind(SqlxJson(json!({"argv": ["cargo", "test"]})))
        .bind(state)
        .fetch_one(pool)
        .await
    }

    async fn insert_proof(
        pool: &PgPool,
        company_id: Uuid,
        proof_key: &str,
        attempt_id: Uuid,
        artifacts: serde_json::Value,
    ) -> Result<Uuid, sqlx::Error> {
        sqlx::query_scalar::<_, Uuid>(
            r#"INSERT INTO company_validation_proofs
               (company_id, proof_key, attempt_id, outcome, input_fingerprint,
                command_fingerprint, environment_fingerprint, policy_fingerprint,
                validator_version, output_digest, artifacts)
               VALUES ($1, $2, $3, 'passed', 'in', 'cmd', 'env', 'pol', 'v1', 'digest', $4)
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(proof_key)
        .bind(attempt_id)
        .bind(SqlxJson(artifacts))
        .fetch_one(pool)
        .await
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn coordination_key_is_unique_per_company_and_proof_key(pool: PgPool) {
        let company = seed_company(&pool, "vb-unique").await;
        seed_key(&pool, company, "cargo-test").await;
        let duplicate = sqlx::query(
            "INSERT INTO company_validation_keys (company_id, proof_key) VALUES ($1, $2)",
        )
        .bind(company)
        .bind("cargo-test")
        .execute(&pool)
        .await;
        assert!(
            duplicate.is_err(),
            "second coordination row for the same (company, proof_key) must be rejected"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn attempt_cannot_attach_a_task_from_another_company(pool: PgPool) {
        let company_a = seed_company(&pool, "vb-tenant-a").await;
        let company_b = seed_company(&pool, "vb-tenant-b").await;
        let foreign_task = seed_task(&pool, company_b).await;
        seed_key(&pool, company_a, "cargo-test").await;

        // Attaching company B's task to a company A attempt must violate the
        // composite tenant FK.
        let attach = insert_attempt(
            &pool,
            company_a,
            "cargo-test",
            Some(foreign_task),
            "running",
        )
        .await;
        assert!(
            attach.is_err(),
            "a task from another company must not be attachable to an attempt"
        );

        // Sanity: a same-company task attaches fine.
        let own_task = seed_task(&pool, company_a).await;
        insert_attempt(&pool, company_a, "cargo-test", Some(own_task), "running")
            .await
            .expect("same-company task attaches");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn proof_requires_a_passed_attempt(pool: PgPool) {
        let company = seed_company(&pool, "vb-passed").await;
        seed_key(&pool, company, "cargo-test").await;
        let running = insert_attempt(&pool, company, "cargo-test", None, "running")
            .await
            .expect("attempt");
        let too_early = insert_proof(
            &pool,
            company,
            "cargo-test",
            running,
            json!(["report.json"]),
        )
        .await;
        assert!(
            too_early.is_err(),
            "proof must be refused while the attempt has not passed"
        );

        let passed = insert_attempt(&pool, company, "cargo-test", None, "passed")
            .await
            .expect("attempt");
        insert_proof(&pool, company, "cargo-test", passed, json!(["report.json"]))
            .await
            .expect("proof from a passed attempt is accepted");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn reusable_proof_requires_non_empty_artifacts(pool: PgPool) {
        let company = seed_company(&pool, "vb-artifacts").await;
        seed_key(&pool, company, "cargo-test").await;
        let passed = insert_attempt(&pool, company, "cargo-test", None, "passed")
            .await
            .expect("attempt");
        let empty = insert_proof(&pool, company, "cargo-test", passed, json!([])).await;
        assert!(empty.is_err(), "empty artifact evidence must be rejected");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn proofs_are_append_only(pool: PgPool) {
        let company = seed_company(&pool, "vb-append-only").await;
        seed_key(&pool, company, "cargo-test").await;
        let passed = insert_attempt(&pool, company, "cargo-test", None, "passed")
            .await
            .expect("attempt");
        let proof = insert_proof(&pool, company, "cargo-test", passed, json!(["report.json"]))
            .await
            .expect("proof");

        let update =
            sqlx::query("UPDATE company_validation_proofs SET reusable = FALSE WHERE id = $1")
                .bind(proof)
                .execute(&pool)
                .await;
        assert!(update.is_err(), "updating a proof must be refused");

        let delete = sqlx::query("DELETE FROM company_validation_proofs WHERE id = $1")
            .bind(proof)
            .execute(&pool)
            .await;
        assert!(delete.is_err(), "deleting a proof must be refused");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn proof_outcome_must_be_passed(pool: PgPool) {
        let company = seed_company(&pool, "vb-outcome").await;
        seed_key(&pool, company, "cargo-test").await;
        let passed = insert_attempt(&pool, company, "cargo-test", None, "passed")
            .await
            .expect("attempt");
        let bad_outcome = sqlx::query(
            r#"INSERT INTO company_validation_proofs
               (company_id, proof_key, attempt_id, outcome, input_fingerprint,
                command_fingerprint, environment_fingerprint, policy_fingerprint,
                validator_version, output_digest, artifacts)
               VALUES ($1, 'cargo-test', $2, 'failed', 'in', 'cmd', 'env', 'pol', 'v1', 'digest', $3)"#,
        )
        .bind(company)
        .bind(passed)
        .bind(SqlxJson(json!(["report.json"])))
        .execute(&pool)
        .await;
        assert!(
            bad_outcome.is_err(),
            "a non-passed proof outcome must be rejected"
        );
    }

    // ── Task 3: atomic coordination operations ──────────────────────────
    use super::{
        acquire_validation_claim_tx, complete_validation_claim_tx, fail_validation_claim_tx,
        heartbeat_validation_claim_tx, validation_request_fingerprint, ClaimOutcome,
        ValidationClaimError, ValidationClaimRequest, ValidationProofInput,
        ValidationRequestIdentity,
    };

    fn identity(proof_key: &str) -> ValidationRequestIdentity {
        ValidationRequestIdentity {
            schema_version: "validation-request/v1".to_string(),
            validation_kind: "rust-test".to_string(),
            argv: vec!["cargo".to_string(), "test".to_string()],
            command_class: "test".to_string(),
            cwd: "/workspace/hsm".to_string(),
            git_head: "0123456789abcdef".to_string(),
            workspace_fingerprint: "workspace".to_string(),
            dependency_fingerprint: "deps".to_string(),
            toolchain_fingerprint: "toolchain".to_string(),
            feature_flags: vec![],
            environment: std::collections::BTreeMap::new(),
            policy_fingerprint: "policy".to_string(),
            validator_version: "validator/v1".to_string(),
            external_snapshot_fingerprints: std::collections::BTreeMap::new(),
            artifact_schema: None,
            artifact_hash: None,
        }
        .with_proof_key_flag(proof_key)
    }

    // Small extension so distinct proof keys yield distinct fingerprints in
    // tests without changing the public identity type.
    trait WithProofKeyFlag {
        fn with_proof_key_flag(self, proof_key: &str) -> Self;
    }
    impl WithProofKeyFlag for ValidationRequestIdentity {
        fn with_proof_key_flag(mut self, proof_key: &str) -> Self {
            self.feature_flags.push(format!("proof:{proof_key}"));
            self
        }
    }

    fn claim_request(proof_key: &str, claimant: &str) -> ValidationClaimRequest {
        ValidationClaimRequest {
            proof_key: proof_key.to_string(),
            claimant: claimant.to_string(),
            identity: identity(proof_key),
            task_id: None,
            run_id: None,
            region_id: None,
            lease_seconds: 300,
        }
    }

    fn proof_input() -> ValidationProofInput {
        ValidationProofInput {
            command_fingerprint: "cmd".to_string(),
            environment_fingerprint: "env".to_string(),
            policy_fingerprint: "policy".to_string(),
            validator_version: "validator/v1".to_string(),
            output_digest: "digest".to_string(),
            artifacts: json!(["report.json"]),
            reusable: true,
            reusable_until: None,
        }
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn acquire_then_busy_then_complete_then_reuse(pool: PgPool) {
        let company = seed_company(&pool, "vb-lifecycle").await;
        let request = claim_request("cargo-test", "worker-a");
        let fingerprint = validation_request_fingerprint(&request.identity).unwrap();

        // First claimant acquires.
        let attempt = match acquire_validation_claim_tx(&pool, company, &request)
            .await
            .unwrap()
        {
            ClaimOutcome::Acquired(attempt) => attempt,
            other => panic!("expected Acquired, got {other:?}"),
        };
        assert_eq!(attempt.claim_generation, 1);

        // A concurrent equivalent request is Busy while the claim is held.
        let busy =
            acquire_validation_claim_tx(&pool, company, &claim_request("cargo-test", "worker-b"))
                .await
                .unwrap();
        assert!(
            matches!(busy, ClaimOutcome::Busy(_)),
            "second claimant must be Busy"
        );

        // Completing publishes reusable proof and releases the key.
        complete_validation_claim_tx(
            &pool,
            company,
            "cargo-test",
            "worker-a",
            attempt.claim_generation,
            attempt.id,
            &fingerprint,
            &proof_input(),
        )
        .await
        .unwrap();

        // A later exact request reuses the proof instead of re-running.
        let reused =
            acquire_validation_claim_tx(&pool, company, &claim_request("cargo-test", "worker-c"))
                .await
                .unwrap();
        match reused {
            ClaimOutcome::Reused(proof) => assert_eq!(proof.input_fingerprint, fingerprint),
            other => panic!("expected Reused, got {other:?}"),
        }
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn concurrent_acquire_yields_exactly_one_owner(pool: PgPool) {
        let company = seed_company(&pool, "vb-concurrent").await;
        let request_a = claim_request("cargo-test", "worker-a");
        let request_b = claim_request("cargo-test", "worker-b");
        let (left, right) = tokio::join!(
            acquire_validation_claim_tx(&pool, company, &request_a),
            acquire_validation_claim_tx(&pool, company, &request_b),
        );
        let outcomes = [left.unwrap(), right.unwrap()];
        let acquired = outcomes
            .iter()
            .filter(|o| matches!(o, ClaimOutcome::Acquired(_)))
            .count();
        let busy = outcomes
            .iter()
            .filter(|o| matches!(o, ClaimOutcome::Busy(_)))
            .count();
        assert_eq!(acquired, 1, "exactly one claimant may win");
        assert_eq!(busy, 1, "the other must be Busy");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn heartbeat_rejects_wrong_owner_and_stale_generation(pool: PgPool) {
        let company = seed_company(&pool, "vb-heartbeat").await;
        let request = claim_request("cargo-test", "worker-a");
        let attempt = match acquire_validation_claim_tx(&pool, company, &request)
            .await
            .unwrap()
        {
            ClaimOutcome::Acquired(a) => a,
            other => panic!("expected Acquired, got {other:?}"),
        };
        // Correct owner + generation succeeds.
        heartbeat_validation_claim_tx(
            &pool,
            company,
            "cargo-test",
            "worker-a",
            attempt.claim_generation,
            300,
        )
        .await
        .expect("owner heartbeat");
        // Wrong owner is rejected.
        let wrong_owner = heartbeat_validation_claim_tx(
            &pool,
            company,
            "cargo-test",
            "intruder",
            attempt.claim_generation,
            300,
        )
        .await;
        assert!(matches!(
            wrong_owner,
            Err(ValidationClaimError::StaleOrUnowned)
        ));
        // Stale generation is rejected.
        let stale = heartbeat_validation_claim_tx(
            &pool,
            company,
            "cargo-test",
            "worker-a",
            attempt.claim_generation + 1,
            300,
        )
        .await;
        assert!(matches!(stale, Err(ValidationClaimError::StaleOrUnowned)));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn complete_rejects_stale_generation(pool: PgPool) {
        let company = seed_company(&pool, "vb-stale-complete").await;
        let request = claim_request("cargo-test", "worker-a");
        let fingerprint = validation_request_fingerprint(&request.identity).unwrap();
        let attempt = match acquire_validation_claim_tx(&pool, company, &request)
            .await
            .unwrap()
        {
            ClaimOutcome::Acquired(a) => a,
            other => panic!("expected Acquired, got {other:?}"),
        };
        let stale = complete_validation_claim_tx(
            &pool,
            company,
            "cargo-test",
            "worker-a",
            attempt.claim_generation + 5,
            attempt.id,
            &fingerprint,
            &proof_input(),
        )
        .await;
        assert!(matches!(stale, Err(ValidationClaimError::StaleOrUnowned)));
        // No proof should have been published.
        let proofs: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM company_validation_proofs WHERE company_id = $1",
        )
        .bind(company)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(proofs, 0, "a stale completion must not publish proof");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn expired_lease_allows_new_claim_and_marks_expired(pool: PgPool) {
        let company = seed_company(&pool, "vb-expiry").await;
        let first = match acquire_validation_claim_tx(
            &pool,
            company,
            &claim_request("cargo-test", "worker-a"),
        )
        .await
        .unwrap()
        {
            ClaimOutcome::Acquired(a) => a,
            other => panic!("expected Acquired, got {other:?}"),
        };
        assert_eq!(first.claim_generation, 1);
        // Force the lease into the past.
        sqlx::query(
            "UPDATE company_validation_keys SET lease_expires_at = now() - interval '1 hour'
             WHERE company_id = $1 AND proof_key = 'cargo-test'",
        )
        .bind(company)
        .execute(&pool)
        .await
        .unwrap();
        // A new claimant may take the expired claim (new generation).
        let second = match acquire_validation_claim_tx(
            &pool,
            company,
            &claim_request("cargo-test", "worker-b"),
        )
        .await
        .unwrap()
        {
            ClaimOutcome::Acquired(a) => a,
            other => panic!("expected Acquired after expiry, got {other:?}"),
        };
        assert_eq!(
            second.claim_generation, 2,
            "re-claim bumps the generation past expiry"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn fail_releases_key_without_publishing_proof(pool: PgPool) {
        let company = seed_company(&pool, "vb-fail").await;
        let attempt = match acquire_validation_claim_tx(
            &pool,
            company,
            &claim_request("cargo-test", "worker-a"),
        )
        .await
        .unwrap()
        {
            ClaimOutcome::Acquired(a) => a,
            other => panic!("expected Acquired, got {other:?}"),
        };
        fail_validation_claim_tx(
            &pool,
            company,
            "cargo-test",
            "worker-a",
            attempt.claim_generation,
            attempt.id,
            "failed",
            Some("compile_error"),
            Some(101),
        )
        .await
        .expect("fail releases claim");
        // Key is idle again, no proof exists, and a fresh claim can be acquired.
        let proofs: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM company_validation_proofs WHERE company_id = $1",
        )
        .bind(company)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(proofs, 0);
        let reclaim =
            acquire_validation_claim_tx(&pool, company, &claim_request("cargo-test", "worker-b"))
                .await
                .unwrap();
        assert!(
            matches!(reclaim, ClaimOutcome::Acquired(_)),
            "key is claimable after failure"
        );
    }
}

#[cfg(test)]
mod http_tests {
    //! Task 4 — governed HTTP surface semantics: 201/409/200, principal-token
    //! policy, system-origin receipts, and secret-free public projections.
    use super::*;
    use serde_json::json;
    use sqlx::PgPool;
    use std::path::PathBuf;

    async fn seed_company(pool: &PgPool, slug: &str) -> Uuid {
        sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ($1, $2) RETURNING id",
        )
        .bind(slug)
        .bind(slug)
        .fetch_one(pool)
        .await
        .expect("seed company")
    }

    /// tbh.1 fail-closed default: the http routes demand a governed principal.
    async fn governed_worker_headers(pool: &PgPool, company_id: Uuid, name: &str) -> HeaderMap {
        let principal_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,$2,'worker','active') ON CONFLICT(company_id,name) DO UPDATE SET status='active' RETURNING id",
        )
        .bind(company_id)
        .bind(name)
        .fetch_one(pool)
        .await
        .unwrap();
        let grantor_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'delegation-root','owner','active') ON CONFLICT(company_id,name) DO UPDATE SET status='active' RETURNING id",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .unwrap();
        let token = format!("hsmp_vb_{}_{}", name, company_id.simple());
        sqlx::query(
            "INSERT INTO company_principal_tokens(company_id,principal,token_hash,created_by,principal_kind,principal_id) VALUES($1,$2,$3,'test','company_agent',$4) ON CONFLICT (token_hash) DO NOTHING",
        )
        .bind(company_id)
        .bind(name)
        .bind(crate::company_os::work_package_governance::hash_principal_token(&token))
        .bind(principal_id)
        .execute(pool)
        .await
        .unwrap();
        sqlx::query(
            r#"INSERT INTO company_delegations
               (company_id,grantor,grantee,action_scope,expires_at,
                grantor_kind,grantor_id,grantee_kind,grantee_id)
               VALUES ($1,'delegation-root',$2,$3,now()+interval '1 hour',
                       'company_agent',$4,'company_agent',$5)
               ON CONFLICT DO NOTHING"#,
        )
        .bind(company_id)
        .bind(name)
        .bind(crate::company_os::work_package_governance::SCOPE_VALIDATION)
        .bind(grantor_id)
        .bind(principal_id)
        .execute(pool)
        .await
        .unwrap();
        let mut headers = HeaderMap::new();
        headers.insert(
            crate::company_os::work_package_governance::PRINCIPAL_TOKEN_HEADER,
            token.parse().unwrap(),
        );
        headers
    }

    fn state_with(pool: &PgPool) -> ConsoleState {
        ConsoleState::new(
            PathBuf::from("/tmp/hsm-validation-http-test"),
            Some(pool.clone()),
        )
    }

    fn identity_json() -> Value {
        json!({
            "schema_version": "validation-request/v1",
            "validation_kind": "rust-test",
            "argv": ["cargo", "test", "--lib"],
            "command_class": "test",
            "cwd": "/workspace/hsm",
            "git_head": "0123456789abcdef",
            "workspace_fingerprint": "workspace",
            "dependency_fingerprint": "deps",
            "toolchain_fingerprint": "toolchain",
            "feature_flags": [],
            "environment": {},
            "policy_fingerprint": "policy",
            "validator_version": "validator/v1",
            "external_snapshot_fingerprints": {},
            "artifact_schema": null,
            "artifact_hash": null
        })
    }

    fn acquire_body(proof_key: &str) -> AcquireClaimBody {
        serde_json::from_value(json!({
            "proof_key": proof_key,
            "identity": identity_json(),
            "actor": "worker-a"
        }))
        .expect("acquire body")
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn routes_enforce_acquire_busy_complete_reuse_semantics(pool: PgPool) {
        let company = seed_company(&pool, "vb-http").await;
        let state = state_with(&pool);
        let governed = governed_worker_headers(&pool, company, "worker-a").await;

        // 201 Created on first acquisition.
        let (status, Json(body)) = acquire_claim_route(
            State(state.clone()),
            Path(company),
            governed.clone(),
            Json(acquire_body("cargo-test")),
        )
        .await
        .expect("acquire route");
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(body["outcome"], "acquired");
        let attempt_id: Uuid =
            serde_json::from_value(body["attempt"]["id"].clone()).expect("attempt id");
        let generation = body["attempt"]["claim_generation"]
            .as_i64()
            .expect("generation");

        // Public projection carries no environment values.
        let serialized = serde_json::to_string(&body).unwrap();
        assert!(
            !serialized.contains("\"environment\""),
            "acquire projection must not include request environment values: {serialized}"
        );

        // Receipt is written with origin=system.
        let origin: String = sqlx::query_scalar(
            "SELECT origin FROM governance_events
             WHERE company_id = $1 AND action = 'validation.claim.acquired'
             ORDER BY created_at DESC LIMIT 1",
        )
        .bind(company)
        .fetch_one(&pool)
        .await
        .expect("receipt row");
        assert_eq!(origin, "system");

        // 409 Conflict for a busy claim.
        let (status, Json(body)) = acquire_claim_route(
            State(state.clone()),
            Path(company),
            governed.clone(),
            Json(acquire_body("cargo-test")),
        )
        .await
        .expect("busy route");
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(body["outcome"], "busy");

        // Complete through the route.
        let identity: ValidationRequestIdentity =
            serde_json::from_value(identity_json()).expect("identity");
        let fingerprint = validation_request_fingerprint(&identity).expect("fingerprint");
        let complete_body: CompleteBody = serde_json::from_value(json!({
            "proof_key": "cargo-test",
            "claim_generation": generation,
            "attempt_id": attempt_id,
            "input_fingerprint": fingerprint,
            "command_fingerprint": "cmd",
            "environment_fingerprint": "env",
            "policy_fingerprint": "policy",
            "validator_version": "validator/v1",
            "output_digest": "digest",
            "artifacts": ["report.json"],
            "actor": "worker-a"
        }))
        .expect("complete body");
        let (status, Json(body)) = complete_claim_route(
            State(state.clone()),
            Path(company),
            governed.clone(),
            Json(complete_body),
        )
        .await
        .expect("complete route");
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["outcome"], "completed");

        // 200 OK with reuse on an exact repeat request.
        let (status, Json(body)) = acquire_claim_route(
            State(state.clone()),
            Path(company),
            governed.clone(),
            Json(acquire_body("cargo-test")),
        )
        .await
        .expect("reuse route");
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["outcome"], "reused");
        assert_eq!(body["proof"]["input_fingerprint"], json!(fingerprint));

        // GET list shows the released key without secrets.
        let Json(list) = list_claims_route(State(state), Path(company), governed.clone())
            .await
            .expect("list route");
        assert_eq!(list["count"], 1);
        assert_eq!(list["claims"][0]["status"], "idle");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn routes_require_principal_token_when_policy_demands_it(pool: PgPool) {
        let company = seed_company(&pool, "vb-http-token").await;
        sqlx::query(
            r#"UPDATE companies
               SET metadata = COALESCE(metadata, '{}'::jsonb)
                   || '{"work_package_policy":{"require_principal_token":"true"}}'::jsonb
               WHERE id = $1"#,
        )
        .bind(company)
        .execute(&pool)
        .await
        .expect("enable token policy");

        let error = acquire_claim_route(
            State(state_with(&pool)),
            Path(company),
            HeaderMap::new(),
            Json(acquire_body("cargo-test")),
        )
        .await
        .expect_err("must reject tokenless request");
        assert_eq!(error.0, StatusCode::UNAUTHORIZED);
    }
}
