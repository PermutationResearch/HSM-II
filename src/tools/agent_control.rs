//! Agent control tools: finalize_response, vector memory query/store, spawn_sub_agent.

use reqwest::Client;
use serde_json::{json, Value};
use std::collections::HashMap;

use super::{Tool, ToolOutput};
use crate::disk_backed_vector_index::DiskBackedVectorIndex;
use crate::runtime_control::{publish_completion, request_finalize, CompletionEvent};

// ============================================================================
// FinalizeResponseTool
// ============================================================================

/// Instructs the agent loop to stop and deliver `content` as the final answer.
///
/// The LLM should call this instead of producing a bare text reply when it has
/// collected enough information from tool calls to compose its answer.
pub struct FinalizeResponseTool;

impl FinalizeResponseTool {
    pub fn new() -> Self {
        Self
    }
}

impl Default for FinalizeResponseTool {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait::async_trait]
impl Tool for FinalizeResponseTool {
    fn name(&self) -> &str {
        "finalize_response"
    }

    fn description(&self) -> &str {
        "Deliver the final answer to the user and stop the agent loop. \
         Call this when you have enough information to fully answer the request. \
         The content you provide here is what the user will see as your reply."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "content": {
                    "type": "string",
                    "description": "The final answer text to deliver to the user."
                }
            },
            "required": ["content"]
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let content = params
            .get("content")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();

        if content.is_empty() {
            return ToolOutput::error("finalize_response: content must not be empty");
        }

        // Signal the global atomic so AgentLoop::run() breaks after this round.
        request_finalize();

        // Publish a final_answer CompletionEvent so the TS stream server can
        // emit it as Anthropic-shaped text_delta lines (not a tool row).
        publish_completion(CompletionEvent::final_answer(content.clone()));

        ToolOutput::success(content)
    }
}

// ============================================================================
// Vector memory — shared singleton index + doc store
// ============================================================================

const VECTOR_DIM: usize = 384; // matches nomic-embed-text / all-MiniLM-L6-v2

fn vector_index_path() -> String {
    std::env::var("HSM_VECTOR_INDEX_PATH")
        .unwrap_or_else(|_| "/tmp/hsm-agent-memory.bin".to_string())
}

fn vector_docs_path() -> String {
    std::env::var("HSM_VECTOR_DOCS_PATH")
        .unwrap_or_else(|_| "/tmp/hsm-agent-memory-docs.json".to_string())
}

fn ollama_base() -> String {
    std::env::var("OLLAMA_HOST")
        .unwrap_or_else(|_| "http://127.0.0.1:11434".to_string())
        .trim_end_matches('/')
        .to_string()
}

fn ollama_embed_model() -> String {
    std::env::var("HSM_EMBED_MODEL").unwrap_or_else(|_| "nomic-embed-text".to_string())
}

/// Try to get an embedding from Ollama. Falls back to a deterministic hash-based
/// pseudo-embedding so the tool keeps working without Ollama.
async fn embed(client: &Client, text: &str) -> Vec<f32> {
    let url = format!("{}/api/embeddings", ollama_base());
    let body = json!({
        "model": ollama_embed_model(),
        "prompt": text
    });

    if let Ok(resp) = client.post(&url).json(&body).send().await {
        if resp.status().is_success() {
            if let Ok(parsed) = resp.json::<Value>().await {
                if let Some(arr) = parsed.get("embedding").and_then(|v| v.as_array()) {
                    let vec: Vec<f32> = arr
                        .iter()
                        .filter_map(|v| v.as_f64().map(|f| f as f32))
                        .collect();
                    if vec.len() == VECTOR_DIM {
                        return vec;
                    }
                }
            }
        }
    }

    // Fallback: deterministic hash-spread pseudo-embedding
    hash_embed(text, VECTOR_DIM)
}

fn hash_embed(text: &str, dim: usize) -> Vec<f32> {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    let mut v = vec![0.0f32; dim];
    for (i, chunk) in text.as_bytes().chunks(4).enumerate() {
        let mut h = DefaultHasher::new();
        chunk.hash(&mut h);
        (i as u64).hash(&mut h);
        let hv = h.finish();
        let idx = (hv as usize) % dim;
        v[idx] += 1.0;
    }
    v
}

