//! Operator runtime console — aggregated services, queues, and recent errors.
//!
//! `GET /api/company/companies/:company_id/runtime/console`

use axum::{
    extract::{Path, State},
    http::StatusCode,
    routing::get,
    Json, Router,
};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::console::ConsoleState;

mod rust_space;

use super::{
    agent_runtime, db_err, execution_controller, model_gateway, no_db, python_ffi,
    structured_runtime, verify_company,
};

#[derive(sqlx::FromRow)]
struct QueueCountRow {
    view_key: String,
    count: i64,
}

#[derive(sqlx::FromRow)]
struct FailureRow {
    id: Uuid,
    failure_class: String,
    confidence: Option<f64>,
    created_at: String,
}

#[derive(sqlx::FromRow)]
struct TaskErrorRow {
    id: Uuid,
    title: String,
    state: String,
    log_tail: Option<String>,
    updated_at: String,
}

fn env_flag_enabled(key: &str) -> bool {
    matches!(
        std::env::var(key).ok().as_deref().map(str::trim),
        Some("1" | "true" | "TRUE" | "yes" | "on")
    )
}

fn env_present(key: &str) -> bool {
    std::env::var(key)
        .ok()
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false)
}

fn optional_lane_status(id: &str) -> (&'static str, &'static str) {
    match id {
        "hsm_native_worker" => ("default", "Core Company OS path"),
        "rlm_repl"
            if env_flag_enabled("HSM_EXECUTOR")
                || std::env::var("HSM_CONSOLE_CODE_AGENT").ok().as_deref() == Some("rlm_repl") =>
        {
            ("enabled", "Executor/code-agent lane is active")
        }
        "rlm_repl" => (
            "off",
            "Opt-in with HSM_EXECUTOR=1 and HSM_CONSOLE_CODE_AGENT=rlm_repl",
        ),
        // Task execution refuses claude_harness/ax_harness with 410, so no env
        // setting makes this a usable lane; HSM_CLAUDE_HARNESS=1 only starts the
        // standalone eval sidecar.
        "claude_ax" => ("retired", execution_controller::LEGACY_HARNESS_REFUSAL),
        "openrouter"
            if std::env::var("HSM_AGENT_CHAT_PROVIDER").ok().as_deref() == Some("openrouter") =>
        {
            if env_present("OPENROUTER_API_KEY") || env_present("HSM_OPENROUTER_API_KEY") {
                ("enabled", "Cloud model lane is active")
            } else {
                (
                    "missing_provider",
                    "OpenRouter selected but API key is missing",
                )
            }
        }
        "openrouter" => ("off", "Opt-in with HSM_AGENT_CHAT_PROVIDER=openrouter"),
        "baselayer" if env_present("HSM_BASELAYER_API_URL") || env_present("BASELAYER_API_URL") => {
            if env_present("HSM_BASELAYER_API_KEY") || env_present("BASELAYER_API_KEY") {
                ("enabled", "BaseLayer provider configured")
            } else {
                (
                    "missing_provider",
                    "BaseLayer URL configured without API key",
                )
            }
        }
        "baselayer" => ("off", "Provider-backed optional browser/session lane"),
        "intel_prefixes"
            if env_present("HSM_CODEGRAPH_URL")
                || env_present("HSM_GRAPHIFY_URL")
                || env_present("HSM_GRAPHJIN_URL")
                || env_flag_enabled("HSM_OSIRIS_ENABLED") =>
        {
            (
                "enabled",
                "One or more intelligence prefixes are configured",
            )
        }
        "intel_prefixes" => ("off", "Optional context prefixes are disabled"),
        "harbor" if env_flag_enabled("HSM_HARBOR") || env_flag_enabled("HSM_HARBOR_VERIFIER") => {
            ("enabled", "Harbor verifier lane is active")
        }
        "harbor" => ("off", "Opt-in verifier lane"),
        "sglang" if env_present("SGLANG_BASE_URL") || env_present("HSM_SGLANG_URL") => (
            "experimental",
            "Experimental SGLang/Nemotron lane configured",
        ),
        "sglang" => ("off", "Experimental model lane is disabled"),
        "vllm" if env_present("HSM_VLLM_BASE_URL") => (
            "enabled",
            "vLLM OpenAI-compatible inference lane configured",
        ),
        "vllm" => ("off", "Opt-in with HSM_AGENT_CHAT_PROVIDER=vllm"),
        "opencode" if env_flag_enabled("HSM_OPENCODE_ESCALATION") => {
            ("enabled", "OpenCode escalation is active")
        }
        "opencode" => ("off", "Opt-in escalation lane"),
        "asupersync" if cfg!(feature = "asupersync-runtime") => (
            "default",
            "Upstream asupersync feature-linked as the structured executor",
        ),
        "asupersync" => (
            "default",
            "Company OS owned-region structured runtime is default; upstream asupersync crate is feature-gated",
        ),
        "gepa_service" if env_present("HSM_GEPA_SERVICE_URL") => {
            ("enabled", "GEPA optimizer service configured")
        }
        "gepa_service" => ("off", "Optional optimizer bridge; set HSM_GEPA_SERVICE_URL"),
        "browser_shim"
            if env_present("HSM_BROWSER_SHIM_URL")
                || env_present("HSM_HEADLESS_BROWSER_SHIM_URL") =>
        {
            ("enabled", "Browser snapshot shim configured")
        }
        "browser_shim" => (
            "off",
            "Optional headless_chrome/fantoccini-compatible snapshot shim",
        ),
        "python_ffi" if cfg!(feature = "python-ffi") => {
            ("enabled", "PyO3 embedded Python bridge compiled")
        }
        "python_ffi" => (
            "off",
            "Feature-gated PyO3 bridge; default keeps Python out of process",
        ),
        "promotion_registry" => (
            "default",
            "Held-out snapshot promotion registry routes are available",
        ),
        _ => ("off", "Optional lane"),
    }
}

