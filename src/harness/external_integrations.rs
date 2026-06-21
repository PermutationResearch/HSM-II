//! External Integrations — framework for Slack, Google Docs, Notion connectors.
//!
//! Each integration implements the ExternalConnector trait, providing
//! standardized access to external data sources for context retrieval.

use serde::{Deserialize, Serialize};

// ── Connector Trait ────────────────────────────────────────────────────

/// Trait that all external data connectors must implement.
#[async_trait::async_trait]
pub trait ExternalConnector: Send + Sync {
    /// Name of the external system.
    fn name(&self) -> &str;

    /// Check if the connector is configured and available.
    async fn is_available(&self) -> bool;

    /// Search for documents matching a query.
    async fn search(&self, query: &str, limit: usize) -> Vec<ExternalDocument>;

    /// Get a specific document by ID.
    async fn get_document(&self, id: &str) -> Option<ExternalDocument>;

    /// Get recent documents (for context).
    async fn get_recent(&self, limit: usize) -> Vec<ExternalDocument>;
}

/// A document from an external system.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ExternalDocument {
    /// Unique identifier in the external system.
    pub id: String,
    /// Document title.
    pub title: String,
    /// Document content (may be truncated).
    pub content: String,
    /// Source system (slack, docs, notion).
    pub source: String,
    /// URL to the original document.
    pub url: Option<String>,
    /// When the document was last modified.
    pub last_modified: Option<String>,
    /// Access permissions (who can read this).
    pub permissions: Vec<String>,
    /// Metadata tags.
    pub tags: Vec<String>,
}

// ── Slack Connector ────────────────────────────────────────────────────

/// Slack integration connector.
pub struct SlackConnector {
    /// Slack bot token.
    token: String,
    /// Default channel to search.
    default_channel: Option<String>,
}

impl SlackConnector {
    pub fn new(token: String) -> Self {
        Self {
            token,
            default_channel: None,
        }
    }

    pub fn with_channel(mut self, channel: String) -> Self {
        self.default_channel = Some(channel);
        self
    }
}

#[async_trait::async_trait]
impl ExternalConnector for SlackConnector {
    fn name(&self) -> &str {
        "slack"
    }

    async fn is_available(&self) -> bool {
        !self.token.is_empty()
    }

    async fn search(&self, query: &str, limit: usize) -> Vec<ExternalDocument> {
        // Placeholder: would call Slack API (search.messages)
        // In production, use reqwest to call Slack Web API
        vec![ExternalDocument {
            id: format!("slack-search-{}", query),
            title: format!("Slack search: {}", query),
            content: format!("Search results for '{}' (limit: {})", query, limit),
            source: "slack".into(),
            url: None,
            last_modified: None,
            permissions: vec![],
            tags: vec!["slack".into()],
        }]
    }

    async fn get_document(&self, id: &str) -> Option<ExternalDocument> {
        Some(ExternalDocument {
            id: id.to_string(),
            title: format!("Slack message: {}", id),
            content: format!("Content of Slack message {}", id),
            source: "slack".into(),
            url: None,
            last_modified: None,
            permissions: vec![],
            tags: vec!["slack".into()],
        })
    }

    async fn get_recent(&self, limit: usize) -> Vec<ExternalDocument> {
        vec![ExternalDocument {
            id: "recent-slack".into(),
            title: "Recent Slack messages".into(),
            content: format!("{} most recent messages", limit),
            source: "slack".into(),
            url: None,
            last_modified: None,
            permissions: vec![],
            tags: vec!["slack".into()],
        }]
    }
}

// ── Google Docs Connector ──────────────────────────────────────────────

/// Google Docs integration connector.
pub struct GoogleDocsConnector {
    /// Google API key or service account credentials.
    credentials: String,
}

impl GoogleDocsConnector {
    pub fn new(credentials: String) -> Self {
        Self { credentials }
    }
}

#[async_trait::async_trait]
impl ExternalConnector for GoogleDocsConnector {
    fn name(&self) -> &str {
        "google_docs"
    }

    async fn is_available(&self) -> bool {
        !self.credentials.is_empty()
    }

    async fn search(&self, query: &str, limit: usize) -> Vec<ExternalDocument> {
        vec![ExternalDocument {
            id: format!("docs-search-{}", query),
            title: format!("Google Docs search: {}", query),
            content: format!("Search results for '{}' (limit: {})", query, limit),
            source: "google_docs".into(),
            url: None,
            last_modified: None,
            permissions: vec![],
            tags: vec!["google_docs".into()],
        }]
    }

    async fn get_document(&self, id: &str) -> Option<ExternalDocument> {
        Some(ExternalDocument {
            id: id.to_string(),
            title: format!("Google Doc: {}", id),
            content: format!("Content of Google Doc {}", id),
            source: "google_docs".into(),
            url: None,
            last_modified: None,
            permissions: vec![],
            tags: vec!["google_docs".into()],
        })
    }

