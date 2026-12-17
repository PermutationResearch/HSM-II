//! Per-agent alarms and the schedule rules that set them.
//!
//! A wake is a durable row: "wake agent X at T because R". When it is due the
//! automation tick turns every due wake of one agent into a single open task
//! owned by that agent, and the canonical frontier dispatcher runs it. Waking
//! never starts a run directly, so admission, budgets and run policy apply
//! exactly as they do to any other task.

use std::path::Path;
use std::sync::atomic::{AtomicI64, Ordering};

use chrono::{DateTime, Utc};
use serde_json::{json, Value};
use sqlx::{types::Json as SqlxJson, PgPool, Postgres, Row, Transaction};
use uuid::Uuid;

use super::git_workspace;
use super::schedule::{self, ScheduleRule, SCHEDULE_FILE};
use crate::company_os::system_receipts;

pub(crate) const TICK_ACTOR: &str = "company-os:agent-instance";
const RECEIPT_SUBJECT: &str = "agent_instance";
const MAX_WAKES_PER_TICK: i64 = 200;
const MAX_DUE_COMPANIES: i32 = 50;
const SCHEDULE_COMPILE_INTERVAL_SECS: i64 = 60;
const MAX_TITLE_CHARS: usize = 120;

#[derive(Clone, Debug)]
pub(crate) struct AgentRef {
    pub(crate) id: Uuid,
    pub(crate) name: String,
}

pub(crate) async fn active_agent_by_name_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    name: &str,
) -> Result<Option<AgentRef>, sqlx::Error> {
    let row = sqlx::query(
        "SELECT id, name FROM company_agents WHERE company_id=$1 AND name=$2 AND status='active'",
    )
    .bind(company_id)
    .bind(name.trim())
    .fetch_optional(&mut **tx)
    .await?;
    Ok(row.map(|row| AgentRef {
        id: row.get("id"),
        name: row.get("name"),
    }))
}

pub(crate) async fn receipt_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    actor: &str,
    action: &str,
    subject_id: &str,
    payload: Value,
) -> Result<Uuid, sqlx::Error> {
    system_receipts::insert_tx(
        tx,
        company_id,
        actor,
        action,
        RECEIPT_SUBJECT,
        subject_id,
        payload,
        "info",
    )
    .await
}

pub(crate) struct NewWake<'a> {
    pub(crate) agent_id: Uuid,
    pub(crate) wake_at: DateTime<Utc>,
    pub(crate) reason: &'a str,
    pub(crate) source: &'a str,
    pub(crate) source_ref: Option<&'a str>,
    pub(crate) idempotency_key: &'a str,
    pub(crate) created_by: &'a str,
}

