//! Commit-safe, redacted, paginated world event history for durable memory.
use super::*;
#[derive(Deserialize)]
pub(super) struct Cursor {
    #[serde(default)]
    after: i64,
    #[serde(default = "batch_size")]
    limit: i64,
}
pub(super) async fn list(
    State(st): State<ConsoleState>,
    Path(c): Path<Uuid>,
    h: HeaderMap,
    Query(q): Query<Cursor>,
) -> Result<Json<Value>, ApiError> {
    let mut tx = read_tx(pool(&st)?, c, &h).await?;
    let limit = q.limit.clamp(1, 100);
    let rows=sqlx::query("SELECT p.sequence,e.id,e.kind,e.name,e.version_id,e.actor,e.actor_kind,e.payload,e.created_at FROM company_world_projection p JOIN company_world_events e ON e.company_id=p.company_id AND e.id=p.source_event_id WHERE p.company_id=$1 AND p.sequence>$2 ORDER BY p.sequence LIMIT $3").bind(c).bind(q.after.max(0)).bind(limit+1).fetch_all(&mut *tx).await.map_err(db)?;
    let has_more = rows.len() > limit as usize;
    let mut cursor = q.after.max(0);
    let mut entries = Vec::new();
    for row in rows.into_iter().take(limit as usize) {
        cursor = row.get("sequence");
        entries.push(json!({"sequence":cursor,"id":row.get::<Uuid,_>("id"),"kind":row.get::<String,_>("kind"),"name":row.get::<String,_>("name"),"version_id":row.get::<Option<Uuid>,_>("version_id"),"actor":row.get::<String,_>("actor"),"actor_kind":row.get::<String,_>("actor_kind"),"payload":redact(row.get("payload")),"created_at":row.get::<chrono::DateTime<chrono::Utc>,_>("created_at")}));
    }
    tx.commit().await.map_err(db)?;
    Ok(Json(
        json!({"entries":entries,"cursor":cursor,"has_more":has_more,"gap":false}),
    ))
}

fn redact(payload: Value) -> Value {
    let mut p = public_event_payload(payload);
    if let Some(o) = p.as_object_mut() {
        o.remove("args");
        o.remove("expression");
        if let Some(error) = o.get_mut("error").and_then(Value::as_object_mut) {
            error.remove("data");
            error.remove("message");
        }
    }
    p
}
