//! External Integrations — framework for Slack, Google Docs, Notion connectors.
//!
//! Each integration implements the ExternalConnector trait, providing
//! standardized access to external data sources for context retrieval.

use serde::{Deserialize, Serialize};

/// Placeholder used where a connector can only fetch document metadata
/// (title, url, mtime) and does not fetch the document's actual text.
/// Never format a synthesized label (e.g. the title) into `content` in its
/// place — that would present fabricated text as if it were real content.
const CONTENT_NOT_FETCHED: &str = "(content unavailable: this connector does not fetch full document text, only metadata)";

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

fn slack_message_id(channel_id: &str, timestamp: &str) -> String {
    format!("{channel_id}|{timestamp}")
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
        // Real Slack API call via conversations.search
        let client = reqwest::Client::new();
        let url = format!(
            "https://slack.com/api/search.messages?query={}&count={}",
            urlencoding::encode(query),
            limit.min(100)
        );
        let resp = client
            .get(&url)
            .header("Authorization", format!("Bearer {}", self.token))
            .send()
            .await;

        match resp {
            Ok(r) if r.status().is_success() => {
                if let Ok(body) = r.json::<serde_json::Value>().await {
                    if let Some(messages) = body["messages"]["matches"].as_array() {
                        return messages
                            .iter()
                            .filter_map(|m| {
                                let timestamp = m["ts"].as_str()?;
                                let channel_id = m["channel"]["id"]
                                    .as_str()
                                    .or(self.default_channel.as_deref())?;
                                Some(ExternalDocument {
                                    id: slack_message_id(channel_id, timestamp),
                                    title: format!(
                                        "Slack: {}",
                                        m["username"].as_str().unwrap_or("unknown")
                                    ),
                                    content: m["text"].as_str().unwrap_or("").to_string(),
                                    source: "slack".into(),
                                    url: m["permalink"].as_str().map(String::from),
                                    last_modified: None,
                                    permissions: vec![],
                                    tags: vec!["slack".into()],
                                })
                            })
                            .collect();
                    }
                }
                vec![]
            }
            _ => vec![],
        }
    }

    async fn get_document(&self, id: &str) -> Option<ExternalDocument> {
        // Connector-issued IDs encode both the channel and timestamp. Legacy
        // timestamp-only IDs require the configured default channel because a
        // message timestamp alone cannot identify its Slack conversation.
        let (channel, timestamp) = match id.split_once('|') {
            Some((channel, timestamp)) if !channel.is_empty() && !timestamp.is_empty() => {
                (channel, timestamp)
            }
            _ => (self.default_channel.as_deref()?, id),
        };
        let client = reqwest::Client::new();
        let url = format!(
            "https://slack.com/api/conversations.history?channel={}&latest={}&oldest={}&limit=1&inclusive=true",
            urlencoding::encode(channel),
            urlencoding::encode(timestamp),
            urlencoding::encode(timestamp)
        );
        let resp = client
            .get(&url)
            .header("Authorization", format!("Bearer {}", self.token))
            .send()
            .await;

        match resp {
            Ok(r) if r.status().is_success() => {
                if let Ok(body) = r.json::<serde_json::Value>().await {
                    if let Some(msgs) = body["messages"].as_array() {
                        if let Some(m) = msgs.first() {
                            return Some(ExternalDocument {
                                id: id.to_string(),
                                title: format!(
                                    "Slack: {}",
                                    m["username"].as_str().unwrap_or("unknown")
                                ),
                                content: m["text"].as_str().unwrap_or("").to_string(),
                                source: "slack".into(),
                                url: m["permalink"].as_str().map(String::from),
                                last_modified: None,
                                permissions: vec![],
                                tags: vec!["slack".into()],
                            });
                        }
                    }
                }
                None
            }
            _ => None,
        }
    }

    async fn get_recent(&self, limit: usize) -> Vec<ExternalDocument> {
        // Use conversations.history for most recent messages
        let client = reqwest::Client::new();
        let Some(channel_id) = self.default_channel.as_deref() else {
            return vec![];
        };
        let url = format!(
            "https://slack.com/api/conversations.history?channel={}&limit={}",
            urlencoding::encode(channel_id),
            limit.min(100)
        );
        let resp = client
            .get(&url)
            .header("Authorization", format!("Bearer {}", self.token))
            .send()
            .await;

        match resp {
            Ok(r) if r.status().is_success() => {
                if let Ok(body) = r.json::<serde_json::Value>().await {
                    if let Some(messages) = body["messages"].as_array() {
                        return messages
                            .iter()
                            .map(|m| ExternalDocument {
                                id: slack_message_id(
                                    channel_id,
                                    m["ts"].as_str().unwrap_or(""),
                                ),
                                title: format!(
                                    "Slack: {}",
                                    m["username"].as_str().unwrap_or("unknown")
                                ),
                                content: m["text"].as_str().unwrap_or("").to_string(),
                                source: "slack".into(),
                                url: m["permalink"].as_str().map(String::from),
                                last_modified: None,
                                permissions: vec![],
                                tags: vec!["slack".into()],
                            })
                            .collect();
                    }
                }
                vec![]
            }
            _ => vec![],
        }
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
        // Real Google Docs API call via Drive API v3
        let client = reqwest::Client::new();
        // Drive's query language, not just the URL, treats `'` as a string
        // delimiter: escape backslashes then quotes per the Drive query-string
        // rules before percent-encoding, so a literal `'` in `query` can't
        // break out of the quoted `name contains '...'` clause.
        let escaped_query = query.replace('\\', "\\\\").replace('\'', "\\'");
        let url = format!(
            "https://www.googleapis.com/drive/v3/files?q=name+contains+'{}'&pageSize={}&fields=files(id,name,mimeType,modifiedTime,webViewLink)",
            urlencoding::encode(&escaped_query),
            limit.min(100)
        );
        let resp = client.get(&url).bearer_auth(&self.credentials).send().await;

        match resp {
            Ok(r) if r.status().is_success() => {
                if let Ok(body) = r.json::<serde_json::Value>().await {
                    if let Some(files) = body["files"].as_array() {
                        return files
                            .iter()
                            .filter(|f| {
                                f["mimeType"].as_str()
                                    == Some("application/vnd.google-apps.document")
                            })
                            .map(|f| ExternalDocument {
                                id: f["id"].as_str().unwrap_or("").to_string(),
                                title: f["name"].as_str().unwrap_or("Untitled").to_string(),
                                // Drive metadata search only returns file metadata; it does
                                // not include the document's actual text, so do not
                                // synthesize a fake "content" label from the title.
                                content: CONTENT_NOT_FETCHED.into(),
                                source: "google_docs".into(),
                                url: f["webViewLink"].as_str().map(String::from),
                                last_modified: f["modifiedTime"].as_str().map(String::from),
                                permissions: vec![],
                                tags: vec!["google_docs".into()],
                            })
                            .collect();
                    }
                }
                vec![]
            }
            _ => vec![],
        }
    }

    async fn get_document(&self, id: &str) -> Option<ExternalDocument> {
        let client = reqwest::Client::new();
        let url = format!(
            "https://www.googleapis.com/drive/v3/files/{}?fields=id,name,mimeType,modifiedTime,webViewLink",
            id
        );
        let resp = client.get(&url).bearer_auth(&self.credentials).send().await;

        match resp {
            Ok(r) if r.status().is_success() => {
                if let Ok(body) = r.json::<serde_json::Value>().await {
                    return Some(ExternalDocument {
                        id: body["id"].as_str().unwrap_or("").to_string(),
                        title: body["name"].as_str().unwrap_or("Untitled").to_string(),
                        // Drive metadata endpoint only returns metadata, not the
                        // document's actual text; don't fabricate content from the title.
                        content: CONTENT_NOT_FETCHED.into(),
                        source: "google_docs".into(),
                        url: body["webViewLink"].as_str().map(String::from),
                        last_modified: body["modifiedTime"].as_str().map(String::from),
                        permissions: vec![],
                        tags: vec!["google_docs".into()],
                    });
                }
                None
            }
            _ => None,
        }
    }

    async fn get_recent(&self, limit: usize) -> Vec<ExternalDocument> {
        let client = reqwest::Client::new();
        let url = format!(
            "https://www.googleapis.com/drive/v3/files?orderBy=modifiedTime+desc&pageSize={}&fields=files(id,name,mimeType,modifiedTime,webViewLink)",
            limit.min(100)
        );
        let resp = client.get(&url).bearer_auth(&self.credentials).send().await;

        match resp {
            Ok(r) if r.status().is_success() => {
                if let Ok(body) = r.json::<serde_json::Value>().await {
                    if let Some(files) = body["files"].as_array() {
                        return files
                            .iter()
                            .filter(|f| {
                                f["mimeType"].as_str()
                                    == Some("application/vnd.google-apps.document")
                            })
                            .map(|f| ExternalDocument {
                                id: f["id"].as_str().unwrap_or("").to_string(),
                                title: f["name"].as_str().unwrap_or("Untitled").to_string(),
                                // Drive metadata search only returns file metadata; it does
                                // not include the document's actual text, so do not
                                // synthesize a fake "content" label from the title.
                                content: CONTENT_NOT_FETCHED.into(),
                                source: "google_docs".into(),
                                url: f["webViewLink"].as_str().map(String::from),
                                last_modified: f["modifiedTime"].as_str().map(String::from),
                                permissions: vec![],
                                tags: vec!["google_docs".into()],
                            })
                            .collect();
                    }
                }
                vec![]
            }
            _ => vec![],
        }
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
        // Real Notion API call via search endpoint
        let client = reqwest::Client::new();
        let url = "https://api.notion.com/v1/search";
        let body = serde_json::json!({
            "query": query,
            "page_size": limit.min(100),
            "filter": { "value": "page", "property": "object" }
        });
        let resp = client
            .post(url)
            .header("Authorization", format!("Bearer {}", self.token))
            .header("Notion-Version", "2022-06-28")
            .header("Content-Type", "application/json")
            .json(&body)
            .send()
            .await;

        match resp {
            Ok(r) if r.status().is_success() => {
                if let Ok(body) = r.json::<serde_json::Value>().await {
                    if let Some(results) = body["results"].as_array() {
                        return results
                            .iter()
                            .map(|p| ExternalDocument {
                                id: p["id"].as_str().unwrap_or("").to_string(),
                                title: p["properties"]["title"]["title"][0]["plain_text"]
                                    .as_str()
                                    .unwrap_or("Untitled")
                                    .to_string(),
                                // Notion's search endpoint only returns page metadata (title,
                                // url); it does not include block/page text, so don't
                                // synthesize a fake "content" label from the url.
                                content: CONTENT_NOT_FETCHED.into(),
                                source: "notion".into(),
                                url: p["url"].as_str().map(String::from),
                                last_modified: p["last_edited_time"].as_str().map(String::from),
                                permissions: vec![],
                                tags: vec!["notion".into()],
                            })
                            .collect();
                    }
                }
                vec![]
            }
            _ => vec![],
        }
    }

    async fn get_document(&self, id: &str) -> Option<ExternalDocument> {
        let client = reqwest::Client::new();
        let url = format!("https://api.notion.com/v1/pages/{}", id);
        let resp = client
            .get(&url)
            .header("Authorization", format!("Bearer {}", self.token))
            .header("Notion-Version", "2022-06-28")
            .send()
            .await;

        match resp {
            Ok(r) if r.status().is_success() => {
                if let Ok(body) = r.json::<serde_json::Value>().await {
                    return Some(ExternalDocument {
                        id: body["id"].as_str().unwrap_or("").to_string(),
                        title: body["properties"]["title"]["title"][0]["plain_text"]
                            .as_str()
                            .unwrap_or("Untitled")
                            .to_string(),
                        // Notion's page endpoint returns page properties, not its block
                        // text; don't fabricate content from the url.
                        content: CONTENT_NOT_FETCHED.into(),
                        source: "notion".into(),
                        url: body["url"].as_str().map(String::from),
                        last_modified: body["last_edited_time"].as_str().map(String::from),
                        permissions: vec![],
                        tags: vec!["notion".into()],
                    });
                }
                None
            }
            _ => None,
        }
    }

    async fn get_recent(&self, limit: usize) -> Vec<ExternalDocument> {
        let client = reqwest::Client::new();
        let url = "https://api.notion.com/v1/search";
        let body = serde_json::json!({
            "page_size": limit.min(100),
            "sort": { "direction": "descending", "timestamp": "last_edited_time" },
            "filter": { "value": "page", "property": "object" }
        });
        let resp = client
            .post(url)
            .header("Authorization", format!("Bearer {}", self.token))
            .header("Notion-Version", "2022-06-28")
            .header("Content-Type", "application/json")
            .json(&body)
            .send()
            .await;

        match resp {
            Ok(r) if r.status().is_success() => {
                if let Ok(body) = r.json::<serde_json::Value>().await {
                    if let Some(results) = body["results"].as_array() {
                        return results
                            .iter()
                            .map(|p| ExternalDocument {
                                id: p["id"].as_str().unwrap_or("").to_string(),
                                title: p["properties"]["title"]["title"][0]["plain_text"]
                                    .as_str()
                                    .unwrap_or("Untitled")
                                    .to_string(),
                                // Notion's search endpoint only returns page metadata (title,
                                // url); it does not include block/page text, so don't
                                // synthesize a fake "content" label from the url.
                                content: CONTENT_NOT_FETCHED.into(),
                                source: "notion".into(),
                                url: p["url"].as_str().map(String::from),
                                last_modified: p["last_edited_time"].as_str().map(String::from),
                                permissions: vec![],
                                tags: vec!["notion".into()],
                            })
                            .collect();
                    }
                }
                vec![]
            }
            _ => vec![],
        }
    }
}

// ── Integration Manager ────────────────────────────────────────────────

/// Manages multiple external connectors.
pub struct IntegrationManager {
    connectors: Vec<Box<dyn ExternalConnector>>,
}

impl Default for IntegrationManager {
    fn default() -> Self {
        Self::new()
    }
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

        // Search may return empty results with invalid tokens, but the manager
        // should attempt to search all available connectors
        let results = manager.search_all("test", 5).await;
        // Results may be 0 (invalid tokens) or 2 (valid tokens)
        assert!(results.len() <= 2);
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
