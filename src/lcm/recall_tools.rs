//! LCM retrieval tools — expose archived context back to the agent on demand.
//!
//! Three tools implement the lossless half of LCM:
//!   lcm_recall   — fetch full content of specific archived DAG nodes by ID
//!   lcm_search   — grep/regex search across the entire immutable DAG store
//!   trace_recall — fetch agent_run_trace_steps from Postgres by run_id + turns
//!
//! The tools are constructed via `make_recall_tools()` and registered with
//! `AgentLoop::with_tools()` / `add_tool()` at worker startup.

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{json, Value};
use tokio::sync::RwLock;
use uuid::Uuid;

use super::{LcmContext, NodeType};
use crate::agent_core::{Tool, ToolError, ToolHandler};
use crate::company_os::trace_store;

// ── lcm_recall ────────────────────────────────────────────────────────────────

/// Fetches full content for specific archived DAG nodes by ID.
///
/// Node IDs appear in `[LCM COMPACTION: ...]` markers in the active context.
/// Can also expand summary nodes recursively to get their original messages.
#[derive(Debug)]
pub struct LcmRecallTool {
    lcm: Arc<RwLock<LcmContext>>,
}

#[async_trait]
impl ToolHandler for LcmRecallTool {
    async fn execute(&self, args: &Value) -> Result<String, ToolError> {
        let node_ids: Vec<String> = match args.get("node_ids") {
            Some(Value::Array(arr)) => arr
                .iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect(),
            _ => {
                return Err(ToolError::InvalidArguments(
                    "node_ids must be a non-empty string array".into(),
                ))
            }
        };

        if node_ids.is_empty() {
            return Err(ToolError::InvalidArguments("node_ids is empty".into()));
        }

        let lcm = self.lcm.read().await;
        let mut out = String::new();
        let mut found = 0usize;

        for nid in &node_ids {
            match lcm.dag.nodes.get(nid) {
                None => {
                    out.push_str(&format!("[node {nid}: not found]\n\n"));
                }
                Some(node) => {
                    found += 1;
                    match &node.node_type {
                        NodeType::Message { role, content, .. } => {
                            out.push_str(&format!("[{role}] {content}\n\n"));
                        }
                        NodeType::Summary {
                            summary_text,
                            source_ids,
                            ..
                        } => {
                            out.push_str(&format!(
                                "[summary of {} archived nodes]\n{summary_text}\n\n",
                                source_ids.len()
                            ));
                            // Also render the original messages the summary covers
                            for src_id in source_ids {
                                if let Some(src) = lcm.dag.nodes.get(src_id) {
                                    if let NodeType::Message { role, content, .. } = &src.node_type
                                    {
                                        let preview: String = content.chars().take(400).collect();
                                        out.push_str(&format!(
                                            "  [{role}] {preview}{}\n",
                                            if content.len() > 400 { "…" } else { "" }
                                        ));
                                    }
                                }
                            }
                            out.push('\n');
                        }
                        NodeType::CompactionPointer {
                            summary_text,
                            archived_node_ids,
                            admission,
                            ..
                        } => {
                            out.push_str(&format!(
                                "[compaction pointer — {} archived nodes]\n{summary_text}\n",
                                archived_node_ids.len()
                            ));
                            if let Some(receipt) = admission {
                                let verdict =
                                    format!("{:?}", receipt.report.verdict).to_lowercase();
                                out.push_str(&format!(
                                    "[admission: verdict={verdict} preserved={}/{} losses={} rollback leaf: {}]\n",
                                    receipt.report.preserved,
                                    receipt.report.expected,
                                    receipt.report.losses.len(),
                                    receipt.rollback_leaf
                                ));
                            }
                            out.push('\n');
                        }
                        NodeType::LargeFile {
                            path,
                            exploration_summary,
                            ..
                        } => {
                            out.push_str(&format!("[file: {path}]\n{exploration_summary}\n\n"));
                        }
                    }
                }
            }
        }

        if found == 0 {
            return Err(ToolError::ExecutionError(
                "none of the given node IDs were found in the context DAG".into(),
            ));
        }
        Ok(out)
    }
}

// ── lcm_search ────────────────────────────────────────────────────────────────

/// Searches the entire immutable DAG (including compacted turns) by keyword or regex.
///
/// Returns matching node IDs and content previews. Use the IDs with `lcm_recall`
/// to fetch full content.
#[derive(Debug)]
pub struct LcmSearchTool {
    lcm: Arc<RwLock<LcmContext>>,
}

