//! Goal → task-graph materialization (the ATG "plan is ledger state" lane).
//!
//! The decomposition intelligence stays in the model: an agent (or operator)
//! produces a structured plan — atomic tasks with dependency edges — and this
//! module persists it atomically as a goal + `tasks` rows + `task_dependencies`
//! edges, returning the ready frontier. From that point the plan survives
//! context resets, two agents can execute independent branches concurrently,
//! and "what is the company trying to do" is a ledger query.
//!
//! Frontier semantics: a task is ready when it is `open`, not awaiting a
//! human, not checked out mid-run, its legacy `blocked_by_task_id` (if any) is
//! finished, and every `task_dependencies` edge points at a finished task.
//! `auto_dispatch_eligible_tasks` consumes the same gates, so downstream atoms
//! unlock automatically as upstream work completes.

use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::types::Json as SqlxJson;
use sqlx::{PgPool, Row};
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

use crate::console::ConsoleState;

use super::http_tasks::next_task_display_number_tx;
use super::work_package_governance::{
    delegation_enforced_tx, governance_context_tx, redact_text, resolve_principal_tx,
    verify_principal_token_tx, with_governance, PRINCIPAL_TOKEN_HEADER, SCOPE_TASKS,
};
use super::{bad_request, db_err, no_db, verify_company};

const RECEIPT_PLAN_MATERIALIZED: &str = "authored_plan_materialized";
const MAX_ATOMS: usize = 50;

/// SQL fragment gating a task row `t` on frontier readiness with respect to
/// dependencies. Shared by the plan frontier endpoint and the auto-dispatcher.
pub(crate) use super::task_admission::FRONTIER_DEPENDENCY_GATE_SQL;

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/plan/materialize",
            post(materialize_plan),
        )
        .route(
            "/api/company/companies/:company_id/plan/frontier",
            get(plan_frontier),
        )
        .route(
            "/api/company/companies/:company_id/work-packages/principal-session",
            get(principal_session),
        )
}

#[derive(Debug, Deserialize)]
struct PlanAtom {
    /// Stable key within this plan; dependency edges reference these keys.
    key: String,
    title: String,
    #[serde(default)]
    specification: Option<String>,
    /// owner_persona for dispatch; unassigned atoms wait for routing.
    #[serde(default)]
    owner: Option<String>,
    #[serde(default)]
    depends_on: Vec<String>,
    /// Atoms whose execution is a human gate (approval) rather than agent work.
    #[serde(default)]
    requires_human: bool,
    #[serde(default)]
    priority: Option<i32>,
}

#[derive(Debug, Deserialize)]
struct MaterializePlanBody {
    goal_title: String,
    #[serde(default)]
    goal_description: Option<String>,
    atoms: Vec<PlanAtom>,
    #[serde(default)]
    actor: Option<String>,
}

/// Kahn's algorithm over atom keys: returns a topological order or the set of
/// keys stuck in a cycle.
fn topo_order(atoms: &[PlanAtom]) -> Result<Vec<usize>, Vec<String>> {
    // Trim keys/deps consistently with the handler's validation and edge
    // writes; otherwise a whitespace-padded key would drop an edge here (making
    // a real cycle look acyclic) while the trimmed cyclic edge is still
    // persisted.
    let index: HashMap<&str, usize> = atoms
        .iter()
        .enumerate()
        .map(|(i, a)| (a.key.trim(), i))
        .collect();
    let mut indegree = vec![0usize; atoms.len()];
    let mut dependents: Vec<Vec<usize>> = vec![Vec::new(); atoms.len()];
    for (i, atom) in atoms.iter().enumerate() {
        for dep in &atom.depends_on {
            let Some(&j) = index.get(dep.trim()) else {
                continue; // unknown keys rejected before this runs
            };
            indegree[i] += 1;
            dependents[j].push(i);
        }
    }
    let mut queue: Vec<usize> = indegree
        .iter()
        .enumerate()
        .filter(|(_, d)| **d == 0)
        .map(|(i, _)| i)
        .collect();
    let mut order = Vec::with_capacity(atoms.len());
    while let Some(i) = queue.pop() {
        order.push(i);
        for &next in &dependents[i] {
            indegree[next] -= 1;
            if indegree[next] == 0 {
                queue.push(next);
            }
        }
    }
    if order.len() == atoms.len() {
        Ok(order)
    } else {
        let stuck: Vec<String> = indegree
            .iter()
            .enumerate()
            .filter(|(_, d)| **d > 0)
            .map(|(i, _)| atoms[i].key.clone())
            .collect();
        Err(stuck)
    }
}