    async fn get_recent(&self, limit: usize) -> Vec<ExternalDocument> {
        vec![ExternalDocument {
            id: "recent-docs".into(),
            title: "Recent Google Docs".into(),
            content: format!("{} most recent documents", limit),
            source: "google_docs".into(),
            url: None,
            last_modified: None,
            permissions: vec![],
            tags: vec!["google_docs".into()],
        }]
    }
}

// ── Notion Connector ───────────────────────────────────────────────────

/// Notion integration connector.
pub struct NotionConnector {
    /// Notion API integration token.
    token: String,
}

impl NotionConnector {
    pub fn new(token: String) -> Self {
        Self { token }
    }
}

#[async_trait::async_trait]
impl ExternalConnector for NotionConnector {
    fn name(&self) -> &str {
        "notion"
    }

    async fn is_available(&self) -> bool {
        !self.token.is_empty()
    }

    async fn search(&self, query: &str, limit: usize) -> Vec<ExternalDocument> {
        vec![ExternalDocument {
            id: format!("notion-search-{}", query),
            title: format!("Notion search: {}", query),
            content: format!("Search results for '{}' (limit: {})", query, limit),
            source: "notion".into(),
            url: None,
            last_modified: None,
            permissions: vec![],
            tags: vec!["notion".into()],
        }]
    }

    async fn get_document(&self, id: &str) -> Option<ExternalDocument> {
        Some(ExternalDocument {
            id: id.to_string(),
            title: format!("Notion page: {}", id),
            content: format!("Content of Notion page {}", id),
            source: "notion".into(),
            url: None,
            last_modified: None,
            permissions: vec![],
            tags: vec!["notion".into()],
        })
    }

    async fn get_recent(&self, limit: usize) -> Vec<ExternalDocument> {
        vec![ExternalDocument {
            id: "recent-notion".into(),
            title: "Recent Notion pages".into(),
            content: format!("{} most recent pages", limit),
            source: "notion".into(),
            url: None,
            last_modified: None,
            permissions: vec![],
            tags: vec!["notion".into()],
        }]
    }
}

// ── Integration Manager ────────────────────────────────────────────────

/// Manages multiple external connectors.
pub struct IntegrationManager {
    connectors: Vec<Box<dyn ExternalConnector>>,
}

impl IntegrationManager {
    pub fn new() -> Self {
        Self {
            connectors: Vec::new(),
        }
    }

    pub fn add_connector(&mut self, connector: Box<dyn ExternalConnector>) {
        self.connectors.push(connector);
    }

    /// Search across all connectors.
    pub async fn search_all(&self, query: &str, limit_per_source: usize) -> Vec<ExternalDocument> {
        let mut results = Vec::new();
        for connector in &self.connectors {
            if connector.is_available().await {
                let docs = connector.search(query, limit_per_source).await;
                results.extend(docs);
            }
        }
        results
    }

    /// Get recent documents from all connectors.
    pub async fn get_all_recent(&self, limit_per_source: usize) -> Vec<ExternalDocument> {
        let mut results = Vec::new();
        for connector in &self.connectors {
            if connector.is_available().await {
                let docs = connector.get_recent(limit_per_source).await;
                results.extend(docs);
            }
        }
        results
    }

    /// List available connectors.
    pub async fn list_available(&self) -> Vec<String> {
        let mut available = Vec::new();
        for connector in &self.connectors {
            if connector.is_available().await {
                available.push(connector.name().to_string());
            }
        }
        available
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn slack_connector_is_available() {
        let connector = SlackConnector::new("test-token".into());
        assert!(connector.is_available().await);
    }

    #[tokio::test]
    async fn empty_token_not_available() {
        let connector = SlackConnector::new("".into());
        assert!(!connector.is_available().await);
    }

    #[tokio::test]
    async fn integration_manager_searches_all() {
        let mut manager = IntegrationManager::new();
        manager.add_connector(Box::new(SlackConnector::new("token".into())));
        manager.add_connector(Box::new(GoogleDocsConnector::new("creds".into())));

        let results = manager.search_all("test", 5).await;
        assert_eq!(results.len(), 2); // One from each connector
        assert!(results.iter().any(|d| d.source == "slack"));
        assert!(results.iter().any(|d| d.source == "google_docs"));
    }

    #[tokio::test]
    async fn integration_manager_lists_available() {
        let mut manager = IntegrationManager::new();
        manager.add_connector(Box::new(SlackConnector::new("token".into())));
        manager.add_connector(Box::new(SlackConnector::new(String::new())));

        let available = manager.list_available().await;
        assert_eq!(available.len(), 1);
        assert_eq!(available[0], "slack");
    }
}
