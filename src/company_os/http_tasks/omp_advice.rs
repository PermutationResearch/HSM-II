use super::{task_db_err, ApiError, TaskRow};
use crate::company_os::{agent_chat_skill_routing, coaching_context};
use serde_json::{json, Value};
use sqlx::PgPool;

// Scope the evidence before ranking. A later correction counts even after an
// independent evaluation has passed. Unknown cost is never treated as zero.
const HISTORY: &str = include_str!("omp_history.sql");

pub(super) async fn advice(pool: &PgPool, task: &TaskRow) -> Result<Value, ApiError> {
    let history: Value = sqlx::query_scalar(HISTORY)
        .bind(task.company_id)
        .bind(task.id)
        .fetch_one(pool)
        .await
        .map_err(task_db_err)?;
    let coaching = coaching_context::promoted_feedback(pool, task.company_id, task.id)
        .await
        .map_err(task_db_err)?;
    let routing = agent_chat_skill_routing::prepare(
        pool,
        task.company_id,
        &task.title,
        &[],
        None,
        Vec::new(),
    )
    .await;
    let skill = routing.prompt_markdown();
    let details = routing.response_json();
    Ok(json!({
        "schema": "company_os.omp_task_advice.v1",
        "company_id": task.company_id,
        "task_id": task.id,
        "history": history,
        "coaching": coaching,
        "guidance": skill,
        "skills": details["loadedSkills"],
    }))
}