/// Record a wake. Idempotent by key: a retry returns the existing wake and
/// `false`.
pub(crate) async fn enqueue_wake_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    wake: &NewWake<'_>,
) -> Result<(Uuid, bool), sqlx::Error> {
    let reason: String = wake.reason.trim().chars().take(4000).collect();
    let inserted: Option<Uuid> = sqlx::query_scalar(
        r#"INSERT INTO company_agent_wakes
             (company_id, company_agent_id, wake_at, reason, source, source_ref,
              idempotency_key, created_by)
           VALUES ($1,$2,$3,$4,$5,$6,$7,$8)
           ON CONFLICT (company_id, idempotency_key) DO NOTHING
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(wake.agent_id)
    .bind(wake.wake_at)
    .bind(&reason)
    .bind(wake.source)
    .bind(wake.source_ref)
    .bind(wake.idempotency_key)
    .bind(wake.created_by)
    .fetch_optional(&mut **tx)
    .await?;
    if let Some(id) = inserted {
        return Ok((id, true));
    }
    let existing: Uuid = sqlx::query_scalar(
        "SELECT id FROM company_agent_wakes WHERE company_id=$1 AND idempotency_key=$2",
    )
    .bind(company_id)
    .bind(wake.idempotency_key)
    .fetch_one(&mut **tx)
    .await?;
    Ok((existing, false))
}

/// Wake every `on: message` rule of `agent_id` for one delivered message.
pub(crate) async fn wake_message_rules_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    agent_id: Uuid,
    message_ref: &str,
    now: DateTime<Utc>,
) -> Result<usize, sqlx::Error> {
    let rules = sqlx::query(
        r#"SELECT rule_id, prompt FROM company_agent_schedule_rules
           WHERE company_id=$1 AND company_agent_id=$2 AND active AND kind='on' AND spec=$3
           ORDER BY rule_id"#,
    )
    .bind(company_id)
    .bind(agent_id)
    .bind(schedule::ON_MESSAGE)
    .fetch_all(&mut **tx)
    .await?;
    for rule in &rules {
        let rule_id: String = rule.get("rule_id");
        let prompt: String = rule.get("prompt");
        let key = format!("rule:{rule_id}:{message_ref}");
        let source_ref = format!("rule:{rule_id}");
        enqueue_wake_tx(
            tx,
            company_id,
            &NewWake {
                agent_id,
                wake_at: now,
                reason: &prompt,
                source: "schedule",
                source_ref: Some(&source_ref),
                idempotency_key: &key,
                created_by: TICK_ACTOR,
            },
        )
        .await?;
    }
    Ok(rules.len())
}