#[async_trait]
impl ToolHandler for LcmSearchTool {
    async fn execute(&self, args: &Value) -> Result<String, ToolError> {
        let query = args
            .get("query")
            .and_then(|v| v.as_str())
            .ok_or_else(|| ToolError::InvalidArguments("query must be a string".into()))?;

        let max_results = args
            .get("max_results")
            .and_then(|v| v.as_u64())
            .unwrap_or(10) as usize;

        let lcm = self.lcm.read().await;
        let hits = lcm
            .grep(query)
            .ok_or_else(|| ToolError::InvalidArguments(format!("invalid regex: {query}")))?;

        if hits.is_empty() {
            return Ok(format!(
                "No matches found for \"{query}\" across {total} DAG nodes.",
                total = lcm.dag.nodes.len()
            ));
        }

        let count = hits.len().min(max_results);
        let mut out = format!(
            "{} match(es) for \"{query}\" (showing {count}):\n\n",
            hits.len()
        );

        for (node_id, content) in hits.into_iter().take(max_results) {
            let preview: String = content.chars().take(300).collect();
            let ellipsis = if content.len() > 300 { "…" } else { "" };
            out.push_str(&format!("node_id={node_id}\n{preview}{ellipsis}\n\n"));
        }

        out.push_str("To retrieve full content: lcm_recall({\"node_ids\": [\"<node_id>\", ...]})");
        Ok(out)
    }
}

// ── trace_recall ──────────────────────────────────────────────────────────────

/// Fetches recorded agent_run trace steps from Postgres.
///
/// Useful for retrieving exact tool inputs/outputs from earlier turns that were
/// compacted out of the active context. `trace_id` defaults to the current run
/// if omitted in args.
#[derive(Debug, Clone)]
pub struct TraceRecallTool {
    pool: sqlx::PgPool,
    /// Immutable tenant scope supplied by the server, never by tool arguments.
    company_id: Uuid,
    /// Default trace_id (current run). Can be overridden per call via args.
    default_trace_id: Option<Uuid>,
}

#[async_trait]
impl ToolHandler for TraceRecallTool {
    async fn execute(&self, args: &Value) -> Result<String, ToolError> {
        // Resolve trace_id: args override > default
        let trace_id: Uuid = match args.get("trace_id").and_then(|v| v.as_str()) {
            Some(s) => Uuid::parse_str(s)
                .map_err(|_| ToolError::InvalidArguments(format!("invalid UUID: {s}")))?,
            None => self.default_trace_id.ok_or_else(|| {
                ToolError::InvalidArguments(
                    "trace_id is required (or start the agent with a run_id to use as default)"
                        .into(),
                )
            })?,
        };

        // Optional turn filter
        let turns: Option<Vec<i16>> = args.get("turns").and_then(|v| {
            v.as_array().map(|arr| {
                arr.iter()
                    .filter_map(|x| x.as_i64().map(|n| n as i16))
                    .collect()
            })
        });

        let all_steps =
            trace_store::load_trace_steps_for_company(&self.pool, self.company_id, trace_id)
                .await
                .map_err(|error| {
                    ToolError::ExecutionError(format!(
                        "failed to load trace steps for trace_id={trace_id}: {error}"
                    ))
                })?;

        if all_steps.is_empty() {
            return Ok(format!(
                "No trace steps found for trace_id={trace_id}. \
                 The run may not have been persisted yet or the ID is incorrect."
            ));
        }

        // Filter by turns if requested
        let steps: Vec<&Value> = if let Some(ref turn_filter) = turns {
            all_steps
                .iter()
                .filter(|s| {
                    s.get("turn")
                        .and_then(|t| t.as_i64())
                        .map(|t| turn_filter.contains(&(t as i16)))
                        .unwrap_or(false)
                })
                .collect()
        } else {
            all_steps.iter().collect()
        };

        if steps.is_empty() {
            let turn_list = turns
                .unwrap_or_default()
                .iter()
                .map(|t| t.to_string())
                .collect::<Vec<_>>()
                .join(", ");
            return Ok(format!(
                "No steps found for turns [{turn_list}] in trace {trace_id}. \
                 Available turns: {}",
                all_steps
                    .iter()
                    .filter_map(|s| s.get("turn").and_then(|t| t.as_i64()))
                    .map(|t| t.to_string())
                    .collect::<std::collections::BTreeSet<_>>()
                    .into_iter()
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }

        let mut out = format!("Trace {trace_id} — {} step(s):\n\n", steps.len());

        for step in steps {
            let turn = step.get("turn").and_then(|t| t.as_i64()).unwrap_or(0);
            let kind = step
                .get("step_kind")
                .and_then(|k| k.as_str())
                .unwrap_or("?");
            let tool_name = step.get("tool_name").and_then(|n| n.as_str()).unwrap_or("");

            if tool_name.is_empty() {
                out.push_str(&format!("turn={turn} kind={kind}\n"));
            } else {
                out.push_str(&format!("turn={turn} kind={kind} tool={tool_name}\n"));
            }

            if let Some(input) = step.get("input").filter(|v| !v.is_null()) {
                let s = serde_json::to_string(input).unwrap_or_default();
                let preview: String = s.chars().take(300).collect();
                let ellipsis = if s.len() > 300 { "…" } else { "" };
                out.push_str(&format!("  input:  {preview}{ellipsis}\n"));
            }
            if let Some(output) = step.get("output").filter(|v| !v.is_null()) {
                let s = serde_json::to_string(output).unwrap_or_default();
                let preview: String = s.chars().take(300).collect();
                let ellipsis = if s.len() > 300 { "…" } else { "" };
                out.push_str(&format!("  output: {preview}{ellipsis}\n"));
            }
            out.push('\n');
        }

        Ok(out)
    }
}

// ── JSON schemas ──────────────────────────────────────────────────────────────

fn lcm_recall_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "node_ids": {
                "type": "array",
                "items": { "type": "string" },
                "description": "IDs of archived context nodes to retrieve (e.g. msg_1234, sum_5678). \
                                Get IDs from [LCM COMPACTION] markers in the conversation."
            }
        },
        "required": ["node_ids"]
    })
}

