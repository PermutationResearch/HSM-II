//! Cross-tool diagnostic ingestion and lifecycle projection.
//!
//! Producers remain authoritative for finding content. Company OS binds each
//! complete snapshot to source and evidence, then derives an inbox projection.

use axum::{
    extract::{Extension, Path, Query, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::{types::Json as SqlxJson, FromRow, Postgres, Transaction};
use std::collections::BTreeSet;
use uuid::Uuid;

use crate::console::ConsoleState;

use super::http_api::VerifiedMutationAdmission;
use super::work_package_governance::SCOPE_TASKS;
use super::{db_err, no_db};

const DIAGNOSTIC_SCHEMA: &str = "hsm.company_os.diagnostic.v1";
const MAX_FINDINGS: usize = 5_000;

type ApiError = (StatusCode, Json<Value>);

pub(crate) fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/diagnostics",
            get(list_diagnostics).post(ingest_diagnostics),
        )
        .route(
            "/api/company/companies/:company_id/diagnostics/:diagnostic_id/annotations",
            post(add_annotation),
        )
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ProducerInput {
    name: String,
    #[serde(default)]
    version: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct PositionInput {
    line: i32,
    column: i32,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct SpanInput {
    path: String,
    digest: String,
    start: PositionInput,
    end: PositionInput,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct CodeFrameInput {
    start_line: i32,
    lines: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct RootCauseInput {
    key: String,
    label: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct FindingInput {
    rule_id: String,
    #[serde(default)]
    producer_fingerprint: Option<String>,
    severity: String,
    message: String,
    primary_span: SpanInput,
    #[serde(default)]
    related_spans: Vec<SpanInput>,
    #[serde(default)]
    help: Vec<String>,
    #[serde(default)]
    code_frame: Option<CodeFrameInput>,
    #[serde(default)]
    root_cause: Option<RootCauseInput>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct AnnotationInput {
    authority: String,
    text: String,
    #[serde(default)]
    proposed_patch_ref: Option<String>,
    #[serde(default)]
    evidence_refs: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct IngestDiagnosticsBody {
    snapshot_status: String,
    idempotency_key: String,
    producer: ProducerInput,
    #[serde(default)]
    package: String,
    workspace_ref: String,
    source_revision: String,
    source_digest: String,
    #[serde(default)]
    task_id: Option<Uuid>,
    #[serde(default)]
    agent_run_id: Option<Uuid>,
    #[serde(default)]
    receipt_ref: Option<String>,
    raw_output_ref: String,
    #[serde(default)]
    observed_at: Option<DateTime<Utc>>,
    findings: Vec<FindingInput>,
}

#[derive(Debug, Deserialize)]
struct ListDiagnosticsQuery {
    #[serde(default)]
    tool: Option<String>,
    #[serde(default)]
    rule: Option<String>,
    #[serde(default)]
    severity: Option<String>,
    #[serde(default)]
    package: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    task_id: Option<Uuid>,
    #[serde(default)]
    limit: Option<i64>,
}

#[derive(Debug, FromRow)]
struct DiagnosticRow {
    id: Uuid,
    fingerprint: String,
    producer: String,
    producer_version: Option<String>,
    rule_id: String,
    severity: String,
    message: String,
    path: String,
    artifact_digest: String,
    start_line: i32,
    start_column: i32,
    end_line: i32,
    end_column: i32,
    related_spans: SqlxJson<Value>,
    help: SqlxJson<Value>,
    code_frame: Option<SqlxJson<Value>>,
    root_cause_key: Option<String>,
    root_cause_label: Option<String>,
    inferred_explanation: Option<String>,
    proposed_patch_ref: Option<String>,
    status: String,
    first_seen_run_id: Uuid,
    last_seen_run_id: Uuid,
    fixed_in_run_id: Option<Uuid>,
    occurrence_count: i32,
    diagnostic_run_id: Uuid,
    agent_run_id: Option<Uuid>,
    task_id: Option<Uuid>,
    package: String,
    workspace_ref: String,
    source_revision: String,
    source_digest: String,
    receipt_ref: Option<String>,
    raw_output_ref: String,
    observed_at: DateTime<Utc>,
}

fn error(status: StatusCode, code: &'static str, message: impl Into<String>) -> ApiError {
    (
        status,
        Json(json!({"error": code, "message": message.into()})),
    )
}

fn bad_request(code: &'static str, message: impl Into<String>) -> ApiError {
    error(StatusCode::BAD_REQUEST, code, message)
}

fn normalize_optional(value: &mut Option<String>, max: usize, label: &str) -> Result<(), ApiError> {
    *value = value
        .take()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    if value
        .as_ref()
        .is_some_and(|value| value.chars().count() > max)
    {
        return Err(bad_request(
            "diagnostic_field_too_long",
            format!("{label} exceeds {max} characters"),
        ));
    }
    Ok(())
}

fn valid_identifier(value: &str, max: usize) -> bool {
    !value.is_empty()
        && value.len() <= max
        && value
            .bytes()
            .next()
            .is_some_and(|byte| byte.is_ascii_alphanumeric())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._:/-".contains(&byte))
}

fn valid_digest(value: &str) -> bool {
    value.len() == 71
        && value.starts_with("sha256:")
        && value[7..]
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
}

fn valid_workspace_path(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 1_024
        && !value.starts_with('/')
        && !value.contains('\0')
        && !value.split('/').any(|part| part == "..")
}

fn validate_span(span: &mut SpanInput) -> Result<(), ApiError> {
    span.path = span.path.trim().replace('\\', "/");
    span.digest = span.digest.trim().to_ascii_lowercase();
    if !valid_workspace_path(&span.path) {
        return Err(bad_request(
            "diagnostic_path_invalid",
            "diagnostic paths must be bounded workspace-relative paths",
        ));
    }
    if !valid_digest(&span.digest) {
        return Err(bad_request(
            "diagnostic_artifact_digest_invalid",
            "source spans require sha256:<64 lowercase hex>",
        ));
    }
    let ordered = span.end.line > span.start.line
        || (span.end.line == span.start.line && span.end.column >= span.start.column);
    if span.start.line < 1
        || span.start.column < 1
        || span.end.line < 1
        || span.end.column < 1
        || !ordered
    {
        return Err(bad_request(
            "diagnostic_span_invalid",
            "source spans use ordered 1-based positions",
        ));
    }
    Ok(())
}

fn normalize_body(body: &mut IngestDiagnosticsBody) -> Result<(), ApiError> {
    body.idempotency_key = body.idempotency_key.trim().to_string();
    body.snapshot_status = body.snapshot_status.trim().to_ascii_lowercase();
    body.producer.name = body.producer.name.trim().to_ascii_lowercase();
    body.package = body.package.trim().to_string();
    body.workspace_ref = body.workspace_ref.trim().to_string();
    body.source_revision = body.source_revision.trim().to_string();
    body.source_digest = body.source_digest.trim().to_ascii_lowercase();
    normalize_optional(&mut body.producer.version, 128, "producer.version")?;
    normalize_optional(&mut body.receipt_ref, 1_024, "receipt_ref")?;
    body.raw_output_ref = body.raw_output_ref.trim().to_string();
    if body.snapshot_status != "complete" {
        return Err(bad_request(
            "diagnostic_snapshot_incomplete",
            "only complete analyzer snapshots may update diagnostic lifecycle",
        ));
    }
    if body.raw_output_ref.is_empty() || body.raw_output_ref.chars().count() > 1_024 {
        return Err(bad_request(
            "diagnostic_raw_output_ref_invalid",
            "a bounded raw analyzer evidence reference is required",
        ));
    }
    if !valid_identifier(&body.idempotency_key, 256) {
        return Err(bad_request(
            "diagnostic_idempotency_key_invalid",
            "idempotency_key must be a safe 1-256 character identifier",
        ));
    }
    if !valid_identifier(&body.producer.name, 96) {
        return Err(bad_request(
            "diagnostic_producer_invalid",
            "producer.name must be a safe identifier",
        ));
    }
    if body.package.len() > 256
        || body.workspace_ref.is_empty()
        || body.workspace_ref.len() > 512
        || body.source_revision.is_empty()
        || body.source_revision.len() > 256
    {
        return Err(bad_request(
            "diagnostic_source_invalid",
            "package, workspace, or revision is missing or too long",
        ));
    }
    if !valid_digest(&body.source_digest) {
        return Err(bad_request(
            "diagnostic_source_digest_invalid",
            "source_digest must use sha256:<64 lowercase hex>",
        ));
    }
    if body.findings.len() > MAX_FINDINGS {
        return Err(bad_request(
            "diagnostic_finding_limit_exceeded",
            format!("at most {MAX_FINDINGS} findings are accepted"),
        ));
    }
    for finding in &mut body.findings {
        finding.rule_id = finding.rule_id.trim().to_string();
        normalize_optional(
            &mut finding.producer_fingerprint,
            256,
            "producer_fingerprint",
        )?;
        finding.severity = finding.severity.trim().to_ascii_lowercase();
        finding.message = finding.message.trim().to_string();
        if !valid_identifier(&finding.rule_id, 160)
            || !matches!(
                finding.severity.as_str(),
                "error" | "warning" | "info" | "note"
            )
            || finding.message.is_empty()
            || finding.message.chars().count() > 4_000
        {
            return Err(bad_request(
                "diagnostic_finding_invalid",
                "finding rule, severity, or message is invalid",
            ));
        }
        validate_span(&mut finding.primary_span)?;
        if finding.related_spans.len() > 16 || finding.help.len() > 8 {
            return Err(bad_request(
                "diagnostic_detail_limit_exceeded",
                "related spans or help entries exceed schema limits",
            ));
        }
        for span in &mut finding.related_spans {
            validate_span(span)?;
        }
        for help in &mut finding.help {
            *help = help.trim().to_string();
            if help.is_empty() || help.chars().count() > 1_000 {
                return Err(bad_request(
                    "diagnostic_help_invalid",
                    "help entries must contain 1-1000 characters",
                ));
            }
        }
        if let Some(frame) = &mut finding.code_frame {
            if frame.start_line < 1
                || frame.lines.is_empty()
                || frame.lines.len() > 21
                || frame.lines.iter().any(|line| line.chars().count() > 1_000)
            {
                return Err(bad_request(
                    "diagnostic_code_frame_invalid",
                    "code frames require 1-21 bounded source lines",
                ));
            }
        }
        if let Some(cause) = &mut finding.root_cause {
            cause.key = cause.key.trim().to_string();
            cause.label = cause.label.trim().to_string();
            if !valid_identifier(&cause.key, 160)
                || cause.label.is_empty()
                || cause.label.chars().count() > 240
            {
                return Err(bad_request(
                    "diagnostic_root_cause_invalid",
                    "root cause key or label is invalid",
                ));
            }
        }
    }
    Ok(())
}

fn finding_fingerprint(producer: &str, finding: &FindingInput) -> String {
    let span = &finding.primary_span;
    let cause = finding
        .root_cause
        .as_ref()
        .map(|cause| cause.key.as_str())
        .unwrap_or("");
    let producer_fingerprint = finding.producer_fingerprint.as_deref().unwrap_or("");
    let canonical = format!(
        "{producer}\0{}\0{}\0{}\0{}\0{cause}\0{producer_fingerprint}",
        finding.rule_id, span.path, span.start.line, span.start.column,
    );
    format!("{:x}", Sha256::digest(canonical.as_bytes()))
}

async fn insert_findings(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    diagnostic_run_id: Uuid,
    producer: &str,
    findings: &[FindingInput],
) -> Result<Vec<String>, ApiError> {
    let mut fingerprints = Vec::with_capacity(findings.len());
    let mut unique = BTreeSet::new();
    for finding in findings {
        let fingerprint = finding_fingerprint(producer, finding);
        if !unique.insert(fingerprint.clone()) {
            return Err(bad_request(
                "diagnostic_duplicate_fingerprint",
                "one snapshot cannot contain the same normalized diagnostic twice",
            ));
        }
        let span = &finding.primary_span;
        let related = serde_json::to_value(&finding.related_spans)
            .map_err(|error| db_err("serialize diagnostic related spans", error))?;
        let help = serde_json::to_value(&finding.help)
            .map_err(|error| db_err("serialize diagnostic help", error))?;
        let frame = finding
            .code_frame
            .as_ref()
            .map(serde_json::to_value)
            .transpose()
            .map_err(|error| db_err("serialize diagnostic code frame", error))?;
        sqlx::query(
            r#"INSERT INTO company_diagnostic_findings
               (company_id,diagnostic_run_id,fingerprint,rule_id,severity,message,path,artifact_digest,
                start_line,start_column,end_line,end_column,related_spans,help,code_frame,
                root_cause_key,root_cause_label)
               VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17)"#,
        )
        .bind(company_id).bind(diagnostic_run_id).bind(&fingerprint).bind(&finding.rule_id)
        .bind(&finding.severity).bind(&finding.message).bind(&span.path).bind(&span.digest)
        .bind(span.start.line).bind(span.start.column).bind(span.end.line).bind(span.end.column)
        .bind(SqlxJson(related)).bind(SqlxJson(help)).bind(frame.map(SqlxJson))
        .bind(finding.root_cause.as_ref().map(|cause| &cause.key))
        .bind(finding.root_cause.as_ref().map(|cause| &cause.label))
        .execute(&mut **tx).await.map_err(|error| db_err("insert diagnostic finding", error))?;
        fingerprints.push(fingerprint);
    }
    Ok(fingerprints)
}

async fn project_lifecycle(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    diagnostic_run_id: Uuid,
    producer: &str,
    package: &str,
    workspace_ref: &str,
    observed_at: DateTime<Utc>,
    fingerprints: &[String],
) -> Result<(), ApiError> {
    sqlx::query(
        r#"UPDATE company_diagnostic_issues
              SET status='fixed',fixed_in_run_id=$5,updated_at=$6
            WHERE company_id=$1 AND producer=$2 AND package=$3 AND workspace_ref=$4
              AND status<>'fixed' AND NOT(fingerprint=ANY($7::text[]))"#,
    )
    .bind(company_id)
    .bind(producer)
    .bind(package)
    .bind(workspace_ref)
    .bind(diagnostic_run_id)
    .bind(observed_at)
    .bind(fingerprints)
    .execute(&mut **tx)
    .await
    .map_err(|error| db_err("close absent diagnostics", error))?;

    for fingerprint in fingerprints {
        sqlx::query(
            r#"INSERT INTO company_diagnostic_issues
               (company_id,producer,package,workspace_ref,fingerprint,status,first_seen_run_id,
                last_seen_run_id,occurrence_count,first_seen_at,last_seen_at,updated_at)
               VALUES($1,$2,$3,$4,$5,'new',$6,$6,1,$7,$7,$7)
               ON CONFLICT(company_id,producer,package,workspace_ref,fingerprint) DO UPDATE SET
                 status=CASE WHEN company_diagnostic_issues.status='fixed' THEN 'regressed' ELSE 'recurring' END,
                 last_seen_run_id=EXCLUDED.last_seen_run_id,fixed_in_run_id=NULL,
                 occurrence_count=company_diagnostic_issues.occurrence_count+1,
                 last_seen_at=EXCLUDED.last_seen_at,updated_at=EXCLUDED.updated_at"#,
        )
        .bind(company_id).bind(producer).bind(package).bind(workspace_ref).bind(fingerprint)
        .bind(diagnostic_run_id).bind(observed_at)
        .execute(&mut **tx).await.map_err(|error| db_err("project diagnostic lifecycle", error))?;
    }
    Ok(())
}

async fn ingest_diagnostics(
    State(state): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Json(mut body): Json<IngestDiagnosticsBody>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    normalize_body(&mut body)?;
    admission.require_company(company_id)?;
    let pool = state.company_db.as_ref().ok_or_else(no_db)?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| db_err("begin diagnostic ingestion", error))?;
    super::http_api::lock_mutation_authority_tx(&mut tx, company_id, SCOPE_TASKS).await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        SCOPE_TASKS,
    )
    .await?;

    let request_bytes =
        serde_json::to_vec(&body).map_err(|error| db_err("serialize diagnostic request", error))?;
    let request_digest = format!("sha256:{:x}", Sha256::digest(request_bytes));
    let existing: Option<(Uuid, String, i32)> = sqlx::query_as(
        "SELECT id,request_digest,finding_count FROM company_diagnostic_runs WHERE company_id=$1 AND idempotency_key=$2",
    ).bind(company_id).bind(&body.idempotency_key).fetch_optional(&mut *tx)
     .await.map_err(|error| db_err("read diagnostic idempotency key", error))?;
    if let Some((run_id, existing_digest, finding_count)) = existing {
        if existing_digest != request_digest {
            return Err(error(
                StatusCode::CONFLICT,
                "diagnostic_idempotency_conflict",
                "idempotency_key is already bound to a different complete snapshot",
            ));
        }
        tx.commit()
            .await
            .map_err(|error| db_err("commit diagnostic replay", error))?;
        return Ok((
            StatusCode::OK,
            Json(json!({
                "schema":"hsm.company_os.diagnostic_ingestion.v1","diagnostic_run_id":run_id,
                "finding_count":finding_count,"replayed":true,"governance":governance,
                "verification":"complete_snapshot"
            })),
        ));
    }

    let observed_at = body.observed_at.unwrap_or_else(Utc::now);
    let latest_observation: Option<DateTime<Utc>> = sqlx::query_scalar(
        r#"SELECT observed_at FROM company_diagnostic_runs
            WHERE company_id=$1 AND producer=$2 AND package=$3 AND workspace_ref=$4
            ORDER BY observed_at DESC,id DESC LIMIT 1"#,
    )
    .bind(company_id)
    .bind(&body.producer.name)
    .bind(&body.package)
    .bind(&body.workspace_ref)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| db_err("read latest diagnostic snapshot", error))?;
    if latest_observation.is_some_and(|latest| observed_at <= latest) {
        return Err(error(
            StatusCode::CONFLICT,
            "diagnostic_snapshot_stale",
            "complete snapshots must be ingested in strictly increasing observation order",
        ));
    }
    let diagnostic_run_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_diagnostic_runs
           (company_id,task_id,agent_run_id,producer,producer_version,package,workspace_ref,
            source_revision,source_digest,receipt_ref,raw_output_ref,idempotency_key,request_digest,
            finding_count,observed_at,ingested_by)
           VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16) RETURNING id"#,
    )
    .bind(company_id)
    .bind(body.task_id)
    .bind(body.agent_run_id)
    .bind(&body.producer.name)
    .bind(&body.producer.version)
    .bind(&body.package)
    .bind(&body.workspace_ref)
    .bind(&body.source_revision)
    .bind(&body.source_digest)
    .bind(&body.receipt_ref)
    .bind(&body.raw_output_ref)
    .bind(&body.idempotency_key)
    .bind(&request_digest)
    .bind(body.findings.len() as i32)
    .bind(observed_at)
    .bind(&actor)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| db_err("insert diagnostic run", error))?;
    let fingerprints = insert_findings(
        &mut tx,
        company_id,
        diagnostic_run_id,
        &body.producer.name,
        &body.findings,
    )
    .await?;
    project_lifecycle(
        &mut tx,
        company_id,
        diagnostic_run_id,
        &body.producer.name,
        &body.package,
        &body.workspace_ref,
        observed_at,
        &fingerprints,
    )
    .await?;
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "company_diagnostic_snapshot_ingested",
        "company_diagnostic_run",
        &diagnostic_run_id.to_string(),
        json!({
            "schema":"hsm.company_os.diagnostic_snapshot_ingested.v1",
            "producer":&body.producer.name,
            "package":&body.package,
            "workspace_ref":&body.workspace_ref,
            "source_revision":&body.source_revision,
            "source_digest":&body.source_digest,
            "raw_output_ref":&body.raw_output_ref,
            "task_id":body.task_id,
            "agent_run_id":body.agent_run_id,
            "finding_count":fingerprints.len(),
            "observed_at":observed_at,
            "verification":"complete_snapshot"
        }),
        &governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error| db_err("commit diagnostic ingestion", error))?;
    Ok((
        StatusCode::CREATED,
        Json(json!({
            "schema":"hsm.company_os.diagnostic_ingestion.v1","diagnostic_run_id":diagnostic_run_id,
            "finding_count":fingerprints.len(),"replayed":false,"governance":governance,
            "verification":"complete_snapshot"
        })),
    ))
}

