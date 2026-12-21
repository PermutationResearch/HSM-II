//! Bounded human-issued authority for reversible world state writes.
use super::*;

pub(super) fn snapshot(heads: &[HeadRow]) -> Value {
    let entries: BTreeMap<_, _> = heads
        .iter()
        .map(|h| (h.name.clone(), h.version_id))
        .collect();
    serde_json::to_value(entries).expect("UUID snapshot serializes")
}

/// Roll back rejected work before writing its refusal in a separate transaction.
/// Receipt append failures are logged by the recorder and never replace the refusal.
async fn finish_human_operation(
    tx: Transaction<'_, Postgres>,
    state: &ConsoleState,
    company_id: Uuid,
    human: &HumanDecider,
    action: &str,
    subject: (&str, String),
    result: Result<Json<Value>, ApiError>,
) -> Result<Json<Value>, ApiError> {
    let result = match result {
        Ok(value) => tx.commit().await.map_err(db).map(|()| value),
        Err(error) => {
            // Await rollback so a separate connection cannot race pending locks.
            let _ = tx.rollback().await;
            Err(error)
        }
    };
    if let Err(error) = &result {
        super::super::http_worker::record_governance_refusal(
            state,
            company_id,
            &human.actor,
            action,
            subject.0,
            subject.1,
            error.0,
            &error.1 .0,
        )
        .await;
    }
    result
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct GrantBody {
    agent_id: Uuid,
    name: String,
    key_prefix: String,
    ttl_seconds: i64,
    call_budget: i64,
    write_budget: i64,
    #[serde(default)]
    expected_snapshot: Option<BTreeMap<String, Uuid>>,
}

fn validate_grant(body: &GrantBody) -> Result<(), ApiError> {
    if body.name.trim().is_empty()
        || body.name.len() > 512
        || body.key_prefix.is_empty()
        || body.key_prefix.len() > 512
        || !(1..=86400).contains(&body.ttl_seconds)
        || !(1..=100000).contains(&body.call_budget)
        || !(1..=1000000).contains(&body.write_budget)
    {
        return Err(refuse(StatusCode::BAD_REQUEST, "invalid_world_grant", "grant requires a definition, nonempty key prefix, 1–86400 second window, and bounded positive call/write budgets"));
    }
    Ok(())
}

pub(super) async fn list_grants(
    State(state): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let mut tx = read_tx(pool(&state)?, company_id, &headers).await?;
    let rows=sqlx::query("SELECT id,agent_id,name,snapshot,key_prefix,expires_at,remaining_calls,remaining_writes,issued_by,revoked_at FROM company_world_call_grants WHERE company_id=$1 ORDER BY created_at DESC LIMIT 200")
        .bind(company_id).fetch_all(&mut *tx).await.map_err(db)?;
    let grants:Vec<Value>=rows.iter().map(|r|json!({"id":r.get::<Uuid,_>("id"),"agent_id":r.get::<Uuid,_>("agent_id"),"name":r.get::<String,_>("name"),"snapshot":r.get::<Value,_>("snapshot"),"key_prefix":r.get::<String,_>("key_prefix"),"expires_at":r.get::<chrono::DateTime<chrono::Utc>,_>("expires_at"),"remaining_calls":r.get::<i64,_>("remaining_calls"),"remaining_writes":r.get::<i64,_>("remaining_writes"),"issued_by":r.get::<String,_>("issued_by"),"revoked_at":r.get::<Option<chrono::DateTime<chrono::Utc>>,_>("revoked_at")})).collect();
    tx.commit().await.map_err(db)?;
    Ok(Json(json!({"grants":grants})))
}

pub(super) async fn issue_grant(
    State(state): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Json(body): Json<GrantBody>,
) -> Result<Json<Value>, ApiError> {
    let (mut tx, human) = human_decision_tx(
        &state,
        pool(&state)?,
        company_id,
        &headers,
        &admission,
        ("world_call_grant", body.name.clone()),
    )
    .await?;
    let result = async {
        validate_grant(&body)?;
        world_lock_tx(&mut tx, company_id).await?;
        let heads = load_heads_tx(&mut tx, company_id).await?;
        if let Some(expected) = &body.expected_snapshot {
            if serde_json::to_value(expected).map_err(db)? != snapshot(&heads) {
                return Err(refuse(StatusCode::CONFLICT, "world_grant_review_stale", "accepted definitions changed since review; refresh and review the new snapshot"));
            }
        }
        if !heads.iter().any(|h| h.name == body.name)
            || effect_of(&heads, &body.name)? != Effect::WritesState
        {
            return Err(refuse(
                StatusCode::BAD_REQUEST,
                "invalid_world_grant",
                "grant must name an active state-writing definition",
            ));
        }
        let agent_exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM company_agents WHERE company_id=$1 AND id=$2 AND status='active')")
            .bind(company_id).bind(body.agent_id).fetch_one(&mut *tx).await.map_err(db)?;
        if !agent_exists {
            return Err(refuse(
                StatusCode::BAD_REQUEST,
                "invalid_world_grant",
                "grant must bind an active company agent",
            ));
        }
        let accepted_snapshot = snapshot(&heads);
        let id: Uuid = sqlx::query_scalar("INSERT INTO company_world_call_grants(company_id,agent_id,name,snapshot,key_prefix,expires_at,remaining_calls,remaining_writes,issued_by,issued_by_membership_id,issued_governance) VALUES($1,$2,$3,$4,$5,clock_timestamp()+make_interval(secs=>$6::double precision),$7,$8,$9,$10,$11) RETURNING id")
            .bind(company_id).bind(body.agent_id).bind(&body.name).bind(&accepted_snapshot).bind(&body.key_prefix)
            .bind(body.ttl_seconds as f64).bind(body.call_budget).bind(body.write_budget).bind(&human.actor).bind(human.membership_id).bind(&human.governance)
            .fetch_one(&mut *tx).await.map_err(db)?;
        let payload = json!({"grant_id":id,"agent_id":body.agent_id,"name":body.name,"snapshot":accepted_snapshot,"key_prefix":body.key_prefix,"ttl_seconds":body.ttl_seconds,"call_budget":body.call_budget,"write_budget":body.write_budget});
        super::super::tool_catalog::record_governed_receipt_tx(
            &mut tx,
            company_id,
            &human.actor,
            "world_call_grant_issued",
            "world_call_grant",
            &id.to_string(),
            payload.clone(),
            &human.governance,
        )
        .await?;
        Ok(Json(payload))
    }
    .await;
    finish_human_operation(
        tx,
        &state,
        company_id,
        &human,
        "world_call_grant_issue_refused",
        ("world_call_grant", body.name.clone()),
        result,
    )
    .await
}