fn lcm_search_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "query": {
                "type": "string",
                "description": "Keyword or regex to search across all archived context including compacted turns."
            },
            "max_results": {
                "type": "integer",
                "default": 10,
                "description": "Maximum number of matches to return."
            }
        },
        "required": ["query"]
    })
}

fn trace_recall_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "trace_id": {
                "type": "string",
                "description": "UUID of the agent run trace. Defaults to the current run if omitted."
            },
            "turns": {
                "type": "array",
                "items": { "type": "integer" },
                "description": "Specific turn numbers to retrieve. Omit to retrieve all turns."
            }
        }
    })
}

// ── factory ───────────────────────────────────────────────────────────────────

/// Construct the three LCM retrieval tools ready to register with `AgentLoop`.
///
/// - `lcm`    — shared LCM context for DAG-backed recall and search
/// - `pool`   — retained for compatibility; unscoped construction omits trace_recall
/// - `run_id` — current run's trace_id used as default in trace_recall
pub fn make_recall_tools(
    lcm: Arc<RwLock<LcmContext>>,
    pool: Option<sqlx::PgPool>,
    run_id: Option<Uuid>,
) -> Vec<Tool> {
    make_recall_tools_scoped(lcm, pool, None, run_id)
}

/// Build recall tools with immutable company scope for model-facing trace recall.
pub fn make_recall_tools_for_company(
    lcm: Arc<RwLock<LcmContext>>,
    pool: Option<sqlx::PgPool>,
    company_id: Uuid,
    run_id: Option<Uuid>,
) -> Vec<Tool> {
    make_recall_tools_scoped(lcm, pool, Some(company_id), run_id)
}