/// Turn time rules that are due into wakes.
pub(crate) async fn fire_due_rules_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    now: DateTime<Utc>,
) -> Result<usize, sqlx::Error> {
    let rules = sqlx::query(
        r#"SELECT rule_id, company_agent_id, kind, spec, prompt, watermark, last_fired_at
           FROM company_agent_schedule_rules
           WHERE company_id=$1 AND active AND kind IN ('cron','once')
           ORDER BY rule_id
           FOR UPDATE SKIP LOCKED"#,
    )
    .bind(company_id)
    .fetch_all(&mut **tx)
    .await?;
    let mut fired = 0;
    for rule in rules {
        let kind: String = rule.get("kind");
        let spec: String = rule.get("spec");
        let Some(occurrence) = schedule::due_now(
            &kind,
            &spec,
            rule.get("watermark"),
            rule.get("last_fired_at"),
            now,
        ) else {
            continue;
        };
        let rule_id: String = rule.get("rule_id");
        let prompt: String = rule.get("prompt");
        let key = format!("rule:{rule_id}:{}", occurrence.to_rfc3339());
        let source_ref = format!("rule:{rule_id}");
        enqueue_wake_tx(
            tx,
            company_id,
            &NewWake {
                agent_id: rule.get("company_agent_id"),
                wake_at: now,
                reason: &prompt,
                source: "schedule",
                source_ref: Some(&source_ref),
                idempotency_key: &key,
                created_by: TICK_ACTOR,
            },
        )
        .await?;
        sqlx::query(
            r#"UPDATE company_agent_schedule_rules
               SET watermark=$3, last_fired_at=$3, active=(kind<>'once'), updated_at=clock_timestamp()
               WHERE company_id=$1 AND rule_id=$2"#,
        )
        .bind(company_id)
        .bind(&rule_id)
        .bind(now)
        .execute(&mut **tx)
        .await?;
        fired += 1;
    }
    Ok(fired)
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct FiredWake {
    pub(crate) agent: String,
    pub(crate) task_id: Uuid,
    pub(crate) wake_ids: Vec<Uuid>,
}

/// Fire every due wake of this company: one open task per agent, owned by
/// that agent, describing every reason it was woken. Wakes for an agent that
/// is no longer active are cancelled with a receipt instead.
pub(crate) async fn fire_due_wakes_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    now: DateTime<Utc>,
) -> Result<Vec<FiredWake>, sqlx::Error> {
    let rows = sqlx::query(
        r#"SELECT w.id, w.company_agent_id, w.reason, w.source, w.source_ref,
                  a.name, a.status
           FROM company_agent_wakes w
           JOIN company_agents a ON a.company_id=w.company_id AND a.id=w.company_agent_id
           WHERE w.company_id=$1 AND w.status='pending' AND w.wake_at <= $2
           ORDER BY w.company_agent_id, w.wake_at, w.id
           LIMIT $3
           FOR UPDATE OF w SKIP LOCKED"#,
    )
    .bind(company_id)
    .bind(now)
    .bind(MAX_WAKES_PER_TICK)
    .fetch_all(&mut **tx)
    .await?;

    let mut groups: Vec<(
        Uuid,
        String,
        String,
        Vec<(Uuid, String, String, Option<String>)>,
    )> = Vec::new();
    for row in rows {
        let agent_id: Uuid = row.get("company_agent_id");
        let entry = (
            row.get::<Uuid, _>("id"),
            row.get::<String, _>("reason"),
            row.get::<String, _>("source"),
            row.get::<Option<String>, _>("source_ref"),
        );
        match groups.last_mut() {
            Some(group) if group.0 == agent_id => group.3.push(entry),
            _ => groups.push((agent_id, row.get("name"), row.get("status"), vec![entry])),
        }
    }

    let mut fired = Vec::new();
    for (agent_id, agent, status, wakes) in groups {
        let wake_ids: Vec<Uuid> = wakes.iter().map(|w| w.0).collect();
        if status != "active" {
            sqlx::query(
                "UPDATE company_agent_wakes SET status='cancelled' WHERE company_id=$1 AND id = ANY($2)",
            )
            .bind(company_id)
            .bind(&wake_ids)
            .execute(&mut **tx)
            .await?;
            receipt_tx(
                tx,
                company_id,
                TICK_ACTOR,
                "agent_instance.wake_cancelled",
                &agent_id.to_string(),
                json!({
                    "schema": "company_os.agent_instance.wake_cancelled.v1",
                    "agent": agent,
                    "agent_status": status,
                    "wake_ids": wake_ids,
                }),
            )
            .await?;
            continue;
        }
        let (title, specification) = wake_task_text(&agent, &wakes);
        let display_number =
            crate::company_os::http_tasks::next_task_display_number_tx(tx, company_id).await?;
        let task_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO tasks
               (company_id, title, specification, state, owner_persona, priority,
                display_number, capability_refs)
               VALUES ($1, $2, $3, 'open', $4, 0, $5, $6)
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(&title)
        .bind(&specification)
        .bind(&agent)
        .bind(display_number)
        .bind(SqlxJson(json!([{
            "kind": "agent_instance",
            "ref": "wake",
            "wake_ids": wake_ids,
        }])))
        .fetch_one(&mut **tx)
        .await?;
        sqlx::query(
            r#"UPDATE company_agent_wakes
               SET status='fired', fired_task_id=$3, fired_at=$4
               WHERE company_id=$1 AND id = ANY($2)"#,
        )
        .bind(company_id)
        .bind(&wake_ids)
        .bind(task_id)
        .bind(now)
        .execute(&mut **tx)
        .await?;
        receipt_tx(
            tx,
            company_id,
            TICK_ACTOR,
            "agent_instance.wake_fired",
            &task_id.to_string(),
            json!({
                "schema": "company_os.agent_instance.wake_fired.v1",
                "agent": agent,
                "agent_id": agent_id,
                "task_id": task_id,
                "wake_ids": wake_ids,
            }),
        )
        .await?;
        fired.push(FiredWake {
            agent,
            task_id,
            wake_ids,
        });
    }
    Ok(fired)
}

