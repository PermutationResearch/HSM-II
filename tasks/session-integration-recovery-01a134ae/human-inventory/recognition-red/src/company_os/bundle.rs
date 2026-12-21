//! Import / export full company snapshots for backup and templates.

use anyhow::{anyhow, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::types::Json as SqlxJson;
use sqlx::PgPool;
use uuid::Uuid;

type GoalRow = (Uuid, Option<Uuid>, String, Option<String>, String, i32);
type ProjectRow = (Uuid, String, Option<String>, String, i32);
type TaskRow = (
    String,
    Option<String>,
    Option<Uuid>,
    Option<Uuid>,
    SqlxJson<Value>,
    SqlxJson<Value>,
    String,
    Option<String>,
    i32,
);
type MemoryRow = (
    String,
    Option<Uuid>,
    String,
    String,
    Vec<String>,
    String,
    Option<String>,
    Option<String>,
    String,
);
type AgentRow = (
    Uuid,
    String,
    String,
    Option<String>,
    Option<String>,
    Option<Uuid>,
    Option<String>,
    SqlxJson<Value>,
    Option<i32>,
    Option<String>,
    String,
    i32,
);

// Export always writes the complete current shape; version must not depend on
// which optional records happen to exist in one company's data.
const CURRENT_BUNDLE_SCHEMA_VERSION: u32 = 5;

#[derive(Debug, Serialize, Deserialize)]
pub struct CompanyExport {
    pub id: Uuid,
    pub slug: String,
    pub display_name: String,
    pub hsmii_home: Option<String>,
    #[serde(default)]
    pub issue_key_prefix: Option<String>,
    /// Company-wide LLM context (Markdown); optional for older bundles.
    #[serde(default)]
    pub context_markdown: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct GoalExport {
    pub id: Uuid,
    pub parent_goal_id: Option<Uuid>,
    pub title: String,
    pub description: Option<String>,
    pub status: String,
    pub sort_order: i32,
}

/// Work container (Paperclip-style project); tasks may reference `project_id`.
#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct ProjectExport {
    pub id: Uuid,
    pub title: String,
    pub description: Option<String>,
    pub status: String,
    pub sort_order: i32,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct TaskExport {
    pub title: String,
    pub specification: Option<String>,
    pub primary_goal_old_id: Option<Uuid>,
    #[serde(default)]
    pub project_old_id: Option<Uuid>,
    #[serde(default)]
    pub workspace_attachment_paths: Vec<String>,
    /// JSON array of `{ "kind", "ref" }` (optional on older bundles).
    #[serde(default)]
    pub capability_refs: Vec<Value>,
    pub state: String,
    pub owner_persona: Option<String>,
    pub priority: i32,
}

/// Company shared / agent-scoped memory pool entry.
#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct MemoryExport {
    pub scope: String,
    #[serde(default)]
    pub company_agent_old_id: Option<Uuid>,
    pub title: String,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub summary_l0: Option<String>,
    #[serde(default)]
    pub summary_l1: Option<String>,
    #[serde(default = "default_memory_kind")]
    pub kind: String,
}

fn default_memory_kind() -> String {
    "general".to_string()
}

/// Workforce agent (Paperclip-style); `reports_to_id` is the UUID from the export bundle.
#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct AgentExport {
    pub id: Uuid,
    pub name: String,
    pub role: String,
    pub title: Option<String>,
    pub capabilities: Option<String>,
    pub reports_to_id: Option<Uuid>,
    pub adapter_type: Option<String>,
    pub adapter_config: Value,
    pub budget_monthly_cents: Option<i32>,
    pub briefing: Option<String>,
    pub status: String,
    pub sort_order: i32,
}

#[derive(Debug, Serialize)]
pub struct CompanyBundle {
    pub schema_version: u32,
    pub company: CompanyExport,
    pub goals: Vec<GoalExport>,
    #[serde(default)]
    pub projects: Vec<ProjectExport>,
    #[serde(default)]
    pub memories: Vec<MemoryExport>,
    pub agents: Vec<AgentExport>,
    pub tasks: Vec<TaskExport>,
}

