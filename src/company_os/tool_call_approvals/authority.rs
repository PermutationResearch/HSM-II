//! Revalidate the human authority before consuming a one-shot tool grant.

use super::*;

const HUMAN_MEMBERSHIP_REQUIRED: &str = "approval_human_membership_required";

#[derive(Clone, Debug)]
pub(crate) struct HumanDecisionAuthority {
    pub token_id: Uuid,
    pub membership_id: Uuid,
    pub human_identity_id: Uuid,
    pub role: String,
}

/// Return the current membership role only when the decision receipt carries
/// proof from a live, device-authorized human-membership principal.
pub(crate) async fn active_human_decider_authority_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    actor: &str,
    governance: &Value,
) -> Result<Option<HumanDecisionAuthority>, sqlx::Error> {
    human_decider_authority_tx(tx, company_id, actor, governance, true).await
}

/// A standing grant remains valid after the issuance credential naturally
/// expires. Explicit credential revocation and every durable human/device
/// authority check still invalidate it; this cannot authorize a new human write.
pub(crate) async fn standing_grant_issuer_authority_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    actor: &str,
    governance: &Value,
) -> Result<Option<HumanDecisionAuthority>, sqlx::Error> {
    Ok(
        human_decider_authority_tx(tx, company_id, actor, governance, false)
            .await?
            .filter(|authority| {
                super::super::agent_oversight::role_is_owner_or_admin(&authority.role)
            }),
    )
}

async fn human_decider_authority_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    actor: &str,
    governance: &Value,
    require_unexpired_token: bool,
) -> Result<Option<HumanDecisionAuthority>, sqlx::Error> {
    let Some(token_id) = governance
        .get("principal_token_id")
        .and_then(Value::as_str)
        .and_then(|value| Uuid::parse_str(value).ok())
    else {
        return Ok(None);
    };
    if governance
        .get("authenticated_principal")
        .and_then(Value::as_str)
        != Some(actor)
    {
        return Ok(None);
    }

    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut **tx)
        .await?;
    // `authorization` is a reserved word in PostgreSQL and cannot alias a
    // table, so the device authorization is `device_authorization`.
    sqlx::query_as::<_, (Uuid, Uuid, String)>(
        r#"SELECT membership.id, identity.id, membership.role
             FROM company_principal_tokens token
             JOIN company_human_memberships membership
               ON membership.company_id=token.company_id
              AND membership.id=token.principal_id
             JOIN human_identities identity
               ON identity.id=membership.human_identity_id
             JOIN company_device_authorizations device_authorization
               ON device_authorization.company_id=token.company_id
              AND device_authorization.id=token.device_authorization_id
              AND device_authorization.membership_id=membership.id
             JOIN human_devices device
               ON device.id=device_authorization.device_id
              AND device.human_identity_id=membership.human_identity_id
            WHERE token.company_id=$1 AND token.id=$2
              AND token.principal=$3 AND token.principal_kind='human_membership'
              AND token.status='active' AND token.revoked_at IS NULL
              AND (NOT $4 OR token.expires_at IS NULL OR token.expires_at>clock_timestamp())
              AND token.authorization_version=membership.authorization_version
              AND membership.status='active' AND identity.status='active'
              AND device_authorization.status='active'
              AND (device_authorization.expires_at IS NULL OR device_authorization.expires_at>clock_timestamp())
              AND device.status='active'
            LIMIT 1
            FOR SHARE OF token,membership,identity,device_authorization,device"#,
    )
    .bind(company_id)
    .bind(token_id)
    .bind(actor)
    .bind(require_unexpired_token)
    .fetch_optional(&mut **tx)
    .await
    .map(|authority| {
        authority.map(
            |(membership_id, human_identity_id, role)| HumanDecisionAuthority {
                token_id,
                membership_id,
                human_identity_id,
                role,
            },
        )
    })
}

pub(crate) fn human_membership_required() -> (StatusCode, Json<Value>) {
    (
        StatusCode::FORBIDDEN,
        Json(json!({
            "error": "this approval requires an active, device-authorized human membership",
            "code": HUMAN_MEMBERSHIP_REQUIRED,
            "reason_code": HUMAN_MEMBERSHIP_REQUIRED,
        })),
    )
}

pub(crate) async fn approval_decider_authority_from_receipt_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    approval_request_id: Uuid,
    decided_by: &str,
) -> Result<Option<HumanDecisionAuthority>, sqlx::Error> {
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut **tx)
        .await?;
    let governance: Option<SqlxJson<Value>> = sqlx::query_scalar(
        r#"SELECT payload->'governance'
             FROM governance_events
            WHERE company_id=$1 AND subject_id=$2
              AND ((action='tool_call_approval_granted'
                    AND subject_type='tool_call_approval')
                   OR (action='company_approval_decision'
                       AND subject_type='company_approval_request'))
            ORDER BY created_at DESC
            LIMIT 1"#,
    )
    .bind(company_id)
    .bind(approval_request_id.to_string())
    .fetch_optional(&mut **tx)
    .await?;
    let Some(governance) = governance else {
        return Ok(None);
    };
    active_human_decider_authority_tx(tx, company_id, decided_by, &governance.0).await
}

