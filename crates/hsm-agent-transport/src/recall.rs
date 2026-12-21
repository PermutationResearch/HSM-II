//! Model-callable, session-scoped recall of immutable original tool output.

use crate::RecallStore;
use hsm_agent_tools::{Tool, ToolContext, ToolDefinition, ToolExecution, ToolInput};
use std::sync::Arc;

pub const TOOL_OUTPUT_RECALL_NAME: &str = "recall_tool_output";

pub struct ToolOutputRecall {
    store: Arc<dyn RecallStore>,
}

impl ToolOutputRecall {
    pub fn new(store: Arc<dyn RecallStore>) -> Self {
        Self { store }
    }
}

#[async_trait::async_trait]
impl Tool for ToolOutputRecall {
    fn name(&self) -> &str {
        TOOL_OUTPUT_RECALL_NAME
    }
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function(self.name(), "Retrieve exact original tool output using its receipt locator and digest. Pages are bounded; continue with next_offset_bytes.", serde_json::json!({
            "type":"object", "required":["locator","expected_digest"], "additionalProperties":false,
            "properties": {
                "locator":{"type":"string"}, "expected_digest":{"type":"string"},
                "offset_bytes":{"type":"integer","minimum":0,"default":0},
                "max_bytes":{"type":"integer","minimum":1,"maximum":4096,"default":4096}
            }
        })).with_compaction(hsm_agent_tools::ToolCompaction::PINNED)
    }
    async fn execute(&self, input: ToolInput, context: ToolContext<'_>) -> ToolExecution {
        let request = match input.decode_json::<RecallRequest>() {
            Ok(request) => request,
            Err(error) => return ToolExecution::error(error.to_string()),
        };
        if request.max_bytes == 0 || request.max_bytes > 4096 {
            return ToolExecution::error("max_bytes must be between 1 and 4096");
        }
        let source = match crate::recall_tool_result(
            self.store.clone(),
            context.session_id,
            &request.locator,
            &request.expected_digest,
        )
        .await
        {
            Ok(source) => source,
            Err(error) => return ToolExecution::error(error.to_string()),
        };
        if request.offset_bytes > source.len() || !source.is_char_boundary(request.offset_bytes) {
            return ToolExecution::error(
                "offset_bytes must be a UTF-8 boundary inside the original output",
            );
        }
        let mut end = request
            .offset_bytes
            .saturating_add(request.max_bytes)
            .min(source.len());
        while !source.is_char_boundary(end) {
            end -= 1;
        }
        loop {
            if end == request.offset_bytes && end != source.len() {
                return ToolExecution::error("max_bytes is too small for the next UTF-8 character");
            }
            let page = serde_json::json!({
                "schema":"hsm.tool_output_recall.v1", "locator":request.locator,
                "source_digest":request.expected_digest, "original_bytes":source.len(),
                "offset_bytes":request.offset_bytes,"next_offset_bytes":end,
                "eof":end == source.len(),"content":&source[request.offset_bytes..end],
            })
            .to_string();
            if page.len() <= 8192 {
                return ToolExecution::text(page);
            }
            if end == request.offset_bytes {
                return ToolExecution::error("receipt metadata exceeds the page budget");
            }
            end = request.offset_bytes + (end - request.offset_bytes) / 2;
            while !source.is_char_boundary(end) {
                end -= 1;
            }
        }
    }
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct RecallRequest {
    locator: String,
    expected_digest: String,
    #[serde(default)]
    offset_bytes: usize,
    #[serde(default = "default_page_bytes")]
    max_bytes: usize,
}

fn default_page_bytes() -> usize {
    4096
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{spill_tool_result, MemorySpillStore};

    #[tokio::test]
    async fn recall_pages_reconstruct_original_unicode_output() {
        let store = Arc::new(MemorySpillStore::default());
        let source = "\"\nαβγ\t".repeat(2000);
        let spill = spill_tool_result(store.clone(), "active-session", 1, "source", &source, 128)
            .await
            .unwrap();
        let tool = ToolOutputRecall::new(store);
        let mut offset = 0;
        let mut reconstructed = String::new();
        loop {
            let result = tool
                .execute(
                    ToolInput::function(&serde_json::json!({
                        "locator":spill.locator, "expected_digest":spill.content_digest,
                        "offset_bytes":offset,"max_bytes":4096
                    }))
                    .unwrap(),
                    ToolContext {
                        session_id: "active-session",
                        call_id: "recall",
                    },
                )
                .await;
            assert!(
                result.success(),
                "original must be model-recallable: {}",
                result.output
            );
            assert!(
                result.output.len() <= 8192,
                "serialized page must be bounded"
            );
            let page: serde_json::Value = serde_json::from_str(&result.output).unwrap();
            reconstructed.push_str(page["content"].as_str().unwrap());
            let next = page["next_offset_bytes"].as_u64().unwrap() as usize;
            assert!(next > offset || page["eof"] == true);
            offset = next;
            if page["eof"] == true {
                break;
            }
        }
        assert_eq!(reconstructed, source);
    }

    #[tokio::test]
    async fn recall_refuses_wrong_identity_digest_and_split_unicode_offsets() {
        let store = Arc::new(MemorySpillStore::default());
        let spill = spill_tool_result(store.clone(), "active/session", 1, "source", "αβγ", 1)
            .await
            .unwrap();
        let tool = ToolOutputRecall::new(store);
        for (session, digest, offset, max_bytes) in [
            ("active_session", spill.content_digest.as_str(), 0, 4096),
            ("active/session", "sha256:incorrect", 0, 4096),
            ("active/session", spill.content_digest.as_str(), 1, 4096),
            ("active/session", spill.content_digest.as_str(), 10, 4096),
            ("active/session", spill.content_digest.as_str(), 0, 1),
            ("active/session", spill.content_digest.as_str(), 0, 4097),
        ] {
            let result = tool.execute(ToolInput::function(&serde_json::json!({
                "locator":spill.locator,"expected_digest":digest,"offset_bytes":offset,"max_bytes":max_bytes,
            })).unwrap(), ToolContext { session_id:session,call_id:"recall" }).await;
            assert!(
                !result.success(),
                "invalid recall must be refused: {}",
                result.output
            );
        }
    }
}