fn wake_task_text(
    agent: &str,
    wakes: &[(Uuid, String, String, Option<String>)],
) -> (String, String) {
    let headline = match wakes {
        [(_, reason, _, _)] => reason.lines().next().unwrap_or("").trim().to_string(),
        _ => format!("{} events", wakes.len()),
    };
    let mut title = format!("Wake {agent}: {headline}");
    if title.chars().count() > MAX_TITLE_CHARS {
        title = title.chars().take(MAX_TITLE_CHARS - 1).collect::<String>() + "…";
    }
    let mut specification = String::from("You were woken by:\n");
    for (id, reason, source, source_ref) in wakes {
        let origin = source_ref
            .as_deref()
            .map(|r| format!("{source}, {r}"))
            .unwrap_or_else(|| source.clone());
        specification.push_str(&format!("- [{origin}] {reason} (wake {id})\n"));
    }
    specification.push_str(
        "\nMessages are not copied here: read them from your direct channels. \
         Your recent events and journal are on the instance events and journal views.",
    );
    (title, specification)
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum CompileOutcome {
    Compiled { rules: usize },
    Rejected { error: String },
    Absent,
}

/// Apply one committed `schedule.yaml` blob (or its absence) to the rule
/// table. A rejected file leaves the previous rules in force.
pub(crate) async fn compile_schedule_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    source: Option<(&str, &str)>,
) -> Result<CompileOutcome, sqlx::Error> {
    let Some((blob, text)) = source else {
        sqlx::query(
            "UPDATE company_agent_schedule_rules SET active=false, updated_at=clock_timestamp() WHERE company_id=$1 AND active",
        )
        .bind(company_id)
        .execute(&mut **tx)
        .await?;
        record_state_tx(tx, company_id, None, "absent", None, 0).await?;
        return Ok(CompileOutcome::Absent);
    };
    let parsed = schedule::parse_schedule(text);
    let resolved = match parsed {
        Ok(rules) => resolve_rule_agents_tx(tx, company_id, rules).await?,
        Err(error) => Err(error),
    };
    let rules = match resolved {
        Ok(rules) => rules,
        Err(error) => {
            record_state_tx(tx, company_id, Some(blob), "rejected", Some(&error), 0).await?;
            receipt_tx(
                tx,
                company_id,
                TICK_ACTOR,
                "agent_instance.schedule_rejected",
                blob,
                json!({
                    "schema": "company_os.agent_instance.schedule.v1",
                    "file": SCHEDULE_FILE,
                    "blob": blob,
                    "error": error,
                }),
            )
            .await?;
            return Ok(CompileOutcome::Rejected { error });
        }
    };
    let ids: Vec<String> = rules.iter().map(|(rule, _)| rule.id.clone()).collect();
    sqlx::query(
        r#"UPDATE company_agent_schedule_rules SET active=false, updated_at=clock_timestamp()
           WHERE company_id=$1 AND active AND NOT (rule_id = ANY($2))"#,
    )
    .bind(company_id)
    .bind(&ids)
    .execute(&mut **tx)
    .await?;
    for (rule, agent_id) in &rules {
        // Changing a rule's trigger restarts it; changing only its prompt or
        // agent keeps its firing history, so a re-commit never re-fires.
        sqlx::query(
            r#"INSERT INTO company_agent_schedule_rules AS r
                 (company_id, rule_id, company_agent_id, kind, spec, prompt, active, source_blob)
               VALUES ($1,$2,$3,$4,$5,$6,true,$7)
               ON CONFLICT (company_id, rule_id) DO UPDATE SET
                 company_agent_id=EXCLUDED.company_agent_id,
                 prompt=EXCLUDED.prompt,
                 source_blob=EXCLUDED.source_blob,
                 updated_at=clock_timestamp(),
                 active = NOT (r.kind=EXCLUDED.kind AND r.spec=EXCLUDED.spec
                               AND r.kind='once' AND r.last_fired_at IS NOT NULL),
                 watermark = CASE WHEN r.kind=EXCLUDED.kind AND r.spec=EXCLUDED.spec AND r.active
                                  THEN r.watermark ELSE clock_timestamp() END,
                 last_fired_at = CASE WHEN r.kind=EXCLUDED.kind AND r.spec=EXCLUDED.spec
                                      THEN r.last_fired_at ELSE NULL END,
                 kind=EXCLUDED.kind,
                 spec=EXCLUDED.spec"#,
        )
        .bind(company_id)
        .bind(&rule.id)
        .bind(agent_id)
        .bind(rule.trigger.kind())
        .bind(rule.trigger.spec())
        .bind(&rule.prompt)
        .bind(blob)
        .execute(&mut **tx)
        .await?;
    }
    record_state_tx(
        tx,
        company_id,
        Some(blob),
        "compiled",
        None,
        rules.len() as i32,
    )
    .await?;
    receipt_tx(
        tx,
        company_id,
        TICK_ACTOR,
        "agent_instance.schedule_compiled",
        blob,
        json!({
            "schema": "company_os.agent_instance.schedule.v1",
            "file": SCHEDULE_FILE,
            "blob": blob,
            "rule_ids": ids,
        }),
    )
    .await?;
    Ok(CompileOutcome::Compiled { rules: rules.len() })
}

