//! `chat_zoom` and `chat_date`: the model's way into its own thread memory.
//!
//! An AgentChat turn sees its thread only as the summary-tree view
//! (`crate::company_os::chat_memory`). These tools open a view line into the
//! two lines it was made from, down to a message in full, and date a message.
//! Company and thread are constructor-owned scope, never read from model
//! arguments; reads go through a tenant transaction and honour the company's
//! message retention.

use async_trait::async_trait;
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

use crate::company_os::chat_memory_store::ThreadMemory;
use crate::tools::{Tool, ToolOutput, ToolRegistry};

#[derive(Clone)]
struct Scope {
    pool: PgPool,
    company_id: Uuid,
    thread_id: Uuid,
}

impl Scope {
    async fn memory(&self) -> Result<ThreadMemory, ToolOutput> {
        ThreadMemory::read(&self.pool, self.company_id, self.thread_id)
            .await
            .map_err(|error| ToolOutput::error(format!("chat memory is unavailable: {error}")))
    }
}

fn whole(params: &Value, key: &str) -> Result<u64, ToolOutput> {
    params
        .get(key)
        .and_then(Value::as_u64)
        .ok_or_else(|| ToolOutput::error(format!("`{key}` must be a non-negative integer")))
}

pub struct ChatZoomTool {
    scope: Scope,
}

#[async_trait]
impl Tool for ChatZoomTool {
    fn name(&self) -> &str {
        "chat_zoom"
    }

    fn description(&self) -> &str {
        "Open the line id+n of the chat memory view into the two lines of n/2 under it; n = 1 gives message id whole."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "id": {"type": "integer", "minimum": 0, "description": "First message of the line (the number before '+')."},
                "n": {"type": "integer", "minimum": 1, "description": "Messages the line covers (the number after '+'); 1 for one message in full."}
            },
            "required": ["id", "n"],
            "additionalProperties": false
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let (id, n) = match (whole(&params, "id"), whole(&params, "n")) {
            (Ok(id), Ok(n)) => (id, n),
            (Err(error), _) | (_, Err(error)) => return error,
        };
        let memory = match self.scope.memory().await {
            Ok(memory) => memory,
            Err(error) => return error,
        };
        match memory.zoom(&self.scope.pool, id, n).await {
            Ok(text) => ToolOutput::success(text),
            Err(error) => ToolOutput::error(format!("chat memory zoom failed: {error}")),
        }
    }
}

pub struct ChatDateTool {
    scope: Scope,
}

#[async_trait]
impl Tool for ChatDateTool {
    fn name(&self) -> &str {
        "chat_date"
    }

    fn description(&self) -> &str {
        "The date and time of chat message id."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "id": {"type": "integer", "minimum": 0, "description": "The message's number in the chat memory view."}
            },
            "required": ["id"],
            "additionalProperties": false
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let id = match whole(&params, "id") {
            Ok(id) => id,
            Err(error) => return error,
        };
        match self.scope.memory().await {
            Ok(memory) => ToolOutput::success(memory.date(id)),
            Err(error) => error,
        }
    }
}

/// Registers both tools into one AgentChat run's registry, bound to its thread.
pub fn register_for_thread(registry: &mut ToolRegistry, pool: PgPool, company_id: Uuid, thread_id: Uuid) {
    let scope = Scope {
        pool,
        company_id,
        thread_id,
    };
    registry.register(std::sync::Arc::new(ChatZoomTool {
        scope: scope.clone(),
    }));
    registry.register(std::sync::Arc::new(ChatDateTool { scope }));
}