// Sidecar document store: id → text
fn load_docs(path: &str) -> HashMap<usize, String> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn save_docs(path: &str, docs: &HashMap<usize, String>) {
    if let Ok(s) = serde_json::to_string(docs) {
        let _ = std::fs::write(path, s);
    }
}

// ============================================================================
// VectorMemoryQueryTool
// ============================================================================

pub struct VectorMemoryQueryTool {
    client: Client,
}

impl VectorMemoryQueryTool {
    pub fn new() -> Self {
        Self {
            client: Client::builder()
                .timeout(std::time::Duration::from_secs(30))
                .build()
                .unwrap_or_default(),
        }
    }
}

impl Default for VectorMemoryQueryTool {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait::async_trait]
impl Tool for VectorMemoryQueryTool {
    fn name(&self) -> &str {
        "vector_memory_query"
    }

    fn description(&self) -> &str {
        "Semantic search over long-term agent memory. \
         Returns the top-k text entries most similar to the query. \
         Use this to recall facts, prior reasoning, or stored context."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "query": {
                    "type": "string",
                    "description": "Natural-language query to search for."
                },
                "top_k": {
                    "type": "integer",
                    "description": "Number of results to return (default: 5, max: 20)."
                }
            },
            "required": ["query"]
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let query = match params.get("query").and_then(|v| v.as_str()) {
            Some(q) if !q.trim().is_empty() => q.trim().to_string(),
            _ => return ToolOutput::error("vector_memory_query: query is required"),
        };
        let top_k = params
            .get("top_k")
            .and_then(|v| v.as_u64())
            .unwrap_or(5)
            .min(20) as usize;

        let index_path = vector_index_path();
        let docs_path = vector_docs_path();

        let index = match DiskBackedVectorIndex::open(&index_path, VECTOR_DIM) {
            Ok(idx) => idx,
            Err(e) => return ToolOutput::error(format!("vector_memory_query: index open failed: {e}")),
        };

        if index.vectors.is_empty() {
            return ToolOutput::success("(memory is empty — nothing stored yet)");
        }

        let query_vec = embed(&self.client, &query).await;
        let hits = index.search(&query_vec, top_k);

        let docs = load_docs(&docs_path);
        let mut results = Vec::new();
        for (id, score) in hits {
            if let Some(text) = docs.get(&id) {
                results.push(json!({ "id": id, "score": score, "text": text }));
            }
        }

        if results.is_empty() {
            return ToolOutput::success("No relevant memories found.");
        }

        let summary = results
            .iter()
            .enumerate()
            .map(|(i, r)| {
                format!(
                    "{}. [score={:.3}] {}",
                    i + 1,
                    r["score"].as_f64().unwrap_or(0.0),
                    r["text"].as_str().unwrap_or("")
                )
            })
            .collect::<Vec<_>>()
            .join("\n");

        ToolOutput::success(summary).with_metadata(json!({ "hits": results }))
    }
}

// ============================================================================
// VectorMemoryStoreTool
// ============================================================================

pub struct VectorMemoryStoreTool {
    client: Client,
}

impl VectorMemoryStoreTool {
    pub fn new() -> Self {
        Self {
            client: Client::builder()
                .timeout(std::time::Duration::from_secs(30))
                .build()
                .unwrap_or_default(),
        }
    }
}

impl Default for VectorMemoryStoreTool {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait::async_trait]
impl Tool for VectorMemoryStoreTool {
    fn name(&self) -> &str {
        "vector_memory_store"
    }