async fn resolve_rule_agents_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    rules: Vec<ScheduleRule>,
) -> Result<Result<Vec<(ScheduleRule, Uuid)>, String>, sqlx::Error> {
    let mut resolved = Vec::with_capacity(rules.len());
    for rule in rules {
        match active_agent_by_name_tx(tx, company_id, &rule.agent).await? {
            Some(agent) => resolved.push((rule, agent.id)),
            None => {
                return Ok(Err(format!(
                    "rule `{}` names agent `{}`, which is not an active agent of this company",
                    rule.id, rule.agent
                )))
            }
        }
    }
    Ok(Ok(resolved))
}

async fn record_state_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    blob: Option<&str>,
    outcome: &str,
    error: Option<&str>,
    rule_count: i32,
) -> Result<(), sqlx::Error> {
    let error: Option<String> = error.map(|e| e.chars().take(2000).collect());
    sqlx::query(
        r#"INSERT INTO company_workspace_schedule_state
             (company_id, source_blob, outcome, error, rule_count, compiled_at)
           VALUES ($1,$2,$3,$4,$5,clock_timestamp())
           ON CONFLICT (company_id) DO UPDATE SET
             source_blob=EXCLUDED.source_blob, outcome=EXCLUDED.outcome,
             error=EXCLUDED.error, rule_count=EXCLUDED.rule_count,
             compiled_at=EXCLUDED.compiled_at"#,
    )
    .bind(company_id)
    .bind(blob)
    .bind(outcome)
    .bind(error)
    .bind(rule_count)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Compile the company's committed `schedule.yaml` when its blob changed since
/// the last compile. A workspace that is not a git repository has no schedule.
pub(crate) async fn sync_company_schedule(
    pool: &PgPool,
    company_id: Uuid,
    home: &Path,
) -> Result<Option<CompileOutcome>, String> {
    if !git_workspace::is_repo(home) {
        return Ok(None);
    }
    let blob = git_workspace::head_blob(home, SCHEDULE_FILE)
        .await
        .map_err(|e| e.to_string())?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|e| e.to_string())?;
    let state: Option<(Option<String>, String)> = sqlx::query_as(
        "SELECT source_blob, outcome FROM company_workspace_schedule_state WHERE company_id=$1 FOR UPDATE",
    )
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| e.to_string())?;
    let unchanged = match (&state, &blob) {
        (Some((seen, _)), Some(blob)) => seen.as_deref() == Some(blob.as_str()),
        (Some((_, outcome)), None) => outcome == "absent",
        (None, None) => true,
        (None, Some(_)) => false,
    };
    if unchanged {
        return Ok(None);
    }
    let text = match &blob {
        Some(blob) => Some(
            git_workspace::read_blob(home, blob)
                .await
                .map_err(|e| e.to_string())?,
        ),
        None => None,
    };
    let source = blob.as_deref().zip(text.as_deref());
    let outcome = compile_schedule_tx(&mut tx, company_id, source)
        .await
        .map_err(|e| e.to_string())?;
    tx.commit().await.map_err(|e| e.to_string())?;
    Ok(Some(outcome))
}