fn normalize_annotation(body: &mut AnnotationInput) -> Result<(), ApiError> {
    body.authority = body.authority.trim().to_ascii_lowercase();
    body.text = body.text.trim().to_string();
    normalize_optional(&mut body.proposed_patch_ref, 1_024, "proposed_patch_ref")?;
    if body.authority != "inferred" || body.text.is_empty() || body.text.chars().count() > 4_000 {
        return Err(bad_request(
            "diagnostic_explanation_invalid",
            "agent explanations must be bounded and explicitly marked inferred",
        ));
    }
    if body.evidence_refs.len() > 16 {
        return Err(bad_request(
            "diagnostic_annotation_evidence_limit",
            "at most 16 annotation evidence references are accepted",
        ));
    }
    for reference in &mut body.evidence_refs {
        *reference = reference.trim().to_string();
        if reference.is_empty() || reference.chars().count() > 1_024 {
            return Err(bad_request(
                "diagnostic_annotation_evidence_invalid",
                "annotation evidence references must be bounded",
            ));
        }
    }
    body.evidence_refs.sort();
    body.evidence_refs.dedup();
    Ok(())
}

async fn add_annotation(
    State(state): State<ConsoleState>,
    Path((company_id, diagnostic_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Json(mut body): Json<AnnotationInput>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    normalize_annotation(&mut body)?;
    admission.require_company(company_id)?;
    let pool = state.company_db.as_ref().ok_or_else(no_db)?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| db_err("begin diagnostic annotation", error))?;
    super::http_api::lock_mutation_authority_tx(&mut tx, company_id, SCOPE_TASKS).await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        SCOPE_TASKS,
    )
    .await?;
    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM company_diagnostic_findings WHERE company_id=$1 AND id=$2)",
    )
    .bind(company_id)
    .bind(diagnostic_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| db_err("find diagnostic for annotation", error))?;
    if !exists {
        return Err(error(
            StatusCode::NOT_FOUND,
            "diagnostic_not_found",
            "diagnostic finding does not exist in this company",
        ));
    }
    let evidence = serde_json::to_value(&body.evidence_refs)
        .map_err(|error| db_err("serialize annotation evidence", error))?;
    let annotation_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_diagnostic_annotations
           (company_id,diagnostic_finding_id,authority,explanation,proposed_patch_ref,evidence_refs,annotated_by)
           VALUES($1,$2,'inferred',$3,$4,$5,$6) RETURNING id"#,
    )
    .bind(company_id)
    .bind(diagnostic_id)
    .bind(&body.text)
    .bind(&body.proposed_patch_ref)
    .bind(SqlxJson(evidence))
    .bind(&actor)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| db_err("insert diagnostic annotation", error))?;
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "company_diagnostic_annotation_added",
        "company_diagnostic_annotation",
        &annotation_id.to_string(),
        json!({
            "schema":"hsm.company_os.diagnostic_annotation_added.v1",
            "diagnostic_id":diagnostic_id,
            "authority":"inferred",
            "proposed_patch_ref":&body.proposed_patch_ref,
            "evidence_refs":&body.evidence_refs
        }),
        &governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error| db_err("commit diagnostic annotation", error))?;
    Ok((
        StatusCode::CREATED,
        Json(json!({
            "schema":"hsm.company_os.diagnostic_annotation.v1","annotation_id":annotation_id,
            "diagnostic_id":diagnostic_id,"authority":"inferred","governance":governance
        })),
    ))
}