/// Transaction-owned admission for plan materialization
/// (hsm-self-resolving-principal-admission-zwzy): canonical lock first, then
/// this route's existing revalidation — in-tx principal resolution, governance
/// context, and the delegation check with its admin exemption — moved here
/// verbatim, because the mutation-auth inventory resolves revalidation through
/// named helpers and cannot see inline checks.
async fn goal_graph_mutation_guard_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    headers: &HeaderMap,
    claimed: &str,
) -> Result<(String, Value), (StatusCode, Json<Value>)> {
    super::event_provenance::install_from_headers_tx(tx, headers).await?;
    super::http_api::lock_mutation_authority_tx(tx, company_id, SCOPE_TASKS).await?;
    let (actor, auth) = resolve_principal_tx(tx, company_id, headers, claimed, "operator").await?;
    let governance = governance_context_tx(tx, company_id, &actor, SCOPE_TASKS, auth.as_ref())
        .await
        .map_err(|e| db_err("goal_graph.materialize.governance", e))?;
    if delegation_enforced_tx(tx, company_id)
        .await
        .map_err(|e| db_err("goal_graph.materialize.policy", e))?
        && governance
            .pointer("/delegation/mode")
            .and_then(Value::as_str)
            != Some("delegated")
    {
        let is_admin: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM company_agents WHERE company_id=$1 AND name=$2 AND status='active' AND lower(role) IN ('owner','admin') AND adapter_type IS NULL)",
        )
        .bind(company_id)
        .bind(&actor)
        .fetch_one(&mut **tx)
        .await
        .map_err(|e| db_err("goal_graph.materialize.admin", e))?;
        if !is_admin {
            return Err((
                StatusCode::FORBIDDEN,
                Json(json!({
                    "error":"company_os:tasks delegation required for plan materialization",
                    "code":"delegation_required",
                    "scope": SCOPE_TASKS,
                    "actor": actor,
                })),
            ));
        }
    }
    Ok((actor, governance))
}