pub(super) async fn revoke_grant(
    State(state): State<ConsoleState>,
    Path((company_id, grant_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
) -> Result<Json<Value>, ApiError> {
    let (mut tx, human) = human_decision_tx(
        &state,
        pool(&state)?,
        company_id,
        &headers,
        &admission,
        ("world_call_grant", grant_id.to_string()),
    )
    .await?;
    let result = async {
        world_lock_tx(&mut tx, company_id).await?;
        let result = sqlx::query("UPDATE company_world_call_grants SET revoked_by=$3,revoked_at=clock_timestamp() WHERE company_id=$1 AND id=$2 AND revoked_at IS NULL")
            .bind(company_id).bind(grant_id).bind(&human.actor).execute(&mut *tx).await.map_err(db)?;
        if result.rows_affected() == 0 {
            return Err(refuse(
                StatusCode::NOT_FOUND,
                "world_grant_not_active",
                "no active grant with that id",
            ));
        }
        let payload = json!({"grant_id":grant_id,"revoked":true});
        super::super::tool_catalog::record_governed_receipt_tx(
            &mut tx,
            company_id,
            &human.actor,
            "world_call_grant_revoked",
            "world_call_grant",
            &grant_id.to_string(),
            payload.clone(),
            &human.governance,
        )
        .await?;
        Ok(Json(payload))
    }
    .await;
    finish_human_operation(
        tx,
        &state,
        company_id,
        &human,
        "world_call_grant_revoke_refused",
        ("world_call_grant", grant_id.to_string()),
        result,
    )
    .await
}

/// Caller owns the world lock; consumption rolls back with the call's writes.
pub(super) async fn consume_grant_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    principal: &WorldPrincipal,
    name: &str,
    heads: &[HeadRow],
    outcome: &CallOutcome,
) -> Result<Option<Uuid>, ApiError> {
    if principal.kind != PrincipalKind::Agent {
        return Ok(None);
    }
    let Some(agent_id) = principal.principal_id else {
        return Ok(None);
    };
    let rows=sqlx::query("SELECT id,key_prefix,remaining_writes,issued_by,issued_by_membership_id,issued_governance FROM company_world_call_grants WHERE company_id=$1 AND agent_id=$2 AND name=$3 AND snapshot=$4 AND revoked_at IS NULL AND expires_at>clock_timestamp() AND remaining_calls>0 ORDER BY expires_at,id FOR UPDATE")
        .bind(company_id).bind(agent_id).bind(name).bind(snapshot(heads)).fetch_all(&mut **tx).await.map_err(db)?;
    for row in rows {
        let issuer: String = row.get("issued_by");
        let authority = super::super::tool_call_approvals::standing_grant_issuer_authority_tx(
            tx,
            company_id,
            &issuer,
            &row.get::<Value, _>("issued_governance"),
        )
        .await
        .map_err(db)?;
        if !authority.is_some_and(|a| {
            a.membership_id == row.get::<Uuid, _>("issued_by_membership_id")
                && super::super::agent_oversight::role_is_owner_or_admin(&a.role)
        }) {
            continue;
        }
        let prefix: String = row.get("key_prefix");
        if !keys_in_scope(&prefix, outcome)
            || row.get::<i64, _>("remaining_writes") < outcome.writes.len() as i64
        {
            continue;
        }
        let id: Uuid = row.get("id");
        let consumed=sqlx::query("UPDATE company_world_call_grants SET remaining_calls=remaining_calls-1,remaining_writes=remaining_writes-$3 WHERE company_id=$1 AND id=$2 AND revoked_at IS NULL AND expires_at>clock_timestamp() AND remaining_calls>0 AND remaining_writes>=$3")
            .bind(company_id).bind(id).bind(outcome.writes.len() as i64).execute(&mut **tx).await.map_err(db)?;
        if consumed.rows_affected() == 1 {
            return Ok(Some(id));
        }
    }
    Ok(None)
}
fn keys_in_scope(prefix: &str, outcome: &CallOutcome) -> bool {
    !prefix.is_empty() && outcome.writes.iter().all(|w| w.key.starts_with(prefix))
}

pub(super) fn write_history(outcome: &CallOutcome, before: &BTreeMap<String, Value>) -> Value {
    json!(outcome.writes.iter().map(|w|json!({"key":w.key,"before_present":before.contains_key(&w.key),"before":before.get(&w.key),"after_present":w.value.is_some(),"after":w.value})).collect::<Vec<_>>())
}

pub(super) fn exact_approval_key(
    company_id: Uuid,
    principal: &WorldPrincipal,
    name: &str,
    expression: Option<&str>,
    heads: &[HeadRow],
    args: &[Value],
    history: &Value,
    context: Option<&super::super::run_capability_actions::VerifiedBoundMcpContext>,
) -> String {
    let mut identity = json!({"company_id":company_id,"principal_id":principal.principal_id,"actor":principal.actor,"name":name,"snapshot":snapshot(heads),"args":args,"writes":history,"run_id":context.map(|c| c.run_id),"task_id":context.and_then(|c| c.task_id)});
    if let Some(expression) = expression {
        identity["expression"] = json!(expression);
    }
    format!(
        "approval:v1:{}",
        sha256_hex(&serde_json::to_vec(&identity).expect("identity serializes"))
    )
}

pub(super) async fn undo_call(
    State(state): State<ConsoleState>,
    Path((company_id, event_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
) -> Result<Json<Value>, ApiError> {
    let (mut tx, human) = human_decision_tx(
        &state,
        pool(&state)?,
        company_id,
        &headers,
        &admission,
        ("world_call", event_id.to_string()),
    )
    .await?;
    let result = async {
        world_lock_tx(&mut tx, company_id).await?;
        let row=sqlx::query("SELECT name,version_id,payload FROM company_world_events WHERE company_id=$1 AND id=$2 AND kind='called'")
            .bind(company_id).bind(event_id).fetch_optional(&mut *tx).await.map_err(db)?
            .ok_or_else(||refuse(StatusCode::NOT_FOUND,"world_call_not_found","no successful call with that id"))?;
        let undone:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM company_world_events WHERE company_id=$1 AND kind='undone' AND payload->>'undo_of'=$2)")
            .bind(company_id).bind(event_id.to_string()).fetch_one(&mut *tx).await.map_err(db)?;
        let current = load_state_tx(&mut tx, company_id).await?;
        let payload: Value = row.get("payload");
        let history = payload["write_history"]
            .as_array()
            .filter(|h| !h.is_empty())
            .ok_or_else(|| {
                refuse(
                    StatusCode::CONFLICT,
                    "world_call_not_reversible",
                    "call has no recorded prior values",
                )
            })?;
        let mut restored = BTreeMap::new();
        let mut conflict = undone;
        for entry in history {
            let key = entry["key"]
                .as_str()
                .ok_or_else(|| db("invalid write history"))?;
            let after = if entry["after_present"] == true {
                Some(&entry["after"])
            } else {
                None
            };
            let changed:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM company_world_events WHERE company_id=$1 AND kind IN ('called','undone') AND id<>$2 AND created_at>=(SELECT created_at FROM company_world_events WHERE company_id=$1 AND id=$2) AND EXISTS(SELECT 1 FROM jsonb_array_elements(COALESCE(payload->'write_history','[]'::jsonb)) w WHERE w->>'key'=$3))")
                .bind(company_id).bind(event_id).bind(key).fetch_one(&mut *tx).await.map_err(db)?;
            conflict |= current.get(key) != after || changed;
            restored.insert(
                key.to_string(),
                if entry["before_present"] == true {
                    Some(entry["before"].clone())
                } else {
                    None
                },
            );
        }
        if conflict {
            let refusal = refuse(
                StatusCode::CONFLICT,
                "world_undo_conflict",
                "call was already undone or a written key changed after this call",
            );
            return Err(refusal);
        }
        let name: String = row.get("name");
        let version_id: Option<Uuid> = row.get("version_id");
        let undo_history=json!(restored.iter().map(|(key,value)|json!({"key":key,"before_present":current.contains_key(key),"before":current.get(key),"after_present":value.is_some(),"after":value})).collect::<Vec<_>>());
        let undo_payload = json!({"undo_of":event_id,"write_history":undo_history});
        let undo_id = insert_event_tx(
            &mut tx,
            company_id,
            "undone",
            &name,
            version_id,
            (&human.actor, PrincipalKind::Human),
            undo_payload.clone(),
        )
        .await?;
        for (key, value) in restored {
            if let Some(value) = value {
                sqlx::query("INSERT INTO company_world_state(company_id,key,value,updated_by,updated_by_event_id) VALUES($1,$2,$3,$4,$5) ON CONFLICT(company_id,key) DO UPDATE SET value=EXCLUDED.value,revision=company_world_state.revision+1,updated_by=EXCLUDED.updated_by,updated_by_event_id=EXCLUDED.updated_by_event_id,updated_at=now()")
                    .bind(company_id).bind(key).bind(value).bind(&human.actor).bind(undo_id).execute(&mut *tx).await.map_err(db)?;
            } else {
                sqlx::query("DELETE FROM company_world_state WHERE company_id=$1 AND key=$2")
                    .bind(company_id)
                    .bind(key)
                    .execute(&mut *tx)
                    .await
                    .map_err(db)?;
            }
        }
        // Restoring a previously valid state may exceed the limit after unrelated keys grew.
        let (key_count, total): (i64, i64) = sqlx::query_as("SELECT count(*), COALESCE(sum(octet_length(value::text)),0)::bigint FROM company_world_state WHERE company_id=$1").bind(company_id).fetch_one(&mut *tx).await.map_err(db)?;
        if total > MAX_STATE_BYTES || key_count > company_os_world::state::MAX_KEYS as i64 {
            return Err(refuse(
                StatusCode::CONFLICT,
                "world_state_full",
                "undo would exceed the world state limit",
            ));
        }
        super::super::tool_catalog::record_governed_receipt_tx(
            &mut tx,
            company_id,
            &human.actor,
            "world_call_undone",
            "world_call",
            &event_id.to_string(),
            public_event_payload(undo_payload),
            &human.governance,
        )
        .await?;
        Ok(Json(json!({"event_id":undo_id,"undo_of":event_id})))
    }
    .await;
    finish_human_operation(
        tx,
        &state,
        company_id,
        &human,
        "world_undo_refused",
        ("world_call", event_id.to_string()),
        result,
    )
    .await
}