fn clean_filter(value: Option<String>, max: usize) -> Result<String, ApiError> {
    let value = value.unwrap_or_default().trim().to_string();
    if value.len() > max {
        return Err(bad_request(
            "diagnostic_filter_invalid",
            "diagnostic filter is too long",
        ));
    }
    Ok(value)
}

fn diagnostic_document(row: DiagnosticRow) -> Value {
    json!({
        "schema":DIAGNOSTIC_SCHEMA,"id":row.id,"fingerprint":row.fingerprint,
        "producer":{"name":row.producer,"version":row.producer_version,"rule_id":row.rule_id},
        "severity":row.severity,"message":row.message,
        "primary_span":{"path":row.path,"digest":row.artifact_digest,
            "start":{"line":row.start_line,"column":row.start_column},
            "end":{"line":row.end_line,"column":row.end_column}},
        "related_spans":row.related_spans.0,"help":row.help.0,
        "code_frame":row.code_frame.map(|value| value.0),
        "root_cause":row.root_cause_key.zip(row.root_cause_label).map(|(key,label)| json!({"key":key,"label":label})),
        "explanation":row.inferred_explanation.map(|text| json!({
            "authority":"inferred","text":text,"proposed_patch_ref":row.proposed_patch_ref
        })),
        "source":{"workspace_ref":row.workspace_ref,"package":row.package,"revision":row.source_revision,
            "digest":row.source_digest,"observed_at":row.observed_at},
        "lifecycle":{"status":row.status,"first_seen_run_id":row.first_seen_run_id,
            "last_seen_run_id":row.last_seen_run_id,"fixed_in_run_id":row.fixed_in_run_id,
            "occurrence_count":row.occurrence_count},
        "links":{"diagnostic_run_id":row.diagnostic_run_id,"agent_run_id":row.agent_run_id,
            "task_id":row.task_id,"receipt_ref":row.receipt_ref,"raw_output_ref":row.raw_output_ref}
    })
}