fn optional_lanes_json() -> Vec<Value> {
    [
        ("hsm_native_worker", "HSM native worker", "Default worker"),
        ("rlm_repl", "RLM REPL", "Optional code executor"),
        (
            "claude_ax",
            "Claude/Ax",
            "Retired sidecar harness (eval tooling)",
        ),
        ("openrouter", "OpenRouter", "Optional cloud models"),
        (
            "baselayer",
            "BaseLayer",
            "Optional browser/session provider",
        ),
        (
            "intel_prefixes",
            "Graph/intel prefixes",
            "Optional context producers",
        ),
        ("harbor", "Harbor", "Optional verifier"),
        ("sglang", "SGLang/Nemotron", "Experimental model lane"),
        ("vllm", "vLLM", "Cache-aware local inference lane"),
        ("opencode", "OpenCode", "Optional escalation"),
        (
            "asupersync",
            "Owned regions",
            "Default structured execution",
        ),
        ("gepa_service", "GEPA service", "Optional optimizer service"),
        (
            "browser_shim",
            "Browser snapshot shim",
            "Optional Rust browser capture",
        ),
        (
            "python_ffi",
            "PyO3 bridge",
            "Optional in-process Python bridge",
        ),
        (
            "promotion_registry",
            "Promotion registry",
            "Held-out snapshot A/B records",
        ),
    ]
    .into_iter()
    .map(|(id, label, role)| {
        let (status, note) = optional_lane_status(id);
        json!({
            "id": id,
            "label": label,
            "role": role,
            "status": status,
            "note": note,
        })
    })
    .collect()
}

