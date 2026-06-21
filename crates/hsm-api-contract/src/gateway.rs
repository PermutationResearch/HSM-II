//! Shared gateway types used by both `personal` and `company_os` modules.
//!
//! These types were previously in `personal::gateway`, causing company_os
//! to depend on personal (inverted dependency). Extracting them here breaks
//! the cycle: both modules import from hsm-api-contract instead.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// Message from any platform
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Message {
    pub id: String,
    pub platform: Platform,
    pub channel_id: String,
    pub channel_name: Option<String>,
    pub user_id: String,
    pub user_name: String,
    pub content: String,
    pub timestamp: DateTime<Utc>,
    pub attachments: Vec<Attachment>,
    pub reply_to: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_workspace_root: Option<String>,
}

/// Message attachment
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Attachment {
    pub id: String,
    pub filename: String,
    pub url: String,
    pub content_type: String,
    pub size: usize,
}

/// Platform types
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub enum Platform {
    Discord,
    Telegram,
    Slack,
    WhatsApp,
    Matrix,
    Signal,
    Cli,
    Web,
}

impl std::fmt::Display for Platform {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Platform::Discord => write!(f, "Discord"),
            Platform::Telegram => write!(f, "Telegram"),
            Platform::Slack => write!(f, "Slack"),
            Platform::WhatsApp => write!(f, "WhatsApp"),
            Platform::Matrix => write!(f, "Matrix"),
            Platform::Signal => write!(f, "Signal"),
            Platform::Cli => write!(f, "CLI"),
            Platform::Web => write!(f, "Web"),
        }
    }
}

/// Convert message to stigmergic signal format
impl Message {
    pub fn to_stigmergic_signal(&self) -> serde_json::Value {
        serde_json::json!({
            "source": format!("{}:{}", self.platform, self.user_id),
            "timestamp": self.timestamp,
            "payload": {
                "content": self.content,
                "platform": self.platform.to_string(),
                "channel": self.channel_id,
            },
            "coherence": 1.0,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn platform_serializes() {
        let value = serde_json::to_value(Platform::Discord).unwrap();
        assert_eq!(value, "Discord");
    }

    #[test]
    fn message_roundtrips() {
        let msg = Message {
            id: "test-1".into(),
            platform: Platform::Web,
            channel_id: "ch-1".into(),
            channel_name: None,
            user_id: "u-1".into(),
            user_name: "test".into(),
            content: "hello".into(),
            timestamp: Utc::now(),
            attachments: vec![],
            reply_to: None,
            thread_workspace_root: None,
        };
        let json = serde_json::to_string(&msg).unwrap();
        let back: Message = serde_json::from_str(&json).unwrap();
        assert_eq!(back.content, "hello");
        assert_eq!(back.platform, Platform::Web);
    }
}