async fn list_diagnostics(
    State(state): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Query(query): Query<ListDiagnosticsQuery>,
) -> Result<Json<Value>, ApiError> {
    let pool = state.company_db.as_ref().ok_or_else(no_db)?;
    let tool = clean_filter(query.tool, 96)?;
    let rule = clean_filter(query.rule, 160)?;
    let severity = clean_filter(query.severity, 16)?;
    let package = clean_filter(query.package, 256)?;
    let status = clean_filter(query.status, 16)?;
    if !severity.is_empty() && !matches!(severity.as_str(), "error" | "warning" | "info" | "note") {
        return Err(bad_request(
            "diagnostic_severity_filter_invalid",
            "unknown diagnostic severity",
        ));
    }
    if !status.is_empty() && !matches!(status.as_str(), "new" | "recurring" | "regressed" | "fixed")
    {
        return Err(bad_request(
            "diagnostic_status_filter_invalid",
            "unknown diagnostic lifecycle status",
        ));
    }
    let limit = query.limit.unwrap_or(250).clamp(1, 500);
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| db_err("begin diagnostic list", error))?;
    let rows = sqlx::query_as::<_, DiagnosticRow>(
        r#"SELECT f.id,i.fingerprint,i.producer,r.producer_version,f.rule_id,f.severity,f.message,
                  f.path,f.artifact_digest,f.start_line,f.start_column,f.end_line,f.end_column,
                  f.related_spans,f.help,f.code_frame,f.root_cause_key,f.root_cause_label,
                  annotation.explanation AS inferred_explanation,annotation.proposed_patch_ref,
                  i.status,i.first_seen_run_id,
                  i.last_seen_run_id,i.fixed_in_run_id,i.occurrence_count,r.id AS diagnostic_run_id,
                  r.agent_run_id,r.task_id,r.package,r.workspace_ref,r.source_revision,r.source_digest,
                  r.receipt_ref,r.raw_output_ref,r.observed_at
             FROM company_diagnostic_issues i
             JOIN company_diagnostic_runs r ON r.company_id=i.company_id AND r.id=i.last_seen_run_id
             JOIN company_diagnostic_findings f ON f.company_id=i.company_id
                  AND f.diagnostic_run_id=i.last_seen_run_id AND f.fingerprint=i.fingerprint
             LEFT JOIN LATERAL (
                  SELECT a.explanation,a.proposed_patch_ref
                    FROM company_diagnostic_annotations a
                    JOIN company_diagnostic_findings annotated_finding
                      ON annotated_finding.company_id=a.company_id
                     AND annotated_finding.id=a.diagnostic_finding_id
                    JOIN company_diagnostic_runs annotated_run
                      ON annotated_run.company_id=annotated_finding.company_id
                     AND annotated_run.id=annotated_finding.diagnostic_run_id
                   WHERE a.company_id=f.company_id
                     AND annotated_finding.fingerprint=i.fingerprint
                     AND annotated_run.producer=i.producer
                     AND annotated_run.package=i.package
                     AND annotated_run.workspace_ref=i.workspace_ref
                   ORDER BY a.created_at DESC,a.id DESC LIMIT 1
             ) annotation ON TRUE
            WHERE i.company_id=$1 AND ($2='' OR i.producer=$2) AND ($3='' OR f.rule_id=$3)
              AND ($4='' OR f.severity=$4) AND ($5='' OR i.package=$5)
              AND ($6='' OR i.status=$6) AND ($7::uuid IS NULL OR r.task_id=$7)
            ORDER BY CASE f.severity WHEN 'error' THEN 0 WHEN 'warning' THEN 1 WHEN 'info' THEN 2 ELSE 3 END,
                     i.updated_at DESC,f.path,f.start_line,f.start_column LIMIT $8"#,
    )
    .bind(company_id).bind(&tool).bind(&rule).bind(&severity).bind(&package).bind(&status)
    .bind(query.task_id).bind(limit).fetch_all(&mut *tx)
    .await.map_err(|error| db_err("list diagnostics", error))?;
    let counts: Vec<(String, i64)> = sqlx::query_as(
        "SELECT status,count(*) FROM company_diagnostic_issues WHERE company_id=$1 GROUP BY status ORDER BY status",
    ).bind(company_id).fetch_all(&mut *tx).await.map_err(|error| db_err("summarize diagnostics", error))?;
    let producers: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT producer FROM company_diagnostic_issues WHERE company_id=$1 ORDER BY producer",
    ).bind(company_id).fetch_all(&mut *tx).await.map_err(|error| db_err("list diagnostic producers", error))?;
    let packages: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT package FROM company_diagnostic_issues WHERE company_id=$1 AND package<>'' ORDER BY package",
    ).bind(company_id).fetch_all(&mut *tx).await.map_err(|error| db_err("list diagnostic packages", error))?;
    tx.commit()
        .await
        .map_err(|error| db_err("commit diagnostic list", error))?;
    let total: i64 = counts.iter().map(|(_, count)| count).sum();
    let counts = counts
        .into_iter()
        .map(|(status, count)| (status, Value::from(count)))
        .collect::<serde_json::Map<_, _>>();
    Ok(Json(json!({
        "schema":"hsm.company_os.diagnostic_list.v1",
        "diagnostics":rows.into_iter().map(diagnostic_document).collect::<Vec<_>>(),
        "summary":{"total":total,"by_status":counts},
        "facets":{"producers":producers,"packages":packages},"limit":limit
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fingerprint_ignores_analyzer_prose_but_tracks_location_and_rule() {
        let mut finding = FindingInput {
            rule_id: "unresolved-attribute".into(),
            producer_fingerprint: None,
            severity: "error".into(),
            message: "first wording".into(),
            primary_span: SpanInput {
                path: "scripts/a.py".into(),
                digest: format!("sha256:{}", "a".repeat(64)),
                start: PositionInput { line: 7, column: 3 },
                end: PositionInput { line: 7, column: 6 },
            },
            related_spans: vec![],
            help: vec![],
            code_frame: None,
            root_cause: None,
        };
        let first = finding_fingerprint("ty", &finding);
        finding.message = "new analyzer wording".into();
        assert_eq!(first, finding_fingerprint("ty", &finding));
        finding.primary_span.start.line = 8;
        assert_ne!(first, finding_fingerprint("ty", &finding));
    }

    #[test]
    fn inferred_label_is_required_for_agent_explanations() {
        let mut body = AnnotationInput {
            authority: "authoritative".into(),
            text: "guess".into(),
            proposed_patch_ref: None,
            evidence_refs: vec![],
        };
        let failure = normalize_annotation(&mut body).expect_err("unlabelled inference must fail");
        assert_eq!(failure.0, StatusCode::BAD_REQUEST);
    }
}