    fn description(&self) -> &str {
        "Persist a piece of text into long-term agent memory so it can be recalled \
         later with vector_memory_query. Use this to save important facts, conclusions, \
         or context that should survive across turns or agent runs."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "text": {
                    "type": "string",
                    "description": "The text to store in memory."
                },
                "label": {
                    "type": "string",
                    "description": "Optional short label/tag to prepend for retrieval clarity."
                }
            },
            "required": ["text"]
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let text = match params.get("text").and_then(|v| v.as_str()) {
            Some(t) if !t.trim().is_empty() => t.trim().to_string(),
            _ => return ToolOutput::error("vector_memory_store: text is required"),
        };
        let label = params
            .get("label")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| format!("[{s}] "))
            .unwrap_or_default();
        let full_text = format!("{label}{text}");

        let index_path = vector_index_path();
        let docs_path = vector_docs_path();

        let mut index = match DiskBackedVectorIndex::open(&index_path, VECTOR_DIM) {
            Ok(idx) => idx,
            Err(e) => return ToolOutput::error(format!("vector_memory_store: index open failed: {e}")),
        };

        let mut docs = load_docs(&docs_path);

        // Assign next id
        let id = docs.keys().max().copied().unwrap_or(0) + 1;

        let vec = embed(&self.client, &full_text).await;
        index.insert(id, vec);

        if let Err(e) = index.persist() {
            return ToolOutput::error(format!("vector_memory_store: persist failed: {e}"));
        }

        docs.insert(id, full_text.clone());
        save_docs(&docs_path, &docs);

        ToolOutput::success(format!("Stored as memory id={id}"))
            .with_metadata(json!({ "id": id, "text": full_text }))
    }
}

// ============================================================================
// SpawnSubAgentTool
// ============================================================================

fn company_api_base() -> String {
    std::env::var("HSM_COMPANY_API_BASE")
        .or_else(|_| std::env::var("HSM_API_URL"))
        .or_else(|_| std::env::var("HSM_HYPERGRAPH_URL"))
        .unwrap_or_else(|_| "http://127.0.0.1:3847".to_string())
        .trim_end_matches('/')
        .to_string()
}

fn apply_company_bearer(mut req: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
    if let Ok(token) = std::env::var("HSM_COMPANY_API_BEARER") {
        let t = token.trim();
        if !t.is_empty() {
            req = req.bearer_auth(t);
        }
    }
    req
}

/// Spawn a child agent-run in Company OS with its own task thread.
///
/// The child run gets a dedicated task, and the parent receives the child run ID
/// so it can reference it in subsequent turns. A `sub_agent_spawned`
/// CompletionEvent is published so the TS stream server can surface it.
pub struct SpawnSubAgentTool {
    client: Client,
}

impl SpawnSubAgentTool {
    pub fn new() -> Self {
        Self {
            client: Client::builder()
                .timeout(std::time::Duration::from_secs(60))
                .build()
                .unwrap_or_default(),
        }
    }
}

impl Default for SpawnSubAgentTool {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait::async_trait]
impl Tool for SpawnSubAgentTool {
    fn name(&self) -> &str {
        "spawn_sub_agent"
    }