async fn get_runtime_console(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;

    let postgres_ok = sqlx::query_scalar::<_, i32>("SELECT 1")
        .fetch_one(pool)
        .await
        .is_ok();

    let mut services: Vec<Value> = vec![
        json!({
            "id": "postgres",
            "label": "PostgreSQL",
            "status": if postgres_ok { "ok" } else { "error" },
            "kind": "database",
        }),
        json!({
            "id": "model_gateway",
            "label": "Model gateway",
            "status": "ok",
            "kind": "llm",
            "detail": model_gateway::gateway_status_json(),
        }),
        json!({
            "id": "agent_runtime",
            "label": "Agent runtime",
            "status": "ok",
            "kind": "worker",
            "detail": agent_runtime::agent_runtime_status_json(),
        }),
        json!({
            "id": "python_ffi",
            "label": "PyO3 bridge",
            "status": if cfg!(feature = "python-ffi") { "ok" } else { "off" },
            "kind": "ffi",
            "detail": python_ffi::python_ffi_status_json(),
        }),
        json!({
            "id": "structured_runtime",
            "label": "Structured runtime",
            "status": if env_flag_enabled("HSM_ASUPERSYNC_RUNTIME") { "experimental" } else { "ok" },
            "kind": "runtime",
            "detail": structured_runtime::structured_runtime_status_json(),
        }),
    ];

    for b in execution_controller::list_backends() {
        services.push(json!({
            "id": b.id,
            "label": b.label,
            "status": if b.available { "ok" } else { "degraded" },
            "kind": b.kind,
            "endpoint": b.endpoint,
            "notes": b.notes,
        }));
    }

    #[derive(sqlx::FromRow)]
    struct DaemonSvcRow {
        device_id: String,
        agent_ref: String,
        computed_offline: bool,
        execution_backend: Option<String>,
        execution_endpoint: Option<String>,
    }
    let daemon_rows = sqlx::query_as::<_, DaemonSvcRow>(
        r#"SELECT device_id, agent_ref,
                  (EXTRACT(EPOCH FROM (now() - last_heartbeat_at)) > 60 OR status = 'offline') AS computed_offline,
                  execution_backend, execution_endpoint
           FROM runtime_daemons
           WHERE company_id = $1
           ORDER BY last_heartbeat_at DESC
           LIMIT 32"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(|error| db_err("runtime_console.daemon_rows", error))?;

    for d in daemon_rows {
        services.push(json!({
            "id": format!("daemon:{}:{}", d.device_id, d.agent_ref),
            "label": format!("Daemon {}", d.agent_ref),
            "status": if d.computed_offline { "offline" } else { "ok" },
            "kind": "hsm_daemon",
            "endpoint": d.execution_endpoint,
            "detail": {
                "device_id": d.device_id,
                "execution_backend": d.execution_backend,
            },
        }));
    }

    let queue_counts = sqlx::query_as::<_, QueueCountRow>(
        r#"SELECT view_key, count FROM (
             SELECT 'human_inbox' AS view_key, COUNT(*)::bigint AS count
             FROM tasks WHERE company_id = $1
               AND state NOT IN ('done','closed','cancelled')
               AND (requires_human OR state IN ('waiting_admin','blocked'))
             UNION ALL
             SELECT 'open_tasks', COUNT(*)::bigint FROM tasks
             WHERE company_id = $1 AND state NOT IN ('done','closed','cancelled')
             UNION ALL
             SELECT 'overdue', COUNT(*)::bigint FROM tasks
             WHERE company_id = $1 AND state NOT IN ('done','closed','cancelled')
               AND due_at IS NOT NULL AND due_at < now()
             UNION ALL
             SELECT 'checked_out', COUNT(*)::bigint FROM tasks
             WHERE company_id = $1 AND checked_out_by IS NOT NULL AND state = 'in_progress'
             UNION ALL
             SELECT 'email_pending', COUNT(*)::bigint FROM company_email_operator_queue
             WHERE company_id = $1 AND status IN ('pending_draft','pending_approval')
           ) q"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(|error| db_err("runtime_console.queue_counts", error))?;

    let queues: Vec<Value> = queue_counts
        .iter()
        .map(|q| json!({ "view": q.view_key, "count": q.count }))
        .collect();

    let failures = sqlx::query_as::<_, FailureRow>(
        r#"SELECT id, failure_class, confidence::float8, created_at::text
           FROM run_failure_events
           WHERE company_id = $1 AND created_at >= NOW() - INTERVAL '7 days'
           ORDER BY created_at DESC LIMIT 25"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(|error| db_err("runtime_console.failures", error))?;

    let task_errors = sqlx::query_as::<_, TaskErrorRow>(
        r#"SELECT t.id, t.title, t.state, s.log_tail, t.updated_at::text
           FROM tasks t
           LEFT JOIN task_run_snapshots s ON s.task_id = t.id
           WHERE t.company_id = $1 AND t.state IN ('blocked','waiting_admin')
             AND t.updated_at >= NOW() - INTERVAL '7 days'
           ORDER BY t.updated_at DESC LIMIT 15"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(|error| db_err("runtime_console.task_errors", error))?;

    let mut last_errors: Vec<Value> = Vec::new();
    for f in &failures {
        last_errors.push(json!({
            "kind": "run_failure",
            "id": f.id,
            "title": f.failure_class,
            "detail": f.confidence,
            "at": f.created_at,
        }));
    }
    for t in &task_errors {
        let tail = t.log_tail.as_deref().unwrap_or("");
        let tail: String = tail
            .chars()
            .rev()
            .take(400)
            .collect::<String>()
            .chars()
            .rev()
            .collect();
        last_errors.push(json!({
            "kind": "task",
            "id": t.id,
            "title": t.title,
            "state": t.state,
            "log_tail": tail,
            "at": t.updated_at,
        }));
    }
    last_errors.sort_by(|a, b| {
        let ta = a.get("at").and_then(|v| v.as_str()).unwrap_or("");
        let tb = b.get("at").and_then(|v| v.as_str()).unwrap_or("");
        tb.cmp(ta)
    });
    last_errors.truncate(30);

    Ok(Json(json!({
        "company_id": company_id,
        "generated_at": chrono::Utc::now().to_rfc3339(),
        "services": services,
        "optional_lanes": optional_lanes_json(),
        "queues": queues,
        "last_errors": last_errors,
        "postgres_ok": postgres_ok,
    })))
}

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/runtime/console",
            get(get_runtime_console),
        )
        .merge(rust_space::router())
}

#[cfg(test)]
mod tests {
    use super::optional_lane_status;

    #[test]
    fn claude_ax_lane_is_retired_because_task_execution_refuses_it() {
        let (status, note) = optional_lane_status("claude_ax");
        assert_eq!(
            status, "retired",
            "claude_ax must not report a usable lane while execute refuses it: {note}"
        );
        assert!(
            note.contains("isolated from Company task settlement"),
            "the lane note must carry the 410 refusal reason: {note}"
        );
    }
}