async fn materialize_plan(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<MaterializePlanBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;

    let goal_title = body.goal_title.trim();
    if goal_title.is_empty() {
        return Err(bad_request("goal_title required"));
    }
    if body.atoms.is_empty() || body.atoms.len() > MAX_ATOMS {
        return Err(bad_request(&format!(
            "atoms must contain 1..={MAX_ATOMS} entries"
        )));
    }
    let mut seen = HashSet::new();
    for atom in &body.atoms {
        let key = atom.key.trim();
        if key.is_empty() {
            return Err(bad_request("every atom needs a non-empty key"));
        }
        if !seen.insert(key.to_string()) {
            return Err(bad_request(&format!("duplicate atom key: {key}")));
        }
        if atom.title.trim().is_empty() {
            return Err(bad_request(&format!("atom {key} needs a title")));
        }
    }
    for atom in &body.atoms {
        for dep in &atom.depends_on {
            if !seen.contains(dep.trim()) {
                return Err(bad_request(&format!(
                    "atom {} depends on unknown key: {dep}",
                    atom.key
                )));
            }
        }
    }
    let order = topo_order(&body.atoms).map_err(|stuck| {
        bad_request(&format!(
            "plan contains a dependency cycle involving: {}",
            stuck.join(", ")
        ))
    })?;

    let mut tx = pool
        .begin()
        .await
        .map_err(|e| db_err("goal_graph.materialize.begin", e))?;
    let claimed = body.actor.as_deref().unwrap_or("").trim();
    let (actor, governance) = match goal_graph_mutation_guard_tx(
        &mut tx, company_id, &headers, claimed,
    )
    .await
    {
        Ok(admitted) => admitted,
        Err((status, Json(refusal))) => {
            // The guard's tx rolls back with this error, so the receipt
            // must go through the pool (hsm-refusal-receipts-g3ki). Only
            // the identified-principal delegation denial is receipted;
            // anonymous transport failures are noise, not governance
            // decisions.
            if status == StatusCode::FORBIDDEN {
                drop(tx);
                let denied_actor = refusal["actor"].as_str().unwrap_or("unknown");
                let write = sqlx::query(
                        r#"INSERT INTO governance_events
                           (company_id,actor,action,subject_type,subject_id,payload,severity,origin)
                           VALUES($1,$2,'delegation_refused','goal_graph','plan_materialization',$3,'warning','system')"#,
                    )
                    .bind(company_id)
                    .bind(denied_actor)
                    .bind(sqlx::types::Json(json!({
                        "reason": refusal["code"].as_str().unwrap_or("delegation_required"),
                        "scope": refusal["scope"],
                        "http_status": status.as_u16(),
                        "detail": refusal,
                    })))
                    .execute(pool)
                    .await;
                if let Err(error) = write {
                    tracing::warn!(%company_id, %error, "delegation refusal receipt append failed");
                }
            }
            return Err((status, Json(refusal)));
        }
    };

    let goal_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO goals (company_id, title, description, status)
           VALUES ($1, $2, $3, 'active') RETURNING id"#,
    )
    .bind(company_id)
    .bind(redact_text(goal_title))
    .bind(body.goal_description.as_deref().map(redact_text))
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| db_err("goal_graph.materialize.goal", e))?;

    // Create tasks in topological order so edge inserts always reference
    // existing rows; collect key → task id for edge writing and the response.
    let mut task_ids: HashMap<String, (Uuid, i32)> = HashMap::new();
    for &i in &order {
        let atom = &body.atoms[i];
        let display_number = next_task_display_number_tx(&mut tx, company_id)
            .await
            .map_err(|e| db_err("goal_graph.materialize.display_number", e))?;
        let task_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO tasks
               (company_id, title, specification, state, owner_persona, priority,
                display_number, primary_goal_id, requires_human, capability_refs)
               VALUES ($1, $2, $3, 'open', $4, $5, $6, $7, $8, $9)
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(redact_text(atom.title.trim()))
        .bind(atom.specification.as_deref().map(redact_text))
        .bind(
            atom.owner
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty()),
        )
        .bind(atom.priority.unwrap_or(0))
        .bind(display_number)
        .bind(goal_id)
        .bind(atom.requires_human)
        // Goal linkage lives in primary_goal_id; keep capability_refs empty so
        // the dispatcher's skill-match probe doesn't log a spurious
        // "no matching skills" warning for every plan task. (Atoms declare no
        // skill requirements yet — that's a future field on the plan schema.)
        .bind(SqlxJson(json!([])))
        .fetch_one(&mut *tx)
        .await
        .map_err(|e| db_err("goal_graph.materialize.task", e))?;
        task_ids.insert(atom.key.trim().to_string(), (task_id, display_number));
    }
    let mut edge_count = 0i64;
    for atom in &body.atoms {
        let (task_id, _) = task_ids[atom.key.trim()];
        for dep in &atom.depends_on {
            let (dep_id, _) = task_ids[dep.trim()];
            let edge_result = sqlx::query(
                r#"INSERT INTO task_dependencies (company_id, task_id, depends_on_task_id, created_by)
                   VALUES ($1, $2, $3, $4) ON CONFLICT DO NOTHING"#,
            )
            .bind(company_id)
            .bind(task_id)
            .bind(dep_id)
            .bind(&actor)
            .execute(&mut *tx)
            .await
            .map_err(|e| db_err("goal_graph.materialize.edge", e))?;
            // ON CONFLICT DO NOTHING silently drops a duplicate depends_on entry;
            // count only rows actually persisted so the reported/receipted edge
            // total matches task_dependencies, not the raw atom.depends_on entries.
            edge_count += edge_result.rows_affected() as i64;
        }
    }

    // Trusted internal writer → origin='system' explicitly (the table now
    // defaults to 'external' so caller/legacy inserts fail closed).
    sqlx::query(
        r#"INSERT INTO governance_events (company_id, actor, action, subject_type, subject_id, payload, origin)
           VALUES ($1, $2, $3, 'goal', $4, $5, 'system')"#,
    )
    .bind(company_id)
    .bind(&actor)
    .bind(RECEIPT_PLAN_MATERIALIZED)
    .bind(goal_id.to_string())
    .bind(SqlxJson(with_governance(
        json!({
            "goal_id": goal_id,
            "atoms": body.atoms.len(),
            "edges": edge_count,
        }),
        &governance,
    )))
    .execute(&mut *tx)
    .await
    .map_err(|e| db_err("goal_graph.materialize.receipt", e))?;

    tx.commit()
        .await
        .map_err(|e| db_err("goal_graph.materialize.commit", e))?;

    let ready_frontier: Vec<&str> = body
        .atoms
        .iter()
        .filter(|a| a.depends_on.is_empty() && !a.requires_human)
        .map(|a| a.key.as_str())
        .collect();
    let tasks: Vec<Value> = body
        .atoms
        .iter()
        .map(|a| {
            let (id, display_number) = task_ids[a.key.trim()];
            json!({
                "key": a.key,
                "task_id": id,
                "display_number": display_number,
                "depends_on": a.depends_on,
                "requires_human": a.requires_human,
            })
        })
        .collect();
    Ok((
        StatusCode::CREATED,
        Json(json!({
            "ok": true,
            "schema": "hsm.company_os.goal_graph.materialize.v1",
            "goal_id": goal_id,
            "tasks": tasks,
            "edges": edge_count,
            "ready_frontier": ready_frontier,
            "persisted": { "governance_receipt": RECEIPT_PLAN_MATERIALIZED },
            "note": "the plan is now ledger state — the frontier dispatcher executes ready atoms and unlocks downstream tasks as edges resolve",
        })),
    ))
}

