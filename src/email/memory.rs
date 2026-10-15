//! Email memory with basic storage and thread grouping.

use super::Email;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Email memory system. Semantic indexing is not implemented.
pub struct EmailMemory {
    emails: HashMap<String, Email>,
    threads: HashMap<String, ConversationThread>,
}

impl EmailMemory {
    pub fn new() -> Self {
        Self {
            emails: HashMap::new(),
            threads: HashMap::new(),
        }
    }

    /// Store an email in memory
    pub fn store_email(&mut self, email: Email) {
        let thread_id = email.thread_id.clone();

        // Store email
        self.emails.insert(email.id.clone(), email.clone());

        // Update thread
        self.threads
            .entry(thread_id.clone())
            .or_insert_with(|| ConversationThread {
                id: thread_id,
                emails: Vec::new(),
                summary: String::new(),
            })
            .emails
            .push(email);
    }

    /// Get email by ID
    pub fn get_email(&self, id: &str) -> Option<&Email> {
        self.emails.get(id)
    }

    /// Get conversation thread
    pub fn get_thread(&self, thread_id: &str) -> Option<&ConversationThread> {
        self.threads.get(thread_id)
    }

    /// Semantic search over emails.
    ///
    /// Not implemented: no embedding model is wired in here. The previous
    /// implementation ranked emails by comparing per-byte value histograms of
    /// the raw text, which has no relationship to word meaning, so it has
    /// been removed rather than left in place silently returning
    /// non-semantic rankings labeled as "semantic search".
    pub async fn semantic_search(&self, _query: &str) -> anyhow::Result<Vec<Email>> {
        anyhow::bail!("semantic_search is not implemented: no embedding model is configured")
    }

    /// Get email statistics
    pub fn stats(&self) -> super::EmailStats {
        use super::EmailStats;

        let mut categorized = HashMap::new();
        categorized.insert("total".to_string(), self.emails.len());
        categorized.insert("threads".to_string(), self.threads.len());

        EmailStats {
            total_processed: self.emails.len(),
            categorized,
            avg_response_time: 0.0,
        }
    }
}

impl Default for EmailMemory {
    fn default() -> Self {
        Self::new()
    }
}

/// Conversation thread
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ConversationThread {
    pub id: String,
    pub emails: Vec<Email>,
    pub summary: String,
}
