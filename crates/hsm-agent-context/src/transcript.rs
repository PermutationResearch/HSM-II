//! Provider-agnostic transcript model for context management.
//!
//! Deliberately smaller than upstream's `ResponseItem`: only the item kinds
//! the Company OS agent stack actually produces today. Reasoning items,
//! web-search calls, and server-side compaction do not exist here yet and
//! are added when something emits them — not speculatively.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MessageRole {
    System,
    User,
    Assistant,
}

/// One part of a tool output: text, an image, or an opaque encrypted blob.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "part", rename_all = "snake_case")]
pub enum OutputPart {
    Text { text: String },
    Image { data_url: String },
    Encrypted { payload: String },
}

/// One model-visible transcript item.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "item", rename_all = "snake_case")]
pub enum TranscriptItem {
    Message {
        role: MessageRole,
        content: String,
    },
    ToolCall {
        call_id: String,
        name: String,
        arguments: String,
    },
    ToolOutput {
        call_id: String,
        parts: Vec<OutputPart>,
    },
    /// An installed, gate-admitted compaction summary.
    Compaction {
        summary: String,
    },
}

impl TranscriptItem {
    pub fn user(content: impl Into<String>) -> Self {
        Self::Message {
            role: MessageRole::User,
            content: content.into(),
        }
    }

    pub fn assistant(content: impl Into<String>) -> Self {
        Self::Message {
            role: MessageRole::Assistant,
            content: content.into(),
        }
    }

    pub fn tool_output_text(call_id: impl Into<String>, text: impl Into<String>) -> Self {
        Self::ToolOutput {
            call_id: call_id.into(),
            parts: vec![OutputPart::Text { text: text.into() }],
        }
    }

    pub(crate) fn is_user_message(&self) -> bool {
        matches!(
            self,
            Self::Message {
                role: MessageRole::User,
                ..
            }
        )
    }
}