async fn principal_session(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let token = headers
        .get(PRINCIPAL_TOKEN_HEADER)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            (
                StatusCode::UNAUTHORIZED,
                Json(json!({"error":"principal token required"})),
            )
        })?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|e| db_err("principal_session.begin", e))?;
    let Some((token_id, principal)) = verify_principal_token_tx(&mut tx, company_id, token)
        .await
        .map_err(|e| db_err("principal_session.verify", e))?
    else {
        return Err((
            StatusCode::UNAUTHORIZED,
            Json(
                json!({"error":"invalid, expired, revoked, inactive, or company-mismatched principal token"}),
            ),
        ));
    };
    let row: (String, Uuid, Option<String>, Option<String>) = sqlx::query_as(
        r#"SELECT t.principal_kind,t.principal_id,t.expires_at::text,
                  CASE WHEN t.principal_kind='company_agent' THEN a.role
                       WHEN t.principal_kind='human_membership' THEN membership.role
                       ELSE NULL END
           FROM company_principal_tokens t
           LEFT JOIN company_agents a ON a.id=t.principal_id AND a.company_id=t.company_id
           LEFT JOIN company_human_memberships membership
             ON membership.id=t.principal_id AND membership.company_id=t.company_id
            AND t.principal_kind='human_membership' AND membership.status='active'
           WHERE t.id=$1 AND t.company_id=$2"#,
    )
    .bind(token_id)
    .bind(company_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| db_err("principal_session.metadata", e))?;
    tx.commit()
        .await
        .map_err(|e| db_err("principal_session.commit", e))?;
    Ok(Json(json!({
        "ok":true,"company_id":company_id,"principal":principal,
        "principal_kind":row.0,"principal_id":row.1,"principal_token_id":token_id,
        "expires_at":row.2,"role":row.3
    })))
}

/// Ready-frontier query shared by the API and tests; the auto-dispatcher uses
/// the same dependency gate inline in its eligibility query.
pub(crate) async fn ready_frontier_rows(
    pool: &PgPool,
    company_id: Uuid,
    limit: i64,
) -> Result<Vec<(Uuid, String, Option<String>)>, sqlx::Error> {
    let sql = format!(
        r#"SELECT t.id, t.title, COALESCE(t.checked_out_by, t.owner_persona) AS assignee
           FROM tasks t
           WHERE t.company_id = $1
             AND t.state = 'open'
             AND t.requires_human = false
             AND {FRONTIER_DEPENDENCY_GATE_SQL}
           ORDER BY t.priority DESC, t.created_at ASC
           LIMIT $2"#
    );
    let rows = sqlx::query(&sql)
        .bind(company_id)
        .bind(limit)
        .fetch_all(pool)
        .await?;
    Ok(rows
        .into_iter()
        .map(|r| {
            (
                r.get::<Uuid, _>("id"),
                r.get::<String, _>("title"),
                r.get::<Option<String>, _>("assignee"),
            )
        })
        .collect())
}