pub(crate) async fn native_action_decider_authority_from_receipt_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    approval_request_id: Uuid,
    decided_by: &str,
) -> Result<Option<HumanDecisionAuthority>, sqlx::Error> {
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut **tx)
        .await?;
    let governance: Option<SqlxJson<Value>> = sqlx::query_scalar(
        r#"SELECT payload->'governance'
             FROM governance_events
            WHERE company_id=$1 AND action='native_action_grant_issued'
              AND subject_type='run_capability_action'
              AND payload->>'approval_request_id'=$2
              AND actor=$3
            ORDER BY created_at DESC,id DESC
            LIMIT 1"#,
    )
    .bind(company_id)
    .bind(approval_request_id.to_string())
    .bind(decided_by)
    .fetch_optional(&mut **tx)
    .await?;
    let Some(governance) = governance else {
        return Ok(None);
    };
    active_human_decider_authority_tx(tx, company_id, decided_by, &governance.0).await
}

pub(super) async fn revalidate_grant_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    requester: &str,
    approval_key: &str,
    effect_class: &str,
    grant: &sqlx::postgres::PgRow,
) -> Result<bool, sqlx::Error> {
    let decided_by: String = grant.get("decided_by");
    let approval_request_id: Uuid = grant.get("id");
    let request_payload: SqlxJson<Value> = grant.get("request_payload");
    let authority = approval_decider_authority_from_receipt_tx(
        tx,
        company_id,
        approval_request_id,
        &decided_by,
    )
    .await?;
    let mut effective_payload = request_payload.0.clone();
    let current_class = effective_payload
        .get("effect_class")
        .and_then(Value::as_str);
    let derived_required =
        super::super::agent_oversight::required_authority_for_effect_class(effect_class);
    let recorded_required = effective_payload
        .get(super::super::agent_oversight::REQUIRED_AUTHORITY_KEY)
        .and_then(Value::as_str);
    let authority_mismatch = current_class != Some(effect_class)
        || (derived_required.is_some() && recorded_required != derived_required);
    if let Some(required) = derived_required {
        effective_payload[super::super::agent_oversight::REQUIRED_AUTHORITY_KEY] =
            Value::String(required.to_string());
    }
    let refusal = if authority_mismatch {
        Some((
            StatusCode::FORBIDDEN,
            Json(json!({
                "error": "approval grant no longer matches the effect authority",
                "code": "approval_effect_authority_changed",
                "reason_code": "approval_effect_authority_changed",
            })),
        ))
    } else {
        match authority.as_ref() {
            None => Some(human_membership_required()),
            Some(authority) => declared_authority_refusal(&authority.role, &effective_payload),
        }
    };
    let Some((status, Json(refusal))) = refusal else {
        return Ok(true);
    };

    // The caller holds the approval-subject lock. Expiration, the refusal
    // receipt, and the replacement request commit together; a receipt error
    // therefore cannot accidentally consume or discard the grant.
    sqlx::query(
        "UPDATE company_approval_requests SET status='expired',updated_at=clock_timestamp() WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(approval_request_id)
    .execute(&mut **tx)
    .await?;
    sqlx::query(
        r#"INSERT INTO governance_events
             (company_id,actor,action,subject_type,subject_id,payload,severity)
           VALUES($1,$2,'tool_call_approval_grant_refused','tool_call_approval',$3,$4,'warning')"#,
    )
    .bind(company_id)
    .bind(requester)
    .bind(approval_request_id.to_string())
    .bind(SqlxJson(json!({
        "schema": DECISION_SCHEMA,
        "approval_request_id": approval_request_id,
        "approval_key": approval_key,
        "decided_by": decided_by,
        "reason_code": refusal["reason_code"].as_str().or_else(|| refusal["code"].as_str()),
        "http_status": status.as_u16(),
        "phase": "consume",
        "requires_fresh_approval": true,
    })))
    .execute(&mut **tx)
    .await?;
    Ok(false)
}

pub(crate) fn declared_authority_refusal(
    role: &str,
    request_payload: &Value,
) -> Option<(StatusCode, Json<Value>)> {
    let Some(declared) = request_payload.get(super::super::agent_oversight::REQUIRED_AUTHORITY_KEY)
    else {
        return None;
    };
    match declared.as_str().map(str::trim) {
        Some(authority) if authority.eq_ignore_ascii_case("owner") => {
            if role.eq_ignore_ascii_case("owner") {
                None
            } else {
                Some(super::super::agent_oversight::owner_required(
                    "deciding this approval",
                ))
            }
        }
        Some(authority)
            if authority
                .eq_ignore_ascii_case(super::super::agent_oversight::OWNER_OR_ADMIN_AUTHORITY) =>
        {
            if super::super::agent_oversight::role_is_owner_or_admin(role) {
                None
            } else {
                Some((
                    StatusCode::FORBIDDEN,
                    Json(json!({
                        "error": "an owner or admin must decide this approval",
                        "code": "approval_owner_or_admin_required",
                        "reason_code": "approval_owner_or_admin_required",
                    })),
                ))
            }
        }
        _ => Some((
            StatusCode::FORBIDDEN,
            Json(json!({
                "error": "approval declares an unknown required authority",
                "code": "approval_authority_unknown",
                "reason_code": "approval_authority_unknown",
            })),
        )),
    }
}
