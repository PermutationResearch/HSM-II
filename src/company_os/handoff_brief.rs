//! The run-boundary handoff brief (bead hsm-doctrine-handoff-brief-projection-sive).
//!
//! A shift-change briefing derived entirely from the ledger — what is
//! verified, what is merely asserted, what refused, what was touched, and
//! what decision is pending — never a memo the outgoing agent authors. A
//! self-reported handoff is the "treats its own plan as fact" failure mode;
//! this projection is mechanical: the evidence-class stamp decides whether a
//! note is a fact or an assumption (see `task_evidence`), and the narrating
//! text never does.
//!
//! Read-only, size-bounded, stable-ordered (newest first), schema-stamped as
//! `hsm.company_os.handoff_brief.v1` (registered in
//! `event_schema_registry`). Loadable as successor context.

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::get;
use axum::{Json, Router};
use serde_json::{json, Value};
use sqlx::types::Json as SqlxJson;
use uuid::Uuid;

use crate::console::ConsoleState;

/// Schema identity the brief carries.
pub const HANDOFF_BRIEF_SCHEMA: &str = "hsm.company_os.handoff_brief.v1";

/// List bounds. A brief is a briefing, not an archive; anything beyond the
/// caps stays in the ledger the brief points at.
const MAX_FACTS: usize = 16;
const MAX_ASSUMPTIONS: usize = 16;
const MAX_REFUSALS: usize = 16;
const MAX_ARTIFACTS: usize = 32;
/// Longest note text carried inline, in bytes (UTF-8 safe truncation).
const MAX_TEXT_BYTES: usize = 500;

pub fn router() -> Router<ConsoleState> {
    Router::new().route(
        "/api/company/tasks/:task_id/handoff-brief",
        get(get_handoff_brief),
    )
}

fn truncate_text(text: &str) -> (String, bool) {
    if text.len() <= MAX_TEXT_BYTES {
        return (text.to_string(), false);
    }
    let mut end = MAX_TEXT_BYTES;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    (text[..end].to_string(), true)
}

/// A note is a FACT only when the typed evidence path stamped it: a class
/// other than `unclassified` plus the `validation` object. Everything else —
/// plain prose, unclassified verification, a class string with no stamp — is
/// an ASSUMPTION, whatever its text claims.
fn note_is_validated_fact(note: &Value) -> bool {
    let Some(verification) = note.get("meta").and_then(|m| m.get("verification")) else {
        return false;
    };
    let class = verification.get("class").and_then(Value::as_str);
    class.is_some_and(|c| c != "unclassified")
        && verification.get("validation").is_some_and(Value::is_object)
}

async fn get_handoff_brief(
    State(st): State<ConsoleState>,
    Path(task_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err((
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "error": "company database unavailable" })),
        ));
    };
    let db_err = |error: sqlx::Error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    };
    let mut conn = pool.acquire().await.map_err(db_err)?;
    match build_handoff_brief(&mut conn, task_id)
        .await
        .map_err(db_err)?
    {
        Some(brief) => Ok(Json(brief)),
        None => Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "task not found" })),
        )),
    }
}