async fn plan_frontier(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let rows = ready_frontier_rows(pool, company_id, 50)
        .await
        .map_err(|e| db_err("goal_graph.frontier", e))?;
    let ready: Vec<Value> = rows
        .into_iter()
        .map(|(id, title, assignee)| json!({ "task_id": id, "title": title, "assignee": assignee }))
        .collect();
    Ok(Json(json!({
        "schema": "hsm.company_os.goal_graph.frontier.v1",
        "ready": ready,
    })))
}

#[cfg(test)]
mod tests {

    /// tbh.1 fail-closed default: seed a governed principal (agent + token +
    /// scoped delegation) so mutating handlers are reachable in tests.
    async fn governed_headers_for(
        pool: &sqlx::PgPool,
        company_id: Uuid,
        name: &str,
        scope: &str,
    ) -> HeaderMap {
        let grantor_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'delegation-root','owner','active') ON CONFLICT(company_id,name) DO UPDATE SET status='active', role='owner' RETURNING id",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .unwrap();
        let agent_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,$2,'worker','active') ON CONFLICT(company_id,name) DO UPDATE SET status='active' RETURNING id",
        )
        .bind(company_id)
        .bind(name)
        .fetch_one(pool)
        .await
        .unwrap();
        let token = format!("hsmp_gov_{}_{}", name, Uuid::new_v4().simple());
        sqlx::query(
            "INSERT INTO company_principal_tokens(company_id,principal,token_hash,created_by,principal_kind,principal_id) VALUES($1,$2,$3,'test','company_agent',$4)",
        )
        .bind(company_id)
        .bind(name)
        .bind(crate::company_os::work_package_governance::hash_principal_token(&token))
        .bind(agent_id)
        .execute(pool)
        .await
        .unwrap();
        sqlx::query(
            r#"INSERT INTO company_delegations
               (company_id,grantor,grantee,action_scope,expires_at,
                grantor_kind,grantor_id,grantee_kind,grantee_id)
               VALUES ($1,'delegation-root',$2,$3,now()+interval '1 hour',
                       'company_agent',$4,'company_agent',$5)
               ON CONFLICT DO NOTHING"#,
        )
        .bind(company_id)
        .bind(name)
        .bind(scope)
        .bind(grantor_id)
        .bind(agent_id)
        .execute(pool)
        .await
        .unwrap();
        let mut headers = HeaderMap::new();
        headers.insert(
            crate::company_os::work_package_governance::PRINCIPAL_TOKEN_HEADER,
            token.parse().unwrap(),
        );
        headers
    }
    use super::*;

    fn atom(key: &str, deps: &[&str]) -> PlanAtom {
        PlanAtom {
            key: key.to_string(),
            title: format!("Atom {key}"),
            specification: None,
            owner: Some("worker".to_string()),
            depends_on: deps.iter().map(|s| s.to_string()).collect(),
            requires_human: false,
            priority: None,
        }
    }

    #[test]
    fn topo_order_accepts_dags_and_rejects_cycles() {
        let ok = topo_order(&[atom("a", &[]), atom("b", &["a"]), atom("c", &["a", "b"])]);
        assert!(ok.is_ok());
        let cycle = topo_order(&[atom("a", &["c"]), atom("b", &["a"]), atom("c", &["b"])]);
        let stuck = cycle.expect_err("cycle must be rejected");
        assert_eq!(stuck.len(), 3);
    }

    /// hsm-refusal-receipts-g3ki: the goal-graph delegation denial must land a
    /// `delegation_refused` governance event, not just an HTTP 403 — the
    /// guard's tx rolls back, so the receipt goes through the pool.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn undelegated_plan_materialization_is_refused_and_receipted(pool: sqlx::PgPool) {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ('goal-graph-refusal', 'Goal Graph Refusal') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("seed company");
        // Token-bound worker, no company_os:tasks delegation; enforcement
        // defaults ON (tbh.1).
        let agent_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'worker_probe','worker','active') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let token = format!("hsmp_gov_refusal_{}", Uuid::new_v4().simple());
        sqlx::query(
            "INSERT INTO company_principal_tokens(company_id,principal,token_hash,created_by,principal_kind,principal_id) VALUES($1,'worker_probe',$2,'test','company_agent',$3)",
        )
        .bind(company_id)
        .bind(crate::company_os::work_package_governance::hash_principal_token(&token))
        .bind(agent_id)
        .execute(&pool)
        .await
        .unwrap();
        let mut headers = HeaderMap::new();
        headers.insert(
            crate::company_os::work_package_governance::PRINCIPAL_TOKEN_HEADER,
            token.parse().unwrap(),
        );
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-goal-graph-refusal-test"),
            Some(pool.clone()),
        );

        let (status, Json(refusal)) = materialize_plan(
            State(state),
            Path(company_id),
            headers,
            Json(MaterializePlanBody {
                goal_title: "Refused plan".to_string(),
                goal_description: None,
                actor: Some("worker_probe".to_string()),
                atoms: vec![atom("only", &[])],
            }),
        )
        .await
        .unwrap_err();
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(refusal["code"], "delegation_required");

        let (actor, payload): (String, sqlx::types::Json<Value>) = sqlx::query_as(
            "SELECT actor,payload FROM governance_events \
             WHERE company_id=$1 AND action='delegation_refused' \
               AND subject_type='goal_graph' AND subject_id='plan_materialization'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("refusal must be ledgered, not just returned to the caller");
        assert_eq!(actor, "worker_probe");
        assert_eq!(payload.0["reason"], "delegation_required");
        assert_eq!(payload.0["http_status"], 403);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn materialize_persists_graph_and_frontier_respects_edges(pool: sqlx::PgPool) {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ('goal-graph', 'Goal Graph') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("seed company");
        let governed = governed_headers_for(
            &pool,
            company_id,
            "operator",
            crate::company_os::work_package_governance::SCOPE_TASKS,
        )
        .await;
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-goal-graph-test"),
            Some(pool.clone()),
        );

        let (status, Json(resp)) = materialize_plan(
            State(state.clone()),
            Path(company_id),
            governed.clone(),
            Json(MaterializePlanBody {
                goal_title: "Launch in Quebec".to_string(),
                goal_description: None,
                actor: Some("operator".to_string()),
                atoms: vec![
                    atom("research", &[]),
                    atom("legal", &[]),
                    atom("launch", &["research", "legal"]),
                ],
            }),
        )
        .await
        .expect("materialize");
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(resp["edges"], json!(2));
        assert_eq!(
            resp["ready_frontier"],
            json!(["research", "legal"]),
            "atoms without dependencies form the initial frontier"
        );

        // The persisted frontier agrees: launch is NOT ready while deps are open.
        let ready = ready_frontier_rows(&pool, company_id, 50)
            .await
            .expect("frontier");
        let titles: Vec<&str> = ready.iter().map(|(_, t, _)| t.as_str()).collect();
        assert!(titles.contains(&"Atom research") && titles.contains(&"Atom legal"));
        assert!(
            !titles.contains(&"Atom launch"),
            "dependent atom must stay off the frontier until its edges resolve"
        );

        // Finish the deps → launch unlocks with no other mutation.
        sqlx::query("UPDATE tasks SET state='done' WHERE company_id=$1 AND title IN ('Atom research','Atom legal')")
            .bind(company_id)
            .execute(&pool)
            .await
            .expect("finish deps");
        let ready = ready_frontier_rows(&pool, company_id, 50)
            .await
            .expect("frontier");
        let titles: Vec<&str> = ready.iter().map(|(_, t, _)| t.as_str()).collect();
        assert!(
            titles.contains(&"Atom launch"),
            "frontier must advance as edges resolve"
        );

        // Receipt landed as a trusted internal write.
        let receipts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events WHERE company_id=$1 AND action=$2 AND origin='system'",
        )
        .bind(company_id)
        .bind(RECEIPT_PLAN_MATERIALIZED)
        .fetch_one(&pool)
        .await
        .expect("receipts");
        assert_eq!(receipts, 1);

        // A cyclic plan is refused outright.
        let denied = materialize_plan(
            State(state),
            Path(company_id),
            governed.clone(),
            Json(MaterializePlanBody {
                goal_title: "Cycle".to_string(),
                goal_description: None,
                actor: None,
                atoms: vec![atom("x", &["y"]), atom("y", &["x"])],
            }),
        )
        .await;
        let (status, _) = denied.expect_err("cycle rejected");
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn enforced_materialization_requires_tasks_delegation_before_writes(pool: sqlx::PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO companies(slug,display_name,metadata)
               VALUES('goal-delegation','Goal Delegation','{"work_package_policy":{"enforce_delegation":true}}')
               RETURNING id"#,
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let worker_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role) VALUES($1,'worker','worker') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let token = "hsmp_goal_undelegated_worker";
        sqlx::query(
            "INSERT INTO company_principal_tokens(company_id,principal,token_hash,created_by,principal_kind,principal_id) VALUES($1,'worker',$2,'test','company_agent',$3)",
        )
        .bind(company_id)
        .bind(super::super::work_package_governance::hash_principal_token(token))
        .bind(worker_id)
        .execute(&pool)
        .await
        .unwrap();
        let mut headers = HeaderMap::new();
        headers.insert(
            super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
            token.parse().unwrap(),
        );
        let state = ConsoleState::new("/tmp/hsm-goal-delegation".into(), Some(pool.clone()));
        let denied = materialize_plan(
            State(state),
            Path(company_id),
            headers,
            Json(MaterializePlanBody {
                goal_title: "Must not persist".into(),
                goal_description: None,
                atoms: vec![atom("root", &[])],
                actor: Some("worker".into()),
            }),
        )
        .await
        .expect_err("undelegated worker must be rejected");
        assert_eq!(denied.0, StatusCode::FORBIDDEN);
        let goals: i64 = sqlx::query_scalar("SELECT count(*) FROM goals WHERE company_id=$1")
            .bind(company_id)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(goals, 0, "authority must be checked before ledger writes");
    }

    /// AG-3: `role` on a model-backed agent is a job title, not authority.
    /// With delegation enforcement on and no `company_os:tasks` delegation
    /// granted, an `admin`-titled agent wired to a model adapter is refused
    /// exactly like the plain worker in
    /// `enforced_materialization_requires_tasks_delegation_before_writes`,
    /// not exempted the way a human admin would be.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn a_model_backed_admin_cannot_bypass_delegation_enforcement(pool: sqlx::PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO companies(slug,display_name,metadata)
               VALUES('goal-delegation-model-admin','Goal Delegation Model Admin',
                      '{"work_package_policy":{"enforce_delegation":true}}')
               RETURNING id"#,
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let admin_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,adapter_type) VALUES($1,'model-admin','admin','claude_code') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let token = "hsmp_goal_undelegated_model_admin";
        sqlx::query(
            "INSERT INTO company_principal_tokens(company_id,principal,token_hash,created_by,principal_kind,principal_id) VALUES($1,'model-admin',$2,'test','company_agent',$3)",
        )
        .bind(company_id)
        .bind(super::super::work_package_governance::hash_principal_token(token))
        .bind(admin_id)
        .execute(&pool)
        .await
        .unwrap();
        let mut headers = HeaderMap::new();
        headers.insert(
            super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
            token.parse().unwrap(),
        );
        let state = ConsoleState::new(
            "/tmp/hsm-goal-delegation-model-admin".into(),
            Some(pool.clone()),
        );

        let denied = materialize_plan(
            State(state.clone()),
            Path(company_id),
            headers.clone(),
            Json(MaterializePlanBody {
                goal_title: "Must not persist".into(),
                goal_description: None,
                atoms: vec![atom("root", &[])],
                actor: Some("model-admin".into()),
            }),
        )
        .await
        .expect_err("a model-backed admin holds no tasks delegation and must be rejected");
        assert_eq!(denied.0, StatusCode::FORBIDDEN);
        assert_eq!(denied.1 .0["code"], "delegation_required");
        let goals: i64 = sqlx::query_scalar("SELECT count(*) FROM goals WHERE company_id=$1")
            .bind(company_id)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(goals, 0, "authority must be checked before ledger writes");

        // hsm-refusal-receipts-g3ki: the same receipt shape sibling refusals
        // assert for this path.
        let (actor, payload): (String, sqlx::types::Json<Value>) = sqlx::query_as(
            "SELECT actor,payload FROM governance_events \
             WHERE company_id=$1 AND action='delegation_refused' \
               AND subject_type='goal_graph' AND subject_id='plan_materialization'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("refusal must be ledgered, not just returned to the caller");
        assert_eq!(actor, "model-admin");
        assert_eq!(payload.0["reason"], "delegation_required");
        assert_eq!(payload.0["http_status"], 403);

        // Positive control: stripping the adapter binding restores the same
        // admin-titled identity's exemption from delegation enforcement, and
        // materialization now succeeds outright.
        sqlx::query("UPDATE company_agents SET adapter_type=NULL WHERE id=$1")
            .bind(admin_id)
            .execute(&pool)
            .await
            .unwrap();
        let allowed = materialize_plan(
            State(state),
            Path(company_id),
            headers,
            Json(MaterializePlanBody {
                goal_title: "Now persists".into(),
                goal_description: None,
                atoms: vec![atom("root", &[])],
                actor: Some("model-admin".into()),
            }),
        )
        .await
        .expect("a human-equivalent admin is exempt from delegation enforcement");
        assert_eq!(allowed.0, StatusCode::CREATED);
        let goals_after: i64 = sqlx::query_scalar("SELECT count(*) FROM goals WHERE company_id=$1")
            .bind(company_id)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(goals_after, 1);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn materialize_response_excludes_human_gates_from_ready_frontier(pool: sqlx::PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('goal-human-frontier','Goal Human Frontier') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let governed = governed_headers_for(
            &pool,
            company_id,
            "operator",
            crate::company_os::work_package_governance::SCOPE_TASKS,
        )
        .await;
        let mut human = atom("approval", &[]);
        human.requires_human = true;
        let state = ConsoleState::new("/tmp/hsm-goal-human-frontier".into(), Some(pool));
        let (_, Json(response)) = materialize_plan(
            State(state),
            Path(company_id),
            governed.clone(),
            Json(MaterializePlanBody {
                goal_title: "Human gated".into(),
                goal_description: None,
                atoms: vec![human, atom("work", &[])],
                actor: None,
            }),
        )
        .await
        .unwrap();
        assert_eq!(response["ready_frontier"], json!(["work"]));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn task_dependency_company_must_match_both_tasks(pool: sqlx::PgPool) {
        let company_a: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('dep-tenant-a','A') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let company_b: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('dep-tenant-b','B') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let task_a: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,priority,display_number) VALUES($1,'A','open',0,1) RETURNING id",
        ).bind(company_a).fetch_one(&pool).await.unwrap();
        let task_b: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,priority,display_number) VALUES($1,'B','open',0,1) RETURNING id",
        ).bind(company_b).fetch_one(&pool).await.unwrap();
        let result = sqlx::query(
            "INSERT INTO task_dependencies(company_id,task_id,depends_on_task_id) VALUES($1,$2,$3)",
        )
        .bind(company_a)
        .bind(task_a)
        .bind(task_b)
        .execute(&pool)
        .await;
        assert!(
            result.is_err(),
            "cross-company dependency must be rejected by the database"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn principal_session_validates_and_binds_token_to_company(pool: sqlx::PgPool) {
        let company_a: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('session-a','A') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let company_b: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('session-b','B') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let owner_id: Uuid = sqlx::query_scalar("INSERT INTO company_agents(company_id,name,role) VALUES($1,'owner','owner') RETURNING id").bind(company_a).fetch_one(&pool).await.unwrap();
        let token = "hsmp_principal_session_test";
        sqlx::query("INSERT INTO company_principal_tokens(company_id,principal,token_hash,created_by,principal_kind,principal_id) VALUES($1,'owner',$2,'test','company_agent',$3)")
            .bind(company_a).bind(super::super::work_package_governance::hash_principal_token(token)).bind(owner_id).execute(&pool).await.unwrap();
        let state = ConsoleState::new("/tmp/session".into(), Some(pool));
        let mut headers = HeaderMap::new();
        headers.insert(PRINCIPAL_TOKEN_HEADER, token.parse().unwrap());
        let Json(valid) = principal_session(State(state.clone()), Path(company_a), headers.clone())
            .await
            .unwrap();
        assert_eq!(valid["principal"], "owner");
        assert_eq!(valid["company_id"], json!(company_a));
        assert_eq!(valid["role"], "owner");
        let denied = principal_session(State(state), Path(company_b), headers)
            .await
            .unwrap_err();
        assert_eq!(denied.0, StatusCode::UNAUTHORIZED);
    }
}