    fn description(&self) -> &str {
        "Spawn a child agent-run in Company OS with its own task and thread. \
         Use this for multi-agent handoff: delegate a sub-task to a specialist persona. \
         Returns the child run ID. The child runs concurrently; poll company tasks for its output."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "task_id": {
                    "type": "string",
                    "description": "Task ID to execute the child worker under. Falls back to HSM_COMPANY_TASK_ID env var."
                },
                "persona": {
                    "type": "string",
                    "description": "Persona/agent slug for the child run (e.g. 'researcher', 'coder')."
                },
                "skill_slug": {
                    "type": "string",
                    "description": "Skill slug to run (e.g. 'operator-chat', 'researcher'). Defaults to 'operator-chat'."
                },
                "instructions": {
                    "type": "string",
                    "description": "Prompt/instructions for the child agent."
                },
                "parent_call_id": {
                    "type": "string",
                    "description": "Optional: call_id of this spawn invocation for event correlation."
                }
            },
            "required": ["persona", "instructions"]
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        // Resolve task_id — the execute-worker endpoint is scoped to a task.
        let task_id = params
            .get("task_id")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| std::env::var("HSM_COMPANY_TASK_ID").ok());

        let Some(task_id) = task_id else {
            return ToolOutput::error(
                "spawn_sub_agent: missing task_id (param or HSM_COMPANY_TASK_ID env var)",
            );
        };

        let persona = params
            .get("persona")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("agent")
            .to_string();

        let skill_slug = params
            .get("skill_slug")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("operator-chat")
            .to_string();

        let instructions = params
            .get("instructions")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();

        if instructions.trim().is_empty() {
            return ToolOutput::error("spawn_sub_agent: instructions are required");
        }

        let parent_call_id = params
            .get("parent_call_id")
            .and_then(|v| v.as_str())
            .unwrap_or("unknown")
            .to_string();

        // POST /api/company/tasks/{task_id}/execute-worker — same endpoint
        // used by dispatchSkillToWorker in the TS layer.
        let base = company_api_base();
        let url = format!("{base}/api/company/tasks/{task_id}/execute-worker");

        let body = json!({
            "actor": persona,
            "skill_slug": skill_slug,
            "prompt": instructions,
        });

        let req = apply_company_bearer(self.client.post(&url).json(&body));

        match req.send().await {
            Ok(resp) => {
                let status = resp.status();
                let text = resp.text().await.unwrap_or_default();

                if !status.is_success() {
                    return ToolOutput::error(format!(
                        "spawn_sub_agent: execute-worker failed HTTP {}: {}",
                        status.as_u16(),
                        text.chars().take(600).collect::<String>()
                    ));
                }

                let parsed: Value = serde_json::from_str(&text).unwrap_or_else(|_| json!({}));
                let child_run_id = parsed
                    .get("run_id")
                    .or_else(|| parsed.get("id"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("unknown")
                    .to_string();

                publish_completion(CompletionEvent::sub_agent_spawned(
                    &child_run_id,
                    &persona,
                    &parent_call_id,
                ));

                ToolOutput::success(format!(
                    "Sub-agent spawned: persona={persona}, skill={skill_slug}, run_id={child_run_id}"
                ))
                .with_metadata(json!({
                    "child_run_id": child_run_id,
                    "persona": persona,
                    "skill_slug": skill_slug,
                    "response": parsed
                }))
            }
            Err(e) => ToolOutput::error(format!("spawn_sub_agent: request failed: {e}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime_control::take_finalize_request;

    #[tokio::test]
    async fn finalize_response_sets_global_signal() {
        // Clear any leftover signal from a prior test run.
        take_finalize_request();

        let tool = FinalizeResponseTool::new();
        let out = tool.execute(json!({ "content": "Hello, world!" })).await;

        assert!(out.success, "expected success output");
        assert_eq!(out.result, "Hello, world!");
        assert!(
            take_finalize_request(),
            "expected finalize signal to be set after execute()"
        );
        // Signal is consumed — calling again should return false.
        assert!(!take_finalize_request());
    }

    #[tokio::test]
    async fn finalize_response_rejects_empty_content() {
        let tool = FinalizeResponseTool::new();
        let out = tool.execute(json!({ "content": "" })).await;
        assert!(!out.success);
    }

    #[tokio::test]
    async fn vector_memory_store_and_query_roundtrip() {
        let tmp = format!("/tmp/hsm-test-vec-{}.bin", std::process::id());
        let docs = format!("/tmp/hsm-test-docs-{}.json", std::process::id());
        // Override env so the tools use isolated temp files.
        std::env::set_var("HSM_VECTOR_INDEX_PATH", &tmp);
        std::env::set_var("HSM_VECTOR_DOCS_PATH", &docs);

        let store = VectorMemoryStoreTool::new();
        let out = store
            .execute(json!({ "text": "The sky is blue", "label": "fact" }))
            .await;
        assert!(out.success, "store failed: {:?}", out.error);

        let query = VectorMemoryQueryTool::new();
        let qout = query
            .execute(json!({ "query": "sky color", "top_k": 1 }))
            .await;
        assert!(qout.success, "query failed: {:?}", qout.error);
        assert!(
            qout.result.contains("sky"),
            "expected stored text in result, got: {}",
            qout.result
        );

        // Cleanup
        let _ = std::fs::remove_file(&tmp);
        let _ = std::fs::remove_file(&docs);
        std::env::remove_var("HSM_VECTOR_INDEX_PATH");
        std::env::remove_var("HSM_VECTOR_DOCS_PATH");
    }
}
