//! Authenticated host-model handoff for an already-admitted run.
//!
//! Codex, Claude, and Zeron own their model pickers.  Company OS therefore
//! does not guess a picker value from an MCP client name or an ambient
//! environment variable.  A host explicitly hands its selected binding to
//! this endpoint over the already-authenticated Company API transport.  The
//! first handoff wins; a different handoff for the same run is a conflict.

use axum::{
    Json, Router,
    extract::{Extension, Path, State},
    http::{HeaderMap, StatusCode},
    routing::post,
};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::types::Json as SqlxJson;
use uuid::Uuid;

use crate::console::ConsoleState;

use super::host_model_binding::{
    HOST_MODEL_BINDING_META_KEY, HostModelBinding, binding_matches_run,
};
use super::runtime_control_protocol::ControlAuthentication;
use super::{db_err, no_db};

pub const HOST_MODEL_HANDOFF_SCHEMA_V1: &str = "hsm.company_os.host_model_handoff.v1";

#[derive(Debug, Deserialize)]
struct HostModelHandoffBody {
    schema: String,
    host_session_id: String,
    binding: Value,
    /// Digest of the run/session/binding tuple.  This is deliberately
    /// non-secret: the authenticated Company API transport supplies the
    /// caller identity, while this digest prevents accidental mix-ups between
    /// two concurrent host sessions.
    handoff_digest: String,
    authentication: ControlAuthentication,
}

#[derive(sqlx::FromRow)]
struct HandoffRunRow {
    task_id: Option<Uuid>,
    external_system: String,
    status: String,
    meta: SqlxJson<Value>,
}

fn api_error(
    status: StatusCode,
    error: &str,
    message: impl Into<String>,
) -> (StatusCode, Json<Value>) {
    (
        status,
        Json(json!({"error": error, "message": message.into()})),
    )
}

fn token(value: &str, field: &str) -> Result<String, (StatusCode, Json<Value>)> {
    let value = value.trim();
    if value.is_empty() || value.len() > 256 || value.chars().any(char::is_control) {
        return Err(api_error(
            StatusCode::BAD_REQUEST,
            "host_model_handoff_invalid",
            format!("{field} must be 1-256 non-control characters"),
        ));
    }
    Ok(value.to_string())
}

fn handoff_digest(run_id: Uuid, host_session_id: &str, binding: &HostModelBinding) -> String {
    let canonical = json!({
        "schema": HOST_MODEL_HANDOFF_SCHEMA_V1,
        "run_id": run_id,
        "host_session_id": host_session_id,
        "binding": binding,
    });
    format!(
        "sha256:{:x}",
        Sha256::digest(canonical.to_string().as_bytes())
    )
}

fn expected_host(binding: &HostModelBinding) -> &'static str {
    match binding.source.as_str() {
        super::host_model_binding::SOURCE_CODEX_HOST => "codex",
        super::host_model_binding::SOURCE_CLAUDE_HOST => "claude",
        super::host_model_binding::SOURCE_ZERON_SELECTED => "zeron",
        super::host_model_binding::SOURCE_COMPANY_ADOPTED_FALLBACK => "company_os",
        _ => "",
    }
}

fn attach_nested_binding(meta: &mut Value, binding: &HostModelBinding) {
    binding.attach_to_meta(meta);
    if let Some(envelope) = meta
        .get_mut("execution_envelope")
        .and_then(Value::as_object_mut)
    {
        envelope.insert(
            HOST_MODEL_BINDING_META_KEY.into(),
            serde_json::to_value(binding).unwrap_or(Value::Null),
        );
        envelope.insert("provider".into(), Value::String(binding.provider.clone()));
        envelope.insert(
            "model".into(),
            Value::String(binding.effective_model.clone()),
        );
        envelope.insert("model_source".into(), Value::String(binding.source.clone()));
        envelope.insert(
            "requested_model".into(),
            binding
                .requested_model
                .clone()
                .map(Value::String)
                .unwrap_or(Value::Null),
        );
        envelope.insert(
            "effective_model".into(),
            Value::String(binding.effective_model.clone()),
        );
        if let Some(reason) = binding.fallback_reason.as_ref() {
            envelope.insert("fallback_reason".into(), Value::String(reason.clone()));
        }
    }
}

pub(crate) fn router() -> Router<ConsoleState> {
    Router::new().route(
        "/api/company/companies/:company_id/agent-runs/:run_id/host-model-binding",
        post(post_host_model_handoff),
    )
}