fn make_recall_tools_scoped(
    lcm: Arc<RwLock<LcmContext>>,
    pool: Option<sqlx::PgPool>,
    company_id: Option<Uuid>,
    run_id: Option<Uuid>,
) -> Vec<Tool> {
    let mut tools = vec![
        Tool {
            name: "lcm_recall".into(),
            description:
                "Retrieve full content of specific archived context nodes by ID. \
                 Use node IDs listed in [LCM COMPACTION] markers that appear when turns are compacted."
                    .into(),
            parameters: lcm_recall_schema(),
            handler: Arc::new(LcmRecallTool {
                lcm: Arc::clone(&lcm),
            }),
        },
        Tool {
            name: "lcm_search".into(),
            description:
                "Search the full conversation history (including compacted turns) for keywords or patterns. \
                 Returns matching node IDs and previews. Use lcm_recall to get full content."
                    .into(),
            parameters: lcm_search_schema(),
            handler: Arc::new(LcmSearchTool { lcm }),
        },
    ];

    if let (Some(pool), Some(company_id)) = (pool, company_id) {
        tools.push(Tool {
            name: "trace_recall".into(),
            description:
                "Retrieve recorded tool inputs and outputs from an agent_run trace in the database. \
                 Useful for retrieving exact tool results from earlier turns that were compacted."
                    .into(),
            parameters: trace_recall_schema(),
            handler: Arc::new(TraceRecallTool {
                pool,
                company_id,
                default_trace_id: run_id,
            }),
        });
    }

    tools
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lcm::semantic_quality::{
        CompactionAdmission, MarkerKind, MarkerLoss, QualityReport, Verdict,
    };
    use crate::lcm::storage::MemoryStorage;
    use crate::lcm::DagNode;
    use chrono::Utc;

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn trace_recall_refuses_a_foreign_company_trace_id(pool: sqlx::PgPool) {
        let company_a: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('trace-recall-tenant-a','Trace recall tenant A') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let company_b: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('trace-recall-tenant-b','Trace recall tenant B') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let trace_a: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_run_traces(company_id,actor,prompt_hash,outcome) VALUES($1,'worker','tenant-a','success') RETURNING id",
        )
        .bind(company_a)
        .fetch_one(&pool)
        .await
        .unwrap();
        let trace_b: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_run_traces(company_id,actor,prompt_hash,outcome) VALUES($1,'worker','tenant-b','success') RETURNING id",
        )
        .bind(company_b)
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO agent_run_trace_steps(trace_id,turn,step_kind,output) VALUES($1,1,'tool_end',$2)",
        )
        .bind(trace_a)
        .bind(sqlx::types::Json(json!({"result":"tenant-a-visible"})))
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO agent_run_trace_steps(trace_id,turn,step_kind,output) VALUES($1,1,'tool_end',$2)",
        )
        .bind(trace_b)
        .bind(sqlx::types::Json(json!({"result":"tenant-b-secret"})))
        .execute(&pool)
        .await
        .unwrap();

        sqlx::query("UPDATE agent_run_traces SET trace_complete=true WHERE id=ANY($1)")
            .bind(vec![trace_a, trace_b])
            .execute(&pool)
            .await
            .unwrap();

        let tool = TraceRecallTool {
            pool,
            company_id: company_a,
            default_trace_id: Some(trace_a),
        };
        let own = tool.execute(&json!({})).await.unwrap();
        assert!(own.contains("tenant-a-visible"));

        let foreign = tool
            .execute(&json!({"trace_id": trace_b.to_string()}))
            .await
            .unwrap();
        assert!(foreign.contains("No trace steps found"));
        assert!(!foreign.contains("tenant-b-secret"));
    }

    #[tokio::test]
    async fn recall_renders_admission_receipt_for_pointer_nodes() {
        let mut ctx = LcmContext::new(Box::new(MemoryStorage::new()))
            .await
            .unwrap();
        let admission = CompactionAdmission {
            admitted: true,
            report: QualityReport {
                verdict: Verdict::Degraded,
                expected: 2,
                preserved: 1,
                losses: vec![MarkerLoss {
                    kind: MarkerKind::FileReference,
                    evidence: "src/a.rs".into(),
                    critical: false,
                }],
            },
            source_ids: vec!["m1".into()],
            preserved_recent_turns: 2,
            rollback_leaf: "leaf-7".into(),
            refusal_reason: None,
        };
        ctx.dag.nodes.insert(
            "ptr_1".into(),
            DagNode {
                id: "ptr_1".into(),
                node_type: NodeType::CompactionPointer {
                    archived_node_ids: vec!["m1".into()],
                    summary_text: "[LCM COMPACTION: 1 turn(s) archived]".into(),
                    tokens: 10,
                    admission: Some(admission),
                },
                created_at: Utc::now(),
                parents: Vec::new(),
                children: Vec::new(),
                in_active_context: true,
                depth: 1,
            },
        );

        let tool = LcmRecallTool {
            lcm: Arc::new(RwLock::new(ctx)),
        };
        let out = tool.execute(&json!({"node_ids": ["ptr_1"]})).await.unwrap();
        assert!(out.contains("leaf-7"), "missing rollback leaf: {out}");
        assert!(out.contains("degraded"), "missing verdict: {out}");
        assert!(out.contains("1/2"), "missing preservation ratio: {out}");
    }
}