#[derive(Debug, Deserialize)]
pub struct ImportRequest {
    /// If true, append `-import` to slug when slug exists.
    #[serde(default)]
    pub slug_suffix_if_exists: bool,
    pub company: CompanyExport,
    pub goals: Vec<GoalExport>,
    #[serde(default)]
    pub projects: Vec<ProjectExport>,
    #[serde(default)]
    pub memories: Vec<MemoryExport>,
    #[serde(default)]
    pub agents: Vec<AgentExport>,
    pub tasks: Vec<TaskExport>,
}

pub async fn export_bundle(pool: &PgPool, company_id: Uuid) -> Result<CompanyBundle> {
    let row: (Uuid, String, String, Option<String>, String, Option<String>) = sqlx::query_as(
        "SELECT id, slug, display_name, hsmii_home, issue_key_prefix, context_markdown FROM companies WHERE id = $1",
    )
    .bind(company_id)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| anyhow!("company not found"))?;

    let goals: Vec<GoalRow> = sqlx::query_as(
        r#"SELECT id, parent_goal_id, title, description, status, sort_order
           FROM goals WHERE company_id = $1 ORDER BY sort_order, created_at"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await?;

    let projects: Vec<ProjectRow> = sqlx::query_as(
        r#"SELECT id, title, description, status, sort_order
           FROM projects WHERE company_id = $1 ORDER BY sort_order, created_at"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await?;

    let tasks: Vec<TaskRow> = sqlx::query_as(
        r#"SELECT title, specification, primary_goal_id, project_id, workspace_attachment_paths, capability_refs, state, owner_persona, priority
               FROM tasks WHERE company_id = $1 ORDER BY created_at"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await?;

    let memory_rows: Vec<MemoryRow> = sqlx::query_as(
        r#"SELECT scope, company_agent_id, title, body, tags, source, summary_l0, summary_l1, kind
           FROM company_memory_entries WHERE company_id = $1 ORDER BY created_at"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await?;

    let agents_rows: Vec<AgentRow> = sqlx::query_as(
        r#"SELECT id, name, role, title, capabilities, reports_to, adapter_type, adapter_config,
                  budget_monthly_cents, briefing, status, sort_order
           FROM company_agents WHERE company_id = $1 ORDER BY sort_order, name"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await?;

    let agents: Vec<AgentExport> = agents_rows
        .into_iter()
        .map(
            |(
                id,
                name,
                role,
                title,
                capabilities,
                reports_to,
                adapter_type,
                adapter_config,
                budget_monthly_cents,
                briefing,
                status,
                sort_order,
            )| AgentExport {
                id,
                name,
                role,
                title,
                capabilities,
                reports_to_id: reports_to,
                adapter_type,
                adapter_config: adapter_config.0,
                budget_monthly_cents,
                briefing,
                status,
                sort_order,
            },
        )
        .collect();

    fn paths_from_json(v: &Value) -> Vec<String> {
        match v {
            Value::Array(a) => a
                .iter()
                .filter_map(|x| x.as_str().map(str::to_string))
                .filter(|s| !s.is_empty())
                .collect(),
            _ => vec![],
        }
    }

    Ok(CompanyBundle {
        schema_version: CURRENT_BUNDLE_SCHEMA_VERSION,
        company: CompanyExport {
            id: row.0,
            slug: row.1,
            display_name: row.2,
            hsmii_home: row.3,
            issue_key_prefix: Some(row.4),
            context_markdown: row.5,
        },
        goals: goals
            .into_iter()
            .map(
                |(id, parent_goal_id, title, description, status, sort_order)| GoalExport {
                    id,
                    parent_goal_id,
                    title,
                    description,
                    status,
                    sort_order,
                },
            )
            .collect(),
        projects: projects
            .into_iter()
            .map(
                |(id, title, description, status, sort_order)| ProjectExport {
                    id,
                    title,
                    description,
                    status,
                    sort_order,
                },
            )
            .collect(),
        memories: memory_rows
            .into_iter()
            .map(
                |(
                    scope,
                    company_agent_id,
                    title,
                    body,
                    tags,
                    source,
                    summary_l0,
                    summary_l1,
                    kind,
                )| MemoryExport {
                    scope,
                    company_agent_old_id: company_agent_id,
                    title,
                    body,
                    tags,
                    source,
                    summary_l0,
                    summary_l1,
                    kind,
                },
            )
            .collect(),
        agents,
        tasks: tasks
            .into_iter()
            .map(
                |(
                    title,
                    specification,
                    primary_goal_id,
                    project_id,
                    workspace_attachment_paths,
                    capability_refs,
                    state,
                    owner_persona,
                    priority,
                )| TaskExport {
                    title,
                    specification,
                    primary_goal_old_id: primary_goal_id,
                    project_old_id: project_id,
                    workspace_attachment_paths: paths_from_json(&workspace_attachment_paths.0),
                    capability_refs: match capability_refs.0 {
                        Value::Array(a) => a,
                        _ => vec![],
                    },
                    state,
                    owner_persona,
                    priority,
                },
            )
            .collect(),
    })
}

pub async fn import_bundle(pool: &PgPool, req: ImportRequest) -> Result<(Uuid, Value)> {
    let base_slug = req.company.slug.trim().to_string();
    if base_slug.is_empty() {
        return Err(anyhow!("company.slug required"));
    }
    let mut tx = pool.begin().await?;
    let mut slug = base_slug.clone();
    if req.slug_suffix_if_exists {
        sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1), hashtext($2))")
            .bind("company-bundle-import-slug")
            .bind(&base_slug)
            .execute(&mut *tx)
            .await
            .context("lock bundle import slug")?;
        let mut suffix = 0u64;
        loop {
            let exists: bool =
                sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM companies WHERE slug = $1)")
                    .bind(&slug)
                    .fetch_one(&mut *tx)
                    .await
                    .context("check bundle import slug")?;
            if !exists {
                break;
            }
            suffix = suffix
                .checked_add(1)
                .ok_or_else(|| anyhow!("bundle import slug suffix exhausted"))?;
            slug = if suffix == 1 {
                format!("{base_slug}-import")
            } else {
                format!("{base_slug}-import-{suffix}")
            };
        }
    }

    let prefix = req
        .company
        .issue_key_prefix
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| super::derive_issue_key_prefix(&slug));
    let company_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO companies (slug, display_name, hsmii_home, issue_key_prefix, context_markdown)
           VALUES ($1, $2, $3, $4, $5) RETURNING id"#,
    )
    .bind(&slug)
    .bind(req.company.display_name.trim())
    .bind(&req.company.hsmii_home)
    .bind(&prefix)
    .bind(&req.company.context_markdown)
    .fetch_one(&mut *tx)
    .await
    .context("insert company")?;

    // Bundle reconstruction is still a live tenant transaction.  Establish
    // the signed context before importing any company-owned rows or seeding
    // the first authority events.
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut *tx)
        .await
        .context("bind imported company tenant context")?;

    let mut id_map: std::collections::HashMap<Uuid, Uuid> =
        std::collections::HashMap::with_capacity(req.goals.len());

    let mut pending: Vec<&GoalExport> = req.goals.iter().collect();
    while !pending.is_empty() {
        let mut next_round: Vec<&GoalExport> = Vec::new();
        let mut inserted = false;
        for g in pending {
            let ready = g
                .parent_goal_id
                .map(|p| id_map.contains_key(&p))
                .unwrap_or(true);
            if !ready {
                next_round.push(g);
                continue;
            }
            let new_parent = g.parent_goal_id.and_then(|p| id_map.get(&p).copied());
            let new_id: Uuid = sqlx::query_scalar(
                r#"INSERT INTO goals (company_id, parent_goal_id, title, description, status, sort_order)
                   VALUES ($1, $2, $3, $4, $5, $6) RETURNING id"#,
            )
            .bind(company_id)
            .bind(new_parent)
            .bind(&g.title)
            .bind(&g.description)
            .bind(&g.status)
            .bind(g.sort_order)
            .fetch_one(&mut *tx)
            .await
            .context("insert goal")?;
            id_map.insert(g.id, new_id);
            inserted = true;
        }
        if !inserted {
            return Err(anyhow!("goal parent cycle or missing parent in import"));
        }
        pending = next_round;
    }

    let mut project_id_map: std::collections::HashMap<Uuid, Uuid> =
        std::collections::HashMap::with_capacity(req.projects.len());
    for p in &req.projects {
        let new_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO projects (company_id, title, description, status, sort_order)
               VALUES ($1, $2, $3, $4, $5) RETURNING id"#,
        )
        .bind(company_id)
        .bind(p.title.trim())
        .bind(&p.description)
        .bind(if p.status.trim().is_empty() {
            "active"
        } else {
            p.status.trim()
        })
        .bind(p.sort_order)
        .fetch_one(&mut *tx)
        .await
        .context("insert project")?;
        project_id_map.insert(p.id, new_id);
    }

    let mut agent_id_map: std::collections::HashMap<Uuid, Uuid> =
        std::collections::HashMap::with_capacity(req.agents.len());

    let mut pending_agents: Vec<&AgentExport> = req.agents.iter().collect();
    while !pending_agents.is_empty() {
        let mut next_agents: Vec<&AgentExport> = Vec::new();
        let mut inserted_agent = false;
        for a in pending_agents {
            let ready = a
                .reports_to_id
                .map(|p| agent_id_map.contains_key(&p))
                .unwrap_or(true);
            if !ready {
                next_agents.push(a);
                continue;
            }
            let new_mgr = a.reports_to_id.and_then(|p| agent_id_map.get(&p).copied());
            let new_id: Uuid = sqlx::query_scalar(
                r#"INSERT INTO company_agents (
                    company_id, name, role, title, capabilities, reports_to,
                    adapter_type, adapter_config, budget_monthly_cents, briefing, status, sort_order
                ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8::jsonb, $9, $10, $11, $12)
                RETURNING id"#,
            )
            .bind(company_id)
            .bind(&a.name)
            .bind(&a.role)
            .bind(&a.title)
            .bind(&a.capabilities)
            .bind(new_mgr)
            .bind(&a.adapter_type)
            .bind(SqlxJson(a.adapter_config.clone()))
            .bind(a.budget_monthly_cents)
            .bind(&a.briefing)
            .bind(&a.status)
            .bind(a.sort_order)
            .fetch_one(&mut *tx)
            .await
            .context("insert company_agent")?;
            agent_id_map.insert(a.id, new_id);
            inserted_agent = true;
        }
        if !inserted_agent {
            return Err(anyhow!(
                "agent org chart cycle or missing manager in import"
            ));
        }
        pending_agents = next_agents;
    }

    let mut memory_candidate_ids = Vec::new();
    let mut skipped_memories = Vec::new();
    for (memory_index, m) in req.memories.iter().enumerate() {
        let agent_uuid = m
            .company_agent_old_id
            .and_then(|old| agent_id_map.get(&old).copied());
        if m.scope.trim().eq_ignore_ascii_case("agent") && agent_uuid.is_none() {
            skipped_memories.push(json!({
                "memory_index": memory_index,
                "scope": &m.scope,
                "company_agent_old_id": m.company_agent_old_id,
                "reason": "agent memory references an agent that was not imported",
            }));
            continue;
        }
        let scope = if m.scope.trim().eq_ignore_ascii_case("agent") {
            "agent"
        } else {
            "shared"
        };
        let src = m.source.trim();
        let source = if src.is_empty() { "import" } else { src };
        let kind = m.kind.trim();
        let kind = if kind.eq_ignore_ascii_case("broadcast") {
            "broadcast"
        } else {
            "general"
        };
        if scope == "agent" && kind == "broadcast" {
            skipped_memories.push(json!({
                "memory_index": memory_index,
                "scope": &m.scope,
                "company_agent_old_id": m.company_agent_old_id,
                "reason": "broadcast memories cannot be agent-scoped",
            }));
            continue;
        }
        let mut mem_req = super::memory_arbitrator::MemoryWriteRequest::bundle_import(
            company_id,
            scope.to_string(),
            agent_uuid,
            m.title.trim().to_string(),
            m.body.trim().to_string(),
            m.tags.clone(),
            source.to_string(),
            kind.to_string(),
            m.summary_l0
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string),
            m.summary_l1
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string),
        );
        match super::memory_arbitrator::write_memory_tx(&mut tx, &mut mem_req)
            .await
            .context("insert company_memory_entries")?
        {
            super::memory_arbitrator::MemoryWriteTxOutcome::Stored { .. } => {}
            super::memory_arbitrator::MemoryWriteTxOutcome::Denied { denial } => {
                // Imported prose has no authority merely because the tenant is
                // new. Retain its review candidate with the imported company;
                // a genuine rejection still rolls back this whole transaction.
                memory_candidate_ids.push(
                    super::memory_arbitrator::retain_memory_candidate_tx(&mut tx, &denial)
                        .await
                        .context("retain imported memory candidate")?,
                );
            }
        }
    }

    for t in &req.tasks {
        let goal_uuid = t
            .primary_goal_old_id
            .and_then(|old| id_map.get(&old).copied());
        let project_uuid = t
            .project_old_id
            .and_then(|old| project_id_map.get(&old).copied());
        let ancestry: Value = if let Some(gid) = goal_uuid {
            let ancestry = super::compute_goal_ancestry_tx(&mut tx, company_id, gid)
                .await
                .context("compute imported task goal ancestry")?;
            serde_json::to_value(&ancestry).context("serialize imported task goal ancestry")?
        } else {
            json!([])
        };
        let display_n = super::next_task_display_number_tx(&mut tx, company_id)
            .await
            .context("next task display number")?;
        let ws: Value = serde_json::to_value(&t.workspace_attachment_paths).unwrap_or(json!([]));
        let caps: Value = if t.capability_refs.is_empty() {
            json!([])
        } else {
            Value::Array(t.capability_refs.clone())
        };
        let imported_task_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO tasks (company_id, primary_goal_id, project_id, goal_ancestry, title, specification, workspace_attachment_paths, capability_refs, state, owner_persona, priority, display_number)
               VALUES ($1, $2, $3, $4::jsonb, $5, $6, $7::jsonb, $8::jsonb, $9, $10, $11, $12)
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(goal_uuid)
        .bind(project_uuid)
        .bind(ancestry.to_string())
        .bind(&t.title)
        .bind(&t.specification)
        .bind(SqlxJson(ws))
        .bind(SqlxJson(caps))
        .bind(&t.state)
        .bind(&t.owner_persona)
        .bind(t.priority)
        .bind(display_n)
        .fetch_one(&mut *tx)
        .await
        .context("insert task")?;
        if matches!(t.state.as_str(), "done" | "closed") {
            // A bundle import is historical reconstruction, not a live task
            // completion and not proof that an external Beads close settled.
            // Preserve the exported state, but classify it explicitly so
            // downstream projections cannot confuse it with ordinary governed
            // terminalization.
            sqlx::query(
                r#"INSERT INTO governance_events
                   (company_id,actor,action,subject_type,subject_id,payload,severity,origin)
                   VALUES($1,'bundle_import','task_terminal_historical_import','task',$2,$3,'info','system')"#,
            )
            .bind(company_id)
            .bind(imported_task_id.to_string())
            .bind(SqlxJson(json!({
                "schema": "company_os.task_terminal_historical_import.v1",
                "task_id": imported_task_id,
                "imported_state": t.state,
                "external_close_settlement": "not_attested",
            })))
            .execute(&mut *tx)
            .await
            .context("record historical terminal task import")?;
        }
    }

    let mut governance =
        super::work_package_api::bootstrap_owner_principal_in_tx(&mut tx, company_id, true)
            .await
            .context("bootstrap imported company identity")?;
    governance["memory_candidate_ids"] = json!(memory_candidate_ids);
    governance["skipped_memories"] = json!(skipped_memories);
    tx.commit().await?;
    Ok((company_id, governance))
}
