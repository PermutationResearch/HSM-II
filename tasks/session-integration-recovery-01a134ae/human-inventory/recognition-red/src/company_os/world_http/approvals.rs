//! Human review inbox for exact world calls, without private undo history.
use super::*;

pub(super) async fn list(
    State(state): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let mut tx = read_tx(pool(&state)?, company_id, &headers).await?;
    let principal = principal_tx(&mut tx, company_id, &headers).await?;
    let governance =
        json!({"principal_token_id":principal.token_id,"authenticated_principal":principal.actor});
    let authority = super::super::tool_call_approvals::active_human_decider_authority_tx(
        &mut tx,
        company_id,
        &principal.actor,
        &governance,
    )
    .await
    .map_err(db)?
    .ok_or_else(super::super::tool_call_approvals::human_membership_required)?;
    if !super::super::agent_oversight::role_is_owner_or_admin(&authority.role) {
        return Err(refuse(
            StatusCode::FORBIDDEN,
            "approval_owner_or_admin_required",
            "world approval review requires a human owner or admin",
        ));
    }
    let rows = sqlx::query(
        "SELECT id,action_type,subject_id,status,requested_by,created_at,expires_at,request_payload FROM company_approval_requests WHERE company_id=$1 AND ((action_type='tool_call' AND request_payload->>'tool_name'='company_world_call') OR (action_type='native_action' AND request_payload->>'tool_name' IN ('company_world_call','company_os_world_inspect','company_os_world_history','company_os_world_propose','company_os_world_call'))) AND status='pending' AND expires_at>clock_timestamp() ORDER BY created_at,id LIMIT 200",
    ).bind(company_id).fetch_all(&mut *tx).await.map_err(db)?;
    let requests: Vec<Value> = rows.iter().map(|row| {
        let payload: Value = row.get("request_payload");
        let action_type: String = row.get("action_type");
        let native = action_type == "native_action";
        let call = &payload["world_call"];
        let keys: Vec<&Value> = call["write_history"].as_array().into_iter().flatten()
            .filter_map(|entry| entry.get("key")).collect();
        let native_action = if native {
            json!({
                "kind":payload["kind"], "tool_name":payload["tool_name"],
                "targets":payload["targets"], "command":payload["command"],
                "egress_domain":payload["egress_domain"], "risk_score":payload["risk_score"],
                "effect_class":payload["effect_class"], "required_authority":payload["required_authority"]
            })
        } else { Value::Null };
        let world_call = if native {
            json!({"name":payload["tool_name"], "version_id":null, "expression":null, "args":null, "write_keys":[]})
        } else {
            json!({"name":call["name"], "version_id":call["version_id"], "expression":call["expression"], "args":call["args"], "write_keys":keys})
        };
        json!({
            "id":row.get::<Uuid,_>("id"), "action_type":action_type,
            "approval_key":row.get::<String,_>("subject_id"),
            "status":row.get::<String,_>("status"), "requested_by":row.get::<Option<String>,_>("requested_by"),
            "created_at":row.get::<chrono::DateTime<chrono::Utc>,_>("created_at"),
            "expires_at":row.get::<Option<chrono::DateTime<chrono::Utc>>,_>("expires_at"),
            "summary":if native { &payload["ask_reason"] } else { &payload["summary"] },
            "required_authority":payload["required_authority"],
            "run_id":payload["run_id"], "task_id":payload["task_id"],
            "untrusted_input":payload["untrusted_input"],
            "world_call":world_call, "native_action":native_action
        })
    }).collect();
    tx.commit().await.map_err(db)?;
    Ok(Json(json!({"requests":requests})))
}
