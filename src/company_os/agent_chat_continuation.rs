//! Server-authored, attenuated authority for completed-tool continuations.
//! A stored token reference is usable only with the original system receipt;
//! this module never accepts authority from chat input or manufactures a bearer.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use super::host_model_binding::HostModelBinding;
use super::http_ops::{VerifiedTurnContext, verified_turn_context_from_governance};
use super::work_package_governance::SCOPE_TOOLS;

const ACTION: &str = "authored_agent_chat_continuation_authority_sealed";
const SCHEMA: &str = "hsm.company_os.agent_chat_continuation_authority.v1";

#[derive(Serialize, Deserialize)]
struct SealedAuthority {
    schema: String,
    company_id: Uuid,
    run_id: Uuid,
    thread_id: Uuid,
    actor: String,
    principal_id: Uuid,
    token_id: Uuid,
    token_expires_at: Option<DateTime<Utc>>,
    scopes: Vec<String>,
    governance: Value,
    host_model_binding: HostModelBinding,
    sealed_at: DateTime<Utc>,
}

pub(crate) struct ContinuationAuthority {
    pub actor: String,
    pub context: VerifiedTurnContext,
    pub binding: HostModelBinding,
    pub source_run_id: Uuid,
}

fn invalid(reason: impl Into<String>) -> sqlx::Error {
    sqlx::Error::Protocol(reason.into())
}

fn validate_sealed_authority_snapshot(
    sealed: &SealedAuthority,
    stored_digest: &str,
    company_id: Uuid,
    source_run_id: Uuid,
    thread_id: Uuid,
    database_now: DateTime<Utc>,
) -> Result<(), sqlx::Error> {
    let value = serde_json::to_value(sealed).map_err(|error| invalid(error.to_string()))?;
    let digest = hsm_api_contract::canonical_input_digest(&value);
    if stored_digest != digest {
        return Err(invalid("continuation authority digest mismatch"));
    }
    if sealed.schema != SCHEMA
        || sealed.company_id != company_id
        || sealed.run_id != source_run_id
        || sealed.thread_id != thread_id
        || sealed
            .token_expires_at
            .is_some_and(|expiry| expiry <= database_now)
    {
        return Err(invalid(
            "continuation authority binding or original expiry invalid",
        ));
    }
    Ok(())
}

fn validate_principal_snapshot(
    sealed_principal_id: Uuid,
    current_principal_id: Option<Uuid>,
) -> Result<(), sqlx::Error> {
    if current_principal_id != Some(sealed_principal_id) {
        return Err(invalid(
            "continuation principal revoked, expired or changed",
        ));
    }
    Ok(())
}

fn attenuate_scopes(current_scopes: &mut Vec<String>, sealed_scopes: &[String]) {
    current_scopes.retain(|scope| sealed_scopes.contains(scope));
}