static LAST_SCHEDULE_SYNC: AtomicI64 = AtomicI64::new(0);

async fn sync_workspace_schedules(pool: &PgPool, now: DateTime<Utc>) {
    let now_secs = now.timestamp();
    let last = LAST_SCHEDULE_SYNC.load(Ordering::Relaxed);
    if now_secs - last < SCHEDULE_COMPILE_INTERVAL_SECS
        || LAST_SCHEDULE_SYNC
            .compare_exchange(last, now_secs, Ordering::Relaxed, Ordering::Relaxed)
            .is_err()
    {
        return;
    }
    let homes: Vec<(Uuid, String)> = match sqlx::query_as(
        "SELECT id, btrim(hsmii_home) FROM companies WHERE NULLIF(btrim(hsmii_home),'') IS NOT NULL LIMIT 500",
    )
    .fetch_all(pool)
    .await
    {
        Ok(homes) => homes,
        Err(error) => {
            tracing::warn!(target: "hsm.agent_instance", %error, "listing workspaces for schedule sync failed");
            return;
        }
    };
    for (company_id, home) in homes {
        match sync_company_schedule(pool, company_id, Path::new(&home)).await {
            Ok(Some(CompileOutcome::Rejected { error })) => tracing::warn!(
                target: "hsm.agent_instance", %company_id, %error, "schedule.yaml rejected"
            ),
            Ok(_) => {}
            Err(error) => tracing::warn!(
                target: "hsm.agent_instance", %company_id, %error, "schedule sync failed"
            ),
        }
    }
}

/// One automation pass: recompile changed schedules (at most once a minute),
/// then fire due time rules and due wakes, one tenant transaction per company.
pub(crate) async fn instance_tick(pool: &PgPool) -> Result<(), sqlx::Error> {
    let now = Utc::now();
    sync_workspace_schedules(pool, now).await;
    let companies: Vec<Uuid> =
        sqlx::query_scalar("SELECT * FROM company_agent_instance_due_companies($1)")
            .bind(MAX_DUE_COMPANIES)
            .fetch_all(pool)
            .await?;
    for company_id in companies {
        if let Err(error) = fire_company(pool, company_id, now).await {
            tracing::warn!(target: "hsm.agent_instance", %company_id, %error, "instance wake pass failed");
        }
    }
    Ok(())
}

pub(crate) async fn fire_company(
    pool: &PgPool,
    company_id: Uuid,
    now: DateTime<Utc>,
) -> Result<Vec<FiredWake>, sqlx::Error> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id).await?;
    fire_due_rules_tx(&mut tx, company_id, now).await?;
    let fired = fire_due_wakes_tx(&mut tx, company_id, now).await?;
    tx.commit().await?;
    Ok(fired)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_wake_titles_the_task_with_its_reason_and_many_are_counted() {
        let id = Uuid::nil();
        let one = vec![(
            id,
            "Send the digest\nwith detail".to_string(),
            "schedule".to_string(),
            Some("rule:digest".to_string()),
        )];
        let (title, spec) = wake_task_text("specter", &one);
        assert_eq!(title, "Wake specter: Send the digest");
        assert!(
            spec.contains("[schedule, rule:digest] Send the digest"),
            "{spec}"
        );
        let two = vec![
            one[0].clone(),
            (id, "Message from adam".into(), "message".into(), None),
        ];
        let (title, spec) = wake_task_text("specter", &two);
        assert_eq!(title, "Wake specter: 2 events");
        assert!(spec.contains("[message] Message from adam"), "{spec}");
        let long = vec![(id, "x".repeat(500), "self".into(), None)];
        assert_eq!(
            wake_task_text("a", &long).0.chars().count(),
            MAX_TITLE_CHARS
        );
    }
}
