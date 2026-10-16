//! Reviewer resolution of memory contradictions, and the validity annotations
//! memory search attaches to each hit. Nested under company_memory so every
//! mutation uses its authority guard.
//!
//! Admission links a conflicting write to the claim it conflicts with by a
//! `contradicts` edge and keeps both current. Until a human owner or admin
//! resolves the pair, recall marks both claims `contested_with` each other.
//! Resolution either records that both hold (`compatible`) or supersedes one
//! with the other, stating what the supersession means (`change` at an
//! effective time, `correction`, or unspecified), exactly as admission would.

use super::*;
use crate::company_os::memory_arbitrator::{
    contested_ids, supersedes_edge_metadata, unresolved_contradictions, SupersessionIntent,
};

type ApiError = (StatusCode, Json<Value>);

pub(super) fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/memory-contradictions",
            get(list_contradictions),
        )
        .route(
            "/api/company/companies/:company_id/memory-contradictions/resolve",
            post(resolve_contradiction),
        )
}

#[derive(sqlx::FromRow, Serialize)]
struct ContradictionRow {
    edge_id: Uuid,
    newer_memory_id: Uuid,
    newer_title: String,
    older_memory_id: Uuid,
    older_title: String,
    created_at: DateTime<Utc>,
}

/// Unresolved contradictions between two current memories, oldest first.
async fn list_contradictions(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let pool = st.company_db.as_ref().ok_or_else(no_db)?;
    super::super::http_ops::require_company_member_read_principal(pool, company_id, &headers)
        .await?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(db_err_json)?;
    let rows: Vec<ContradictionRow> = sqlx::query_as(
        r#"SELECT edge.id AS edge_id,
                  newer.id AS newer_memory_id, newer.title AS newer_title,
                  older.id AS older_memory_id, older.title AS older_title,
                  edge.created_at
             FROM memory_edges AS edge
             JOIN company_memory_entries AS newer
               ON newer.company_id = edge.company_id AND newer.id = edge.from_memory_id
             JOIN company_memory_entries AS older
               ON older.company_id = edge.company_id AND older.id = edge.to_memory_id
            WHERE edge.company_id = $1
              AND edge.relation_type = 'contradicts'
              AND NOT (edge.metadata ? 'resolution')
              AND newer.is_latest AND older.is_latest
            ORDER BY edge.created_at, edge.id
            LIMIT 200"#,
    )
    .bind(company_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(db_err_json)?;
    tx.commit().await.map_err(db_err_json)?;
    Ok(Json(json!({ "contradictions": rows })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ResolveBody {
    /// The two contradicting memories, in either order.
    memory_ids: [Uuid; 2],
    /// `compatible` (both hold) or `supersede` (one replaces the other).
    resolution: String,
    /// With `supersede`: which of the two stays current.
    #[serde(default)]
    keep_memory_id: Option<Uuid>,
    /// With `supersede`: what the replacement means for the other's validity.
    #[serde(default)]
    supersession: Option<SupersessionIntent>,
}

async fn resolve_contradiction(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<ResolveBody>,
) -> Result<Json<Value>, ApiError> {
    let pool = st.company_db.as_ref().ok_or_else(no_db)?;
    let result = resolve_contradiction_tx(pool, company_id, &headers, body).await;
    if let Err(refused) = &result {
        record_refusal(
            pool,
            company_id,
            "memory_contradiction_resolution_refused",
            "memory_edge",
            &company_id.to_string(),
            refused,
        )
        .await;
    }
    result
}

fn refusal(status: StatusCode, message: &str) -> ApiError {
    (status, Json(json!({ "error": message })))
}

/// Contradiction decisions (resolving a pair, or deleting the edge that
/// records it) belong to an attested human owner or admin: a principal token
/// whose holder the review ledger attests as a live human.
pub(super) async fn require_human_reviewer(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    actor: &str,
    governance: &Value,
    action: &str,
) -> Result<(), ApiError> {
    if governance["auth_mode"] != "principal_token" {
        return Err(refusal(
            StatusCode::FORBIDDEN,
            &format!("{action} requires an authenticated principal token"),
        ));
    }
    let token_id = governance["principal_token_id"]
        .as_str()
        .and_then(|id| Uuid::parse_str(id).ok())
        .ok_or_else(|| refusal(StatusCode::FORBIDDEN, "reviewer principal identity missing"))?;
    crate::company_os::review_delivery_store::require_human_owner_admin(
        tx, company_id, token_id, actor, action,
    )
    .await
    .map_err(|message| refusal(StatusCode::FORBIDDEN, &message))
}

/// Refusal evidence, written outside the transaction the refusal rolled back.
pub(super) async fn record_refusal(
    pool: &PgPool,
    company_id: Uuid,
    action: &str,
    subject_type: &str,
    subject_id: &str,
    (status, Json(payload)): &ApiError,
) {
    let insert_result = sqlx::query(
        "INSERT INTO governance_events(company_id,actor,action,subject_type,subject_id,payload,severity,origin)
         VALUES($1,'memory_review',$2,$3,$4,$5,'warning','system')",
    )
    .bind(company_id)
    .bind(action)
    .bind(subject_type)
    .bind(subject_id)
    .bind(json!({"status": status.as_u16(), "refusal": payload}))
    .execute(pool)
    .await;
    if let Err(error) = insert_result {
        tracing::warn!(%company_id, %error, action, "contradiction refusal receipt append failed");
    }
}

/// Whether two memories have a contradiction no reviewer has resolved.
pub(super) async fn unresolved_between(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    first: Uuid,
    second: Uuid,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        r#"SELECT EXISTS (
               SELECT 1 FROM memory_edges
                WHERE company_id = $1 AND relation_type = 'contradicts'
                  AND NOT (metadata ? 'resolution')
                  AND ((from_memory_id = $2 AND to_memory_id = $3)
                    OR (from_memory_id = $3 AND to_memory_id = $2)))"#,
    )
    .bind(company_id)
    .bind(first)
    .bind(second)
    .fetch_one(&mut **tx)
    .await
}

async fn resolve_contradiction_tx(
    pool: &PgPool,
    company_id: Uuid,
    headers: &HeaderMap,
    body: ResolveBody,
) -> Result<Json<Value>, ApiError> {
    let [first, second] = body.memory_ids;
    if first == second {
        return Err(refusal(
            StatusCode::BAD_REQUEST,
            "memory_ids must name two different memories",
        ));
    }
    let kept =
        match body.resolution.as_str() {
            "compatible" if body.keep_memory_id.is_none() && body.supersession.is_none() => None,
            "compatible" => return Err(refusal(
                StatusCode::BAD_REQUEST,
                "a compatible resolution keeps both memories; omit keep_memory_id and supersession",
            )),
            "supersede" => match body.keep_memory_id {
                Some(keep) if keep == first => Some((first, second)),
                Some(keep) if keep == second => Some((second, first)),
                _ => {
                    return Err(refusal(
                        StatusCode::BAD_REQUEST,
                        "supersede requires keep_memory_id naming one of memory_ids",
                    ))
                }
            },
            _ => {
                return Err(refusal(
                    StatusCode::BAD_REQUEST,
                    "resolution must be compatible or supersede",
                ))
            }
        };

    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(db_err_json)?;
    let (actor, governance) = memory_mutation_guard_tx(&mut tx, company_id, headers, "").await?;
    require_human_reviewer(
        &mut tx,
        company_id,
        &actor,
        &governance,
        "memory contradiction resolution",
    )
    .await?;

    let edge_ids: Vec<Uuid> = sqlx::query_scalar(
        r#"SELECT id FROM memory_edges
            WHERE company_id = $1 AND relation_type = 'contradicts'
              AND NOT (metadata ? 'resolution')
              AND ((from_memory_id = $2 AND to_memory_id = $3)
                OR (from_memory_id = $3 AND to_memory_id = $2))
            ORDER BY created_at, id
            FOR UPDATE"#,
    )
    .bind(company_id)
    .bind(first)
    .bind(second)
    .fetch_all(&mut *tx)
    .await
    .map_err(db_err_json)?;
    if edge_ids.is_empty() {
        return Err(refusal(
            StatusCode::NOT_FOUND,
            "no unresolved contradiction links these memories",
        ));
    }
    let current: Vec<(Uuid, Option<String>)> = sqlx::query_as(
        r#"SELECT id, written_by FROM company_memory_entries
            WHERE company_id = $1 AND id = ANY($2) AND is_latest
            ORDER BY id
            FOR UPDATE"#,
    )
    .bind(company_id)
    .bind(vec![first, second])
    .fetch_all(&mut *tx)
    .await
    .map_err(db_err_json)?;
    if current.len() != 2 {
        return Err(refusal(
            StatusCode::CONFLICT,
            "both memories must still be current to resolve their contradiction",
        ));
    }

    let mut superseded = None;
    if let Some((keep, replace)) = kept {
        // A reviewer may not settle a contradiction in favour of their own claim.
        let keep_author = current
            .iter()
            .find(|(id, _)| *id == keep)
            .and_then(|(_, written_by)| written_by.as_deref());
        if keep_author == Some(actor.as_str()) {
            return Err(refusal(
                StatusCode::FORBIDDEN,
                "a reviewer cannot resolve a contradiction in favour of their own memory",
            ));
        }
        let effective_at = match &body.supersession {
            Some(SupersessionIntent::Change { effective_at }) => Some(*effective_at),
            _ => None,
        };
        sqlx::query(
            r#"UPDATE company_memory_entries
                  SET is_latest = false,
                      valid_to = CASE
                          WHEN $3::timestamptz IS NOT NULL
                               AND (valid_to IS NULL OR valid_to > $3::timestamptz)
                          THEN $3::timestamptz
                          ELSE valid_to
                      END,
                      updated_at = NOW()
                WHERE company_id = $1 AND id = $2"#,
        )
        .bind(company_id)
        .bind(replace)
        .bind(effective_at)
        .execute(&mut *tx)
        .await
        .map_err(db_err_json)?;
        // The kept memory starts holding at the change, unless it is verified:
        // verified content, valid_from included, only changes by review.
        sqlx::query(
            r#"UPDATE company_memory_entries
                  SET valid_from = $3::timestamptz, updated_at = NOW()
                WHERE company_id = $1 AND id = $2
                  AND $3::timestamptz IS NOT NULL AND valid_from IS NULL
                  AND NOT EXISTS (SELECT 1 FROM memory_revs
                                   WHERE company_id = $1 AND memory_id = $2)"#,
        )
        .bind(company_id)
        .bind(keep)
        .bind(effective_at)
        .execute(&mut *tx)
        .await
        .map_err(db_err_json)?;
        sqlx::query(
            r#"INSERT INTO memory_edges (
                   company_id, from_memory_id, to_memory_id, relation_type, confidence, metadata)
               VALUES ($1, $2, $3, 'supersedes', 1.0, $4)
               ON CONFLICT (from_memory_id, to_memory_id, relation_type)
               DO UPDATE SET metadata = EXCLUDED.metadata"#,
        )
        .bind(company_id)
        .bind(keep)
        .bind(replace)
        .bind(SqlxJson(supersedes_edge_metadata(
            "contradiction_resolution",
            body.supersession.as_ref(),
        )))
        .execute(&mut *tx)
        .await
        .map_err(db_err_json)?;
        superseded = Some(replace);
    }

    let resolution = if kept.is_some() {
        "superseded"
    } else {
        "compatible"
    };
    let kept_memory_id = kept.map(|(keep, _)| keep);
    sqlx::query(
        r#"UPDATE memory_edges
              SET metadata = metadata || jsonb_build_object(
                      'resolution', $3::text,
                      'resolved_by', $4::text,
                      'resolved_at', to_char(clock_timestamp() AT TIME ZONE 'UTC',
                                             'YYYY-MM-DD"T"HH24:MI:SS.US"Z"'))
                  || CASE WHEN $5::uuid IS NULL THEN '{}'::jsonb
                          ELSE jsonb_build_object('kept_memory_id', $5::uuid) END
            WHERE company_id = $1 AND id = ANY($2)"#,
    )
    .bind(company_id)
    .bind(&edge_ids)
    .bind(resolution)
    .bind(&actor)
    .bind(kept_memory_id)
    .execute(&mut *tx)
    .await
    .map_err(db_err_json)?;

    let payload = json!({
        "edge_ids": edge_ids,
        "resolution": resolution,
        "kept_memory_id": kept_memory_id,
        "superseded_memory_id": superseded,
        "supersession": body.supersession,
    });
    write_memory_governance_receipt(
        &mut tx,
        company_id,
        &actor,
        "memory_contradiction_resolved",
        "memory_edge",
        edge_ids[0],
        payload.clone(),
        &governance,
    )
    .await
    .map_err(db_err_json)?;
    tx.commit().await.map_err(db_err_json)?;
    Ok(Json(payload))
}

/// Adds `contested_with` to every search hit, and on an explicit as-of search
/// (`valid_at` given) the hit's `validity_basis`:
/// - `current`: the latest version;
/// - `valid_time`: superseded, and the end that applies is a stated valid time
///   (the row's own `valid_to` or a change's `effective_at`);
/// - `system_time_fallback`: superseded without an effective time, so it is
///   taken to end when its successor was recorded.
pub(super) async fn annotate_validity(
    pool: &PgPool,
    company_id: Uuid,
    mut rows: Vec<Value>,
    valid_at: Option<DateTime<Utc>>,
) -> Result<Vec<Value>, sqlx::Error> {
    let ids: Vec<Uuid> = rows
        .iter()
        .filter_map(|row| row.get("id").and_then(Value::as_str))
        .filter_map(|id| Uuid::parse_str(id).ok())
        .collect();
    if ids.is_empty() {
        return Ok(rows);
    }
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id).await?;
    let contested = unresolved_contradictions(&mut *tx, company_id, &ids).await?;
    let bases: Vec<(Uuid, String)> = if valid_at.is_some() {
        sqlx::query_as(
            r#"SELECT m.id,
                      CASE
                          WHEN m.is_latest THEN 'current'
                          WHEN fallback.ends IS NOT NULL
                               AND (m.valid_to IS NULL OR fallback.ends < m.valid_to)
                               AND (stated.ends IS NULL OR fallback.ends < stated.ends)
                          THEN 'system_time_fallback'
                          ELSE 'valid_time'
                      END
                 FROM company_memory_entries AS m
                 LEFT JOIN LATERAL (
                     SELECT min((edge.metadata->>'effective_at')::timestamptz) AS ends
                       FROM memory_edges AS edge
                      WHERE edge.company_id = m.company_id AND edge.to_memory_id = m.id
                        AND edge.relation_type = 'supersedes'
                        AND edge.metadata->>'supersession' = 'change'
                        AND edge.metadata ? 'effective_at') AS stated ON TRUE
                 LEFT JOIN LATERAL (
                     SELECT min(successor.created_at) AS ends
                       FROM memory_edges AS edge
                       JOIN company_memory_entries AS successor
                         ON successor.company_id = edge.company_id
                        AND successor.id = edge.from_memory_id
                      WHERE edge.company_id = m.company_id AND edge.to_memory_id = m.id
                        AND edge.relation_type = 'supersedes'
                        AND NOT (edge.metadata->>'supersession' = 'change'
                                 AND edge.metadata ? 'effective_at')) AS fallback ON TRUE
                WHERE m.company_id = $1 AND m.id = ANY($2)"#,
        )
        .bind(company_id)
        .bind(&ids)
        .fetch_all(&mut *tx)
        .await?
    } else {
        Vec::new()
    };
    tx.commit().await?;
    for row in &mut rows {
        let Some(id) = row
            .get("id")
            .and_then(Value::as_str)
            .and_then(|id| Uuid::parse_str(id).ok())
        else {
            continue;
        };
        row["contested_with"] = json!(contested_ids(&contested, id));
        if let Some((_, basis)) = bases.iter().find(|(basis_id, _)| *basis_id == id) {
            row["validity_basis"] = json!(basis);
        }
    }
    Ok(rows)
}

#[cfg(test)]
#[path = "memory_contradictions_tests.rs"]
mod tests;