/// Called inside the original run-start transaction after HTTP admission.
/// Unsupported principal kinds retain interactive obtain, without acquiring
/// a new unattended grant simply because they have a thread or a bearer.
pub(crate) async fn seal_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    run_id: Uuid,
    thread_id: Uuid,
    actor: &str,
    context: &VerifiedTurnContext,
    binding: &HostModelBinding,
) -> Result<(), sqlx::Error> {
    let Some(token_id) = context
        .principal
        .token_id
        .as_deref()
        .and_then(|id| Uuid::parse_str(id).ok())
    else {
        return Ok(());
    };
    if context
        .governance
        .pointer("/identity/actor_kind")
        .and_then(Value::as_str)
        != Some("registered_agent")
        || !context
            .principal
            .scopes
            .iter()
            .any(|scope| scope == SCOPE_TOOLS)
    {
        return Ok(());
    }
    let principal_id: Option<Uuid> =
        sqlx::query_scalar("SELECT company_principal_agent_lock($1,$2,$3)")
            .bind(company_id)
            .bind(token_id)
            .bind(actor)
            .fetch_one(&mut **tx)
            .await?;
    let Some(principal_id) = principal_id else {
        return Err(invalid("continuation principal expired during admission"));
    };
    let mut token_expires_at: Option<DateTime<Utc>> = sqlx::query_scalar(
        "SELECT expires_at FROM company_principal_tokens WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(token_id)
    .fetch_one(&mut **tx)
    .await?;
    if let Some(parent_expiry) = context
        .governance
        .get("continuation_token_expires_at")
        .filter(|value| !value.is_null())
    {
        let parent_expiry: DateTime<Utc> =
            serde_json::from_value(parent_expiry.clone()).map_err(|e| invalid(e.to_string()))?;
        token_expires_at =
            Some(token_expires_at.map_or(parent_expiry, |current| current.min(parent_expiry)));
    }
    let database_now: DateTime<Utc> = sqlx::query_scalar("SELECT clock_timestamp()")
        .fetch_one(&mut **tx)
        .await?;
    if token_expires_at.is_some_and(|expiry| expiry <= database_now) {
        return Err(invalid("continuation original token expiry elapsed"));
    }
    let current_governance = super::work_package_governance::governance_context_tx(
        tx,
        company_id,
        actor,
        SCOPE_TOOLS,
        None,
    )
    .await?;
    if current_governance["identity"] != context.governance["identity"]
        || current_governance["delegation"] != context.governance["delegation"]
    {
        return Err(invalid("continuation authority changed before run start"));
    }
    let mut scopes = context.principal.scopes.clone();
    scopes.sort();
    scopes.dedup();
    let authority = SealedAuthority {
        schema: SCHEMA.into(),
        company_id,
        run_id,
        thread_id,
        actor: actor.into(),
        principal_id,
        token_id,
        token_expires_at,
        scopes,
        governance: context.governance.clone(),
        host_model_binding: binding.clone(),
        sealed_at: Utc::now(),
    };
    let value = serde_json::to_value(authority).map_err(|e| invalid(e.to_string()))?;
    let digest = hsm_api_contract::canonical_input_digest(&value);
    super::system_receipts::insert_tx(
        tx,
        company_id,
        actor,
        ACTION,
        "agent_run",
        &run_id.to_string(),
        json!({"authority":value,"digest":digest}),
        "info",
    )
    .await?;
    Ok(())
}

/// Revalidate current identity and policy by immutable reference, then
/// intersect with the original scope ceiling. Called under the parent run
/// lock before any queued input is claimed or any model dispatch is admitted.
pub(crate) async fn revalidate_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    source_run_id: Uuid,
    thread_id: Uuid,
) -> Result<ContinuationAuthority, sqlx::Error> {
    super::http_api::lock_mutation_authority_tx(tx, company_id, SCOPE_TOOLS)
        .await
        .map_err(|(_, body)| invalid(body.0.to_string()))?;
    let receipts: Vec<Value> = sqlx::query_scalar(
        "SELECT payload FROM governance_events WHERE company_id=$1 AND action=$2
         AND subject_type='agent_run' AND subject_id=$3 AND origin='system' LIMIT 2",
    )
    .bind(company_id)
    .bind(ACTION)
    .bind(source_run_id.to_string())
    .fetch_all(&mut **tx)
    .await?;
    if receipts.len() != 1 {
        return Err(invalid(
            "continuation requires one sealed authority receipt",
        ));
    }
    let value = &receipts[0]["authority"];
    let sealed: SealedAuthority =
        serde_json::from_value(value.clone()).map_err(|e| invalid(e.to_string()))?;
    let database_now: DateTime<Utc> = sqlx::query_scalar("SELECT clock_timestamp()")
        .fetch_one(&mut **tx)
        .await?;
    validate_sealed_authority_snapshot(
        &sealed,
        receipts[0]["digest"].as_str().unwrap_or_default(),
        company_id,
        source_run_id,
        thread_id,
        database_now,
    )?;
    if let Some(expiry) = sealed
        .governance
        .pointer("/delegation/expires_at")
        .and_then(Value::as_str)
    {
        let valid: bool = sqlx::query_scalar("SELECT clock_timestamp() < $1::text::timestamptz")
            .bind(expiry)
            .fetch_one(&mut **tx)
            .await?;
        if !valid {
            return Err(invalid("original continuation delegation expired"));
        }
    }
    let principal_id: Option<Uuid> =
        sqlx::query_scalar("SELECT company_principal_agent_lock($1,$2,$3)")
            .bind(company_id)
            .bind(sealed.token_id)
            .bind(&sealed.actor)
            .fetch_one(&mut **tx)
            .await?;
    validate_principal_snapshot(sealed.principal_id, principal_id)?;
    let governance = super::work_package_governance::governance_context_tx(
        tx,
        company_id,
        &sealed.actor,
        SCOPE_TOOLS,
        Some(
            &json!({"auth_mode":"principal_token_reference","principal_token_id":sealed.token_id,
            "authenticated_principal":sealed.actor,"source_run_id":source_run_id}),
        ),
    )
    .await?;
    if governance["identity"] != sealed.governance["identity"]
        || governance["delegation"] != sealed.governance["delegation"]
    {
        return Err(invalid(
            "continuation identity or delegation authority changed",
        ));
    }
    let mut context =
        verified_turn_context_from_governance(&sealed.actor, &governance, false, true);
    context.governance["continuation_token_expires_at"] = json!(sealed.token_expires_at);
    attenuate_scopes(&mut context.principal.scopes, &sealed.scopes);
    if !context
        .principal
        .scopes
        .iter()
        .any(|scope| scope == SCOPE_TOOLS)
    {
        return Err(invalid("continuation no longer has tool scope"));
    }
    sealed
        .host_model_binding
        .validate_for_event()
        .map_err(invalid)?;
    let active: Option<String> =
        sqlx::query_scalar("SELECT model_id FROM company_active_model WHERE company_id=$1")
            .bind(company_id)
            .fetch_optional(&mut **tx)
            .await?;
    let current = active
        .as_deref()
        .ok_or_else(|| invalid("continuation company model missing"))
        .and_then(|model| HostModelBinding::company_adopted_fallback(model).map_err(invalid))?;
    if current != sealed.host_model_binding {
        return Err(invalid("continuation company model authority changed"));
    }
    Ok(ContinuationAuthority {
        actor: sealed.actor,
        context,
        binding: sealed.host_model_binding,
        source_run_id,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;

    fn sealed() -> SealedAuthority {
        SealedAuthority {
            schema: SCHEMA.into(),
            company_id: Uuid::from_u128(1),
            run_id: Uuid::from_u128(2),
            thread_id: Uuid::from_u128(3),
            actor: "agent:alpha".into(),
            principal_id: Uuid::from_u128(4),
            token_id: Uuid::from_u128(5),
            token_expires_at: Some(Utc::now() + Duration::hours(1)),
            scopes: vec![SCOPE_TOOLS.into()],
            governance: json!({"identity":{"actor_kind":"registered_agent"}}),
            host_model_binding: HostModelBinding::company_adopted_fallback("ollama/qwen2.5:1.5b")
                .expect("valid test model binding"),
            sealed_at: Utc::now(),
        }
    }

    fn digest(authority: &SealedAuthority) -> String {
        hsm_api_contract::canonical_input_digest(
            &serde_json::to_value(authority).expect("sealed authority serializes"),
        )
    }

    #[test]
    fn sealed_snapshot_rejects_tampered_digest_and_bindings() {
        let authority = sealed();
        let digest = digest(&authority);
        let now = Utc::now();
        assert!(
            validate_sealed_authority_snapshot(
                &authority,
                &digest,
                authority.company_id,
                authority.run_id,
                authority.thread_id,
                now,
            )
            .is_ok()
        );
        assert!(
            validate_sealed_authority_snapshot(
                &authority,
                "sha256:tampered",
                authority.company_id,
                authority.run_id,
                authority.thread_id,
                now,
            )
            .is_err()
        );
        assert!(
            validate_sealed_authority_snapshot(
                &authority,
                &digest,
                Uuid::from_u128(99),
                authority.run_id,
                authority.thread_id,
                now,
            )
            .is_err()
        );
    }

    #[test]
    fn sealed_snapshot_enforces_original_expiry() {
        let mut authority = sealed();
        authority.token_expires_at = Some(Utc::now() - Duration::seconds(1));
        let digest = digest(&authority);
        assert!(
            validate_sealed_authority_snapshot(
                &authority,
                &digest,
                authority.company_id,
                authority.run_id,
                authority.thread_id,
                Utc::now(),
            )
            .is_err()
        );
    }

    #[test]
    fn continuation_scopes_are_attenuated_to_the_sealed_ceiling() {
        let mut scopes = vec![
            "company_os:tools".to_string(),
            "company_os:memory".to_string(),
        ];
        attenuate_scopes(&mut scopes, &["company_os:tools".to_string()]);
        assert_eq!(scopes, vec!["company_os:tools"]);
    }

    #[test]
    fn revoked_or_changed_principal_is_rejected() {
        let principal_id = Uuid::from_u128(4);
        assert!(validate_principal_snapshot(principal_id, Some(principal_id)).is_ok());
        assert!(validate_principal_snapshot(principal_id, None).is_err());
        assert!(validate_principal_snapshot(principal_id, Some(Uuid::from_u128(9))).is_err());
    }
}