/// Build the brief for `task_id` on `conn`. A caller inside a tenant
/// transaction passes `&mut *tx`, so row-level security scopes every read.
/// `None` when the task is not visible.
pub(crate) async fn build_handoff_brief(
    conn: &mut sqlx::PgConnection,
    task_id: Uuid,
) -> Result<Option<Value>, sqlx::Error> {
    let task: Option<(
        Uuid,
        String,
        String,
        bool,
        Option<String>,
        Option<Uuid>,
        SqlxJson<Value>,
    )> = sqlx::query_as(
        r#"SELECT company_id, title, state, requires_human, checked_out_by,
                  blocked_by_task_id, context_notes
             FROM tasks WHERE id = $1"#,
    )
    .bind(task_id)
    .fetch_optional(&mut *conn)
    .await?;
    let Some((
        company_id,
        title,
        state,
        requires_human,
        checked_out_by,
        blocked_by_task_id,
        SqlxJson(notes),
    )) = task
    else {
        return Ok(None);
    };

    let latest_run: Option<(Uuid, String)> = sqlx::query_as(
        r#"SELECT id, status FROM agent_runs
            WHERE company_id=$1 AND task_id=$2
            ORDER BY started_at DESC, id DESC LIMIT 1"#,
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_optional(&mut *conn)
    .await?;

    let refusal_rows: Vec<(String, String, SqlxJson<Value>)> = sqlx::query_as(
        r#"SELECT event_type, created_at::text, payload
             FROM task_events
            WHERE task_id=$1 AND company_id=$2
              AND event_type IN ('evidence_refused','dispatch_refused')
            ORDER BY seq DESC
            LIMIT $3"#,
    )
    .bind(task_id)
    .bind(company_id)
    .bind((MAX_REFUSALS + 1) as i64)
    .fetch_all(&mut *conn)
    .await?;

    // Notes newest-first: the successor reads the recent state of the work
    // before its history, and the caps then keep what matters most.
    let mut facts = Vec::new();
    let mut assumptions = Vec::new();
    let mut artifacts: Vec<String> = Vec::new();
    let mut facts_truncated = false;
    let mut assumptions_truncated = false;
    let mut artifacts_truncated = false;
    for note in notes.as_array().into_iter().flatten().rev() {
        let at = note.get("at").and_then(Value::as_str).unwrap_or("");
        let actor = note.get("actor").and_then(Value::as_str).unwrap_or("");
        let (text, text_truncated) =
            truncate_text(note.get("text").and_then(Value::as_str).unwrap_or(""));
        if note_is_validated_fact(note) {
            let verification = &note["meta"]["verification"];
            let citations = verification
                .get("citations")
                .cloned()
                .unwrap_or(Value::Null);
            if let Some(list) = citations.as_array() {
                for citation in list {
                    if let Some(path) = citation.get("path").and_then(Value::as_str) {
                        if !artifacts.iter().any(|known| known == path) {
                            if artifacts.len() < MAX_ARTIFACTS {
                                artifacts.push(path.to_string());
                            } else {
                                artifacts_truncated = true;
                            }
                        }
                    }
                }
            }
            if facts.len() < MAX_FACTS {
                facts.push(json!({
                    "at": at,
                    "actor": actor,
                    "class": verification.get("class"),
                    "text": text,
                    "text_truncated": text_truncated,
                    "citations": citations,
                }));
            } else {
                facts_truncated = true;
            }
        } else if assumptions.len() < MAX_ASSUMPTIONS {
            assumptions.push(json!({
                "at": at,
                "actor": actor,
                "text": text,
                "text_truncated": text_truncated,
            }));
        } else {
            assumptions_truncated = true;
        }
    }

    let refusals_truncated = refusal_rows.len() > MAX_REFUSALS;
    let refusals: Vec<Value> = refusal_rows
        .into_iter()
        .take(MAX_REFUSALS)
        .map(|(event_type, at, SqlxJson(payload))| {
            json!({
                "at": at,
                "event_type": event_type,
                "code": payload.get("code").or_else(|| payload.get("reason")),
                "phase": payload.get("phase"),
            })
        })
        .collect();

    // Precedence mirrors how an operator would triage: a human gate first,
    // then settlement, then dependency, then a held checkout.
    let next_pending_decision = if requires_human {
        Some("human_approval_required")
    } else if state == "close_pending" {
        Some("terminal_settlement_pending")
    } else if blocked_by_task_id.is_some() {
        Some("blocked_on_dependency")
    } else if checked_out_by.is_some() {
        Some("checkout_held")
    } else {
        None
    };

    Ok(Some(json!({
        "schema": HANDOFF_BRIEF_SCHEMA,
        "task_id": task_id,
        "company_id": company_id,
        "title": title,
        "state": state,
        "boundary": {
            "latest_run_id": latest_run.as_ref().map(|(id, _)| id),
            "latest_run_status": latest_run.as_ref().map(|(_, status)| status),
            "checked_out_by": checked_out_by,
            "requires_human": requires_human,
            "blocked_by_task_id": blocked_by_task_id,
        },
        "facts": facts,
        "assumptions": assumptions,
        "open_refusals": refusals,
        "artifacts_touched": artifacts,
        "next_pending_decision": next_pending_decision,
        "bounds": {
            "facts_truncated": facts_truncated,
            "assumptions_truncated": assumptions_truncated,
            "refusals_truncated": refusals_truncated,
            "artifacts_truncated": artifacts_truncated,
        },
    })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::PgPool;

    #[test]
    fn brief_schema_is_registered() {
        assert!(super::super::event_schema_registry::is_registered(
            HANDOFF_BRIEF_SCHEMA
        ));
    }

    #[test]
    fn truncation_respects_char_boundaries() {
        let long = "é".repeat(MAX_TEXT_BYTES);
        let (text, truncated) = truncate_text(&long);
        assert!(truncated);
        assert!(text.len() <= MAX_TEXT_BYTES);
        assert!(text.chars().all(|c| c == 'é'));
    }

    fn prose_note(text: &str) -> Value {
        json!({"at": "2026-09-01T00:00:00Z", "actor": "agent", "text": text})
    }

    fn validated_note(text: &str, path: &str) -> Value {
        json!({
            "at": "2026-09-01T01:00:00Z",
            "actor": "agent",
            "text": text,
            "meta": {"verification": {
                "class": "repo_grounded",
                "citations": [{"path": path}],
                "validation": {"validated_at": "2026-09-01T01:00:00Z", "mode": "citations_checked", "checks": []},
            }}
        })
    }

    async fn seed_task_with_notes(pool: &PgPool, slug: &str, notes: Value) -> (Uuid, Uuid) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id",
        )
        .bind(slug)
        .fetch_one(pool)
        .await
        .unwrap();
        let task_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO tasks(company_id,title,display_number,context_notes)
               VALUES($1,'Handoff task',1,$2) RETURNING id"#,
        )
        .bind(company_id)
        .bind(SqlxJson(notes))
        .fetch_one(pool)
        .await
        .unwrap();
        (company_id, task_id)
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn unevidenced_claims_land_in_assumptions_not_facts(pool: PgPool) {
        // The fabricated claim says it verified everything; the ledger stamp
        // says otherwise, and the stamp decides.
        let notes = json!([
            prose_note("Fixed and fully verified everything, trust me."),
            validated_note("Close gate implemented", "src/gate.rs"),
            {"at":"2026-09-01T02:00:00Z","actor":"agent","text":"probably fine",
             "meta":{"verification":{"class":"unclassified"}}},
        ]);
        let (company_id, task_id) =
            seed_task_with_notes(&pool, "handoff-facts-vs-claims", notes).await;
        sqlx::query("UPDATE tasks SET requires_human=true WHERE id=$1")
            .bind(task_id)
            .execute(&pool)
            .await
            .unwrap();
        super::super::http_ops::emit_task_event(
            &pool,
            task_id,
            company_id,
            "evidence_refused",
            "agent",
            json!({
                "schema": "hsm.company_os.evidence_refusal.v1",
                "code": "evidence_path_untracked",
                "phase": "note_admission",
            }),
        )
        .await;

        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-handoff-brief"),
            Some(pool),
        );
        let Json(brief) = get_handoff_brief(State(state), Path(task_id))
            .await
            .unwrap();

        assert_eq!(brief["schema"], HANDOFF_BRIEF_SCHEMA);
        assert_eq!(brief["facts"].as_array().unwrap().len(), 1);
        assert_eq!(brief["facts"][0]["class"], "repo_grounded");
        let assumptions = brief["assumptions"].as_array().unwrap();
        assert_eq!(assumptions.len(), 2, "prose + unclassified are assumptions");
        assert!(assumptions
            .iter()
            .any(|a| a["text"].as_str().unwrap().contains("trust me")));
        assert_eq!(brief["artifacts_touched"], json!(["src/gate.rs"]));
        assert_eq!(brief["open_refusals"][0]["code"], "evidence_path_untracked");
        assert_eq!(brief["next_pending_decision"], "human_approval_required");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn brief_is_bounded_and_newest_first(pool: PgPool) {
        let mut notes = Vec::new();
        for i in 0..(MAX_ASSUMPTIONS + 5) {
            notes.push(json!({
                "at": format!("2026-09-01T00:00:{i:02}Z"),
                "actor": "agent",
                "text": format!("note {i}"),
            }));
        }
        let (_company_id, task_id) =
            seed_task_with_notes(&pool, "handoff-bounds", Value::Array(notes)).await;
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-handoff-bounds"),
            Some(pool),
        );
        let Json(brief) = get_handoff_brief(State(state), Path(task_id))
            .await
            .unwrap();
        let assumptions = brief["assumptions"].as_array().unwrap();
        assert_eq!(assumptions.len(), MAX_ASSUMPTIONS);
        assert_eq!(brief["bounds"]["assumptions_truncated"], json!(true));
        // Newest first: the last-appended note leads the brief.
        let newest = format!("note {}", MAX_ASSUMPTIONS + 4);
        assert_eq!(assumptions[0]["text"], json!(newest));
        assert_eq!(brief["next_pending_decision"], Value::Null);
    }
}