async fn post_host_model_handoff(
    State(st): State<ConsoleState>,
    Path((company_id, run_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<HostModelHandoffBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    admission.require_company(company_id)?;
    if body.schema != HOST_MODEL_HANDOFF_SCHEMA_V1 {
        return Err(api_error(
            StatusCode::BAD_REQUEST,
            "host_model_handoff_schema_unsupported",
            "host model handoff schema is unsupported",
        ));
    }
    let host_session_id = token(&body.host_session_id, "host_session_id")?;
    if body.authentication.scheme != "verified_mutation_admission"
        || body.authentication.proof.trim().is_empty()
        || body.authentication.key_id.trim().is_empty()
    {
        return Err(api_error(
            StatusCode::BAD_REQUEST,
            "host_model_handoff_auth_invalid",
            "host model handoff requires the verified mutation admission transport proof",
        ));
    }
    let now = chrono::Utc::now().timestamp_millis();
    if body.authentication.expires_at_ms <= body.authentication.issued_at_ms
        || now < body.authentication.issued_at_ms
        || now > body.authentication.expires_at_ms
    {
        return Err(api_error(
            StatusCode::UNAUTHORIZED,
            "host_model_handoff_auth_expired",
            "host model handoff authentication window is invalid or expired",
        ));
    }

    let mut tx = pool
        .begin()
        .await
        .map_err(|error| db_err("host model handoff transaction", error))?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;

    let Some(run) = sqlx::query_as::<_, HandoffRunRow>(
        "SELECT task_id,external_system,status,meta FROM agent_runs WHERE id=$1 AND company_id=$2 FOR UPDATE",
    )
    .bind(run_id)
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| db_err("host model handoff run lookup", error))?
    else {
        return Err(api_error(
            StatusCode::NOT_FOUND,
            "run_not_found",
            "run does not belong to the company",
        ));
    };

    let active_company_model: Option<String> =
        sqlx::query_scalar("SELECT model_id FROM company_active_model WHERE company_id=$1")
            .bind(company_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|error| db_err("host model handoff active model", error))?;
    let binding = HostModelBinding::parse(&body.binding, active_company_model.as_deref())
        .map_err(|error| api_error(StatusCode::BAD_REQUEST, "host_model_handoff_invalid", error))?;
    let expected_host = expected_host(&binding);
    if expected_host.is_empty() || !binding_matches_run(&binding, &run.external_system, &run.meta.0)
    {
        return Err(api_error(
            StatusCode::CONFLICT,
            "host_model_handoff_run_mismatch",
            format!(
                "binding authority {expected_host:?} contradicts run external_system {:?}",
                run.external_system
            ),
        ));
    }
    let expected_digest = handoff_digest(run_id, &host_session_id, &binding);
    if body.handoff_digest.trim() != expected_digest {
        return Err(api_error(
            StatusCode::CONFLICT,
            "host_model_handoff_digest_mismatch",
            "handoff digest does not match the run, host session, and binding",
        ));
    }

    if let Some(existing) = run.meta.0.get(HOST_MODEL_BINDING_META_KEY) {
        let existing = HostModelBinding::parse(existing, active_company_model.as_deref()).map_err(
            |error| {
                api_error(
                    StatusCode::CONFLICT,
                    "run_host_model_binding_invalid",
                    format!("existing run binding is invalid: {error}"),
                )
            },
        )?;
        if existing != binding {
            return Err(api_error(
                StatusCode::CONFLICT,
                "host_model_binding_immutable",
                "a run already has a different immutable host model binding",
            ));
        }
        tx.commit()
            .await
            .map_err(|error| db_err("host model handoff idempotent commit", error))?;
        return Ok(Json(json!({
            "schema": HOST_MODEL_HANDOFF_SCHEMA_V1,
            "run_id": run_id,
            "accepted": true,
            "idempotent": true,
            "status": run.status,
            "host_model_binding": existing,
        })));
    }

    let mut meta = run.meta.0;
    attach_nested_binding(&mut meta, &binding);
    meta["host_model_handoff"] = json!({
        "schema": HOST_MODEL_HANDOFF_SCHEMA_V1,
        "host_session_id_digest": format!("sha256:{:x}", Sha256::digest(host_session_id.as_bytes())),
        "handoff_digest": expected_digest,
        "actor": actor,
    });
    sqlx::query("UPDATE agent_runs SET meta=$3 WHERE id=$1 AND company_id=$2")
        .bind(run_id)
        .bind(company_id)
        .bind(SqlxJson(meta))
        .execute(&mut *tx)
        .await
        .map_err(|error| db_err("host model handoff persist", error))?;
    let receipt_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO governance_events
             (company_id,actor,action,subject_type,subject_id,payload,origin)
           VALUES($1,$2,'host_model_binding_handoff','agent_run',$3,$4,'system')
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(&actor)
    .bind(run_id.to_string())
    .bind(SqlxJson(json!({
        "schema": HOST_MODEL_HANDOFF_SCHEMA_V1,
        "run_id": run_id,
        "task_id": run.task_id,
        "external_system": run.external_system,
        "source": binding.source.clone(),
        "provider": binding.provider.clone(),
        "effective_model": binding.effective_model.clone(),
        "handoff_digest": expected_digest,
        "governance": super::work_package_governance::redact_value(&governance),
    })))
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| db_err("host model handoff receipt", error))?;
    tx.commit()
        .await
        .map_err(|error| db_err("host model handoff commit", error))?;
    Ok(Json(json!({
        "schema": HOST_MODEL_HANDOFF_SCHEMA_V1,
        "run_id": run_id,
        "accepted": true,
        "idempotent": false,
        "status": run.status,
        "receipt_id": receipt_id,
        "host_model_binding": binding,
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn binding() -> HostModelBinding {
        HostModelBinding {
            schema: super::super::host_model_binding::HOST_MODEL_BINDING_SCHEMA_V1.into(),
            provider: "claude".into(),
            model: "claude-opus-5".into(),
            source: super::super::host_model_binding::SOURCE_CLAUDE_HOST.into(),
            attestation: super::super::host_model_binding::HostModelAttestation {
                authority: "claude".into(),
                reference: "sha256:host".into(),
            },
            fallback_policy: "deny".into(),
            fallback_reason: None,
            requested_model: Some("claude-opus-5".into()),
            effective_model: "claude-opus-5".into(),
        }
    }

    #[test]
    fn digest_is_stable_and_bound_to_run_and_session() {
        let value = binding();
        let first = handoff_digest(Uuid::from_u128(1), "claude-session", &value);
        assert_eq!(
            first,
            handoff_digest(Uuid::from_u128(1), "claude-session", &value)
        );
        assert_ne!(
            first,
            handoff_digest(Uuid::from_u128(2), "claude-session", &value)
        );
        assert_ne!(
            first,
            handoff_digest(Uuid::from_u128(1), "other-session", &value)
        );
    }

    #[test]
    fn handoff_accepts_canonical_harness_external_system_aliases() {
        let claude = binding();
        assert!(binding_matches_run(&claude, "claude_harness", &json!({})));
        assert!(binding_matches_run(&claude, "claude_cli", &json!({})));
        assert!(!binding_matches_run(&claude, "codex_harness", &json!({})));

        let zeron = HostModelBinding {
            provider: "openrouter".into(),
            model: "openrouter/qwen3-coder".into(),
            source: super::super::host_model_binding::SOURCE_ZERON_SELECTED.into(),
            attestation: super::super::host_model_binding::HostModelAttestation {
                authority: "zeron".into(),
                reference: "sha256:zeron".into(),
            },
            fallback_policy: "deny".into(),
            fallback_reason: None,
            requested_model: Some("openrouter/qwen3-coder".into()),
            effective_model: "openrouter/qwen3-coder".into(),
            schema: super::super::host_model_binding::HOST_MODEL_BINDING_SCHEMA_V1.into(),
        };
        assert!(binding_matches_run(&zeron, "zeron_desktop", &json!({})));
        assert!(binding_matches_run(&zeron, "openrouter", &json!({})));
        assert!(!binding_matches_run(&zeron, "omp", &json!({})));
    }

    #[test]
    fn company_fallback_is_not_an_attended_host_handoff() {
        let fallback = HostModelBinding::company_adopted_fallback("ollama/qwen2.5:1.5b")
            .expect("valid company fallback");
        assert!(binding_matches_run(
            &fallback,
            "hsm",
            &json!({"execution_mode":"worker"})
        ));
        assert!(!binding_matches_run(
            &fallback,
            "claude_harness",
            &json!({})
        ));
        assert!(!binding_matches_run(
            &fallback,
            "claude_harness",
            &json!({"execution_mode":"pending"})
        ));
    }
}
