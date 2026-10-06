//! Email Management — Gmail API integration for drafting, sending, categorizing, and following up.
//!
//! Extends the existing email module with Gmail API support (beyond IMAP).
//! Provides draft creation, sending, labeling, threading, and follow-up scheduling.

use serde::{Deserialize, Serialize};

// ── Types ─────────────────────────────────────────────────────────────

/// A Gmail draft.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EmailDraft {
    pub id: Option<String>,
    pub to: Vec<String>,
    pub cc: Vec<String>,
    pub bcc: Vec<String>,
    pub subject: String,
    pub body: String,
    pub body_html: Option<String>,
    pub in_reply_to: Option<String>,
    pub thread_id: Option<String>,
    pub attachments: Vec<DraftAttachment>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DraftAttachment {
    pub filename: String,
    pub content_type: String,
    pub data: Vec<u8>,
}

/// Email label for categorization.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EmailLabel {
    pub id: String,
    pub name: String,
    pub messages_total: Option<u64>,
    pub messages_unread: Option<u64>,
}

/// Categorized email result.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CategorizedEmail {
    pub id: String,
    pub subject: String,
    pub from: String,
    pub snippet: String,
    pub labels: Vec<String>,
    pub category: EmailCategory,
    pub needs_reply: bool,
    pub thread_id: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum EmailCategory {
    Inbox,
    Spam,
    Promotions,
    Social,
    Updates,
    Forums,
    Important,
    Starred,
    Custom(String),
}

/// Send result.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SendResult {
    pub success: bool,
    pub message_id: Option<String>,
    pub thread_id: Option<String>,
    pub message: String,
}

// ── GmailManager ──────────────────────────────────────────────────────

/// Gmail API manager for email operations.
pub struct GmailManager {
    access_token: String,
    user_id: String,
}

impl GmailManager {
    pub fn new(access_token: String) -> Self {
        Self {
            access_token,
            user_id: "me".to_string(),
        }
    }

    pub fn with_user_id(mut self, user_id: String) -> Self {
        self.user_id = user_id;
        self
    }

    /// List recent emails with optional query filter.
    pub async fn list_emails(&self, query: &str, max_results: usize) -> Vec<CategorizedEmail> {
        let client = reqwest::Client::new();
        let url = format!(
            "https://gmail.googleapis.com/gmail/v1/users/{}/messages?q={}&maxResults={}",
            self.user_id,
            urlencoding::encode(query),
            max_results.min(500)
        );
        let resp = client
            .get(&url)
            .bearer_auth(&self.access_token)
            .send()
            .await;

        let message_ids = match resp {
            Ok(r) if r.status().is_success() => {
                if let Ok(body) = r.json::<serde_json::Value>().await {
                    body["messages"]
                        .as_array()
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|m| m["id"].as_str().map(String::from))
                                .collect::<Vec<_>>()
                        })
                        .unwrap_or_default()
                } else {
                    vec![]
                }
            }
            _ => vec![],
        };

        // Fetch each message's details
        let mut results = Vec::new();
        for id in &message_ids {
            if let Some(email) = self.get_email_detail(id).await {
                results.push(email);
            }
        }
        results
    }

    /// Get detailed email info by ID.
    async fn get_email_detail(&self, id: &str) -> Option<CategorizedEmail> {
        let client = reqwest::Client::new();
        let url = format!(
            "https://gmail.googleapis.com/gmail/v1/users/{}/messages/{}?format=metadata",
            self.user_id, id
        );
        let resp = client
            .get(&url)
            .bearer_auth(&self.access_token)
            .send()
            .await;

        match resp {
            Ok(r) if r.status().is_success() => {
                if let Ok(body) = r.json::<serde_json::Value>().await {
                    let headers = body["payload"]["headers"]
                        .as_array()
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|h| {
                                    let name = h["name"].as_str()?;
                                    let value = h["value"].as_str()?;
                                    Some((name.to_lowercase(), value.to_string()))
                                })
                                .collect::<Vec<_>>()
                        })
                        .unwrap_or_default();

                    let subject = headers
                        .iter()
                        .find(|(n, _)| n == "subject")
                        .map(|(_, v)| v.clone())
                        .unwrap_or_else(|| "No Subject".into());

                    let from = headers
                        .iter()
                        .find(|(n, _)| n == "from")
                        .map(|(_, v)| v.clone())
                        .unwrap_or_else(|| "unknown".into());

                    let labels: Vec<String> = body["labelIds"]
                        .as_array()
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|l| l.as_str().map(String::from))
                                .collect()
                        })
                        .unwrap_or_default();

                    let category = classify_labels(&labels);
                    let needs_reply = !labels.contains(&"CATEGORY_SENT".to_string())
                        && !labels.contains(&"CATEGORY_DRAFT".to_string())
                        && !labels.contains(&"SENT".to_string());

                    return Some(CategorizedEmail {
                        id: id.to_string(),
                        subject,
                        from,
                        snippet: body["snippet"].as_str().unwrap_or("").to_string(),
                        labels,
                        category,
                        needs_reply,
                        thread_id: body["threadId"].as_str().unwrap_or(id).to_string(),
                    });
                }
                None
            }
            _ => None,
        }
    }

    /// Create a draft.
    pub async fn create_draft(&self, draft: &EmailDraft) -> SendResult {
        if let Some(result) = reject_unsupported_attachments(draft) {
            return result;
        }
        let raw = build_mime_raw(draft);
        let encoded = base64_encode_url_safe(raw.as_bytes());

        let client = reqwest::Client::new();
        let url = format!(
            "https://gmail.googleapis.com/gmail/v1/users/{}/drafts",
            self.user_id
        );
        let body = serde_json::json!({
            "message": {
                "raw": encoded,
                "threadId": draft.thread_id,
            }
        });

        let resp = client
            .post(&url)
            .bearer_auth(&self.access_token)
            .header("Content-Type", "application/json")
            .json(&body)
            .send()
            .await;

        match resp {
            Ok(r) if r.status().is_success() => {
                if let Ok(created) = r.json::<serde_json::Value>().await {
                    SendResult {
                        success: true,
                        message_id: created["id"].as_str().map(String::from),
                        thread_id: created["message"]["threadId"].as_str().map(String::from),
                        message: "Draft created".into(),
                    }
                } else {
                    SendResult {
                        success: false,
                        message_id: None,
                        thread_id: None,
                        message: "Failed to parse response".into(),
                    }
                }
            }
            Ok(r) => {
                let body = r.text().await.unwrap_or_default();
                SendResult {
                    success: false,
                    message_id: None,
                    thread_id: None,
                    message: format!("Gmail API error: {}", body),
                }
            }
            Err(e) => SendResult {
                success: false,
                message_id: None,
                thread_id: None,
                message: format!("Request failed: {}", e),
            },
        }
    }

    /// Send an email immediately.
    pub async fn send_email(&self, draft: &EmailDraft) -> SendResult {
        if let Some(result) = reject_unsupported_attachments(draft) {
            return result;
        }
        let raw = build_mime_raw(draft);
        let encoded = base64_encode_url_safe(raw.as_bytes());

        let client = reqwest::Client::new();
        let url = format!(
            "https://gmail.googleapis.com/gmail/v1/users/{}/messages/send",
            self.user_id
        );
        let body = serde_json::json!({
            "raw": encoded,
            "threadId": draft.thread_id,
        });

        let resp = client
            .post(&url)
            .bearer_auth(&self.access_token)
            .header("Content-Type", "application/json")
            .json(&body)
            .send()
            .await;

        match resp {
            Ok(r) if r.status().is_success() => {
                if let Ok(sent) = r.json::<serde_json::Value>().await {
                    SendResult {
                        success: true,
                        message_id: sent["id"].as_str().map(String::from),
                        thread_id: sent["threadId"].as_str().map(String::from),
                        message: "Email sent".into(),
                    }
                } else {
                    SendResult {
                        success: false,
                        message_id: None,
                        thread_id: None,
                        message: "Failed to parse response".into(),
                    }
                }
            }
            Ok(r) => {
                let body = r.text().await.unwrap_or_default();
                SendResult {
                    success: false,
                    message_id: None,
                    thread_id: None,
                    message: format!("Gmail API error: {}", body),
                }
            }
            Err(e) => SendResult {
                success: false,
                message_id: None,
                thread_id: None,
                message: format!("Request failed: {}", e),
            },
        }
    }

    /// Apply labels to an email.
    pub async fn modify_labels(
        &self,
        message_id: &str,
        add: &[String],
        remove: &[String],
    ) -> SendResult {
        let client = reqwest::Client::new();
        let url = format!(
            "https://gmail.googleapis.com/gmail/v1/users/{}/messages/{}/modify",
            self.user_id, message_id
        );
        let body = serde_json::json!({
            "addLabelIds": add,
            "removeLabelIds": remove,
        });
        let resp = client
            .post(&url)
            .bearer_auth(&self.access_token)
            .header("Content-Type", "application/json")
            .json(&body)
            .send()
            .await;

        match resp {
            Ok(r) if r.status().is_success() => SendResult {
                success: true,
                message_id: Some(message_id.to_string()),
                thread_id: None,
                message: "Labels modified".into(),
            },
            Ok(r) => {
                let body = r.text().await.unwrap_or_default();
                SendResult {
                    success: false,
                    message_id: None,
                    thread_id: None,
                    message: format!("Gmail API error: {}", body),
                }
            }
            Err(e) => SendResult {
                success: false,
                message_id: None,
                thread_id: None,
                message: format!("Request failed: {}", e),
            },
        }
    }

    /// List all labels.
    pub async fn list_labels(&self) -> Vec<EmailLabel> {
        let client = reqwest::Client::new();
        let url = format!(
            "https://gmail.googleapis.com/gmail/v1/users/{}/labels",
            self.user_id
        );
        let resp = client
            .get(&url)
            .bearer_auth(&self.access_token)
            .send()
            .await;

        match resp {
            Ok(r) if r.status().is_success() => {
                if let Ok(body) = r.json::<serde_json::Value>().await {
                    body["labels"]
                        .as_array()
                        .map(|arr| {
                            arr.iter()
                                .map(|l| EmailLabel {
                                    id: l["id"].as_str().unwrap_or("").to_string(),
                                    name: l["name"].as_str().unwrap_or("").to_string(),
                                    messages_total: l["messagesTotal"].as_u64(),
                                    messages_unread: l["messagesUnread"].as_u64(),
                                })
                                .collect()
                        })
                        .unwrap_or_default()
                } else {
                    vec![]
                }
            }
            _ => vec![],
        }
    }

    /// Trash an email.
    pub async fn trash_email(&self, message_id: &str) -> SendResult {
        let client = reqwest::Client::new();
        let url = format!(
            "https://gmail.googleapis.com/gmail/v1/users/{}/messages/{}/trash",
            self.user_id, message_id
        );
        let resp = client
            .post(&url)
            .bearer_auth(&self.access_token)
            .send()
            .await;

        match resp {
            Ok(r) if r.status().is_success() => SendResult {
                success: true,
                message_id: Some(message_id.to_string()),
                thread_id: None,
                message: "Email trashed".into(),
            },
            _ => SendResult {
                success: false,
                message_id: None,
                thread_id: None,
                message: "Failed to trash email".into(),
            },
        }
    }
}

// ── Helpers ───────────────────────────────────────────────────────────

fn classify_labels(labels: &[String]) -> EmailCategory {
    if labels.contains(&"CATEGORY_SPAM".to_string()) {
        EmailCategory::Spam
    } else if labels.contains(&"CATEGORY_PROMOTIONS".to_string()) {
        EmailCategory::Promotions
    } else if labels.contains(&"CATEGORY_SOCIAL".to_string()) {
        EmailCategory::Social
    } else if labels.contains(&"CATEGORY_UPDATES".to_string()) {
        EmailCategory::Updates
    } else if labels.contains(&"CATEGORY_FORUMS".to_string()) {
        EmailCategory::Forums
    } else if labels.contains(&"CATEGORY_PRIMARY".to_string())
        || labels.contains(&"INBOX".to_string())
    {
        EmailCategory::Inbox
    } else if labels.contains(&"IMPORTANT".to_string()) {
        EmailCategory::Important
    } else if labels.contains(&"STARRED".to_string()) {
        EmailCategory::Starred
    } else {
        EmailCategory::Inbox
    }
}

/// `build_mime_raw` never reads `EmailDraft.attachments`, so a draft carrying
/// attachment bytes would otherwise be sent/created silently without them.
/// Refuse honestly instead of claiming success while dropping the
/// attachments, until MIME multipart/mixed attachment embedding is
/// implemented.
fn reject_unsupported_attachments(draft: &EmailDraft) -> Option<SendResult> {
    if draft.attachments.is_empty() {
        return None;
    }
    Some(SendResult {
        success: false,
        message_id: None,
        thread_id: None,
        message: format!(
            "{} attachment(s) present but attachment embedding is not implemented; no draft/email was created",
            draft.attachments.len()
        ),
    })
}

/// Strip CR/LF from a raw RFC 5322 header value before it is interpolated
/// into the header block. Without this, a subject or address containing an
/// embedded newline (plausible for LLM-generated or externally-derived text)
/// could inject additional headers or split the message.
fn sanitize_header_value(value: &str) -> String {
    value.chars().filter(|c| *c != '\r' && *c != '\n').collect()
}

fn build_mime_raw(draft: &EmailDraft) -> String {
    let mut raw = String::new();
    raw.push_str(&format!(
        "To: {}\n",
        sanitize_header_value(&draft.to.join(", "))
    ));
    if !draft.cc.is_empty() {
        raw.push_str(&format!(
            "Cc: {}\n",
            sanitize_header_value(&draft.cc.join(", "))
        ));
    }
    if !draft.bcc.is_empty() {
        raw.push_str(&format!(
            "Bcc: {}\n",
            sanitize_header_value(&draft.bcc.join(", "))
        ));
    }
    raw.push_str(&format!(
        "Subject: {}\n",
        sanitize_header_value(&draft.subject)
    ));
    // In-Reply-To/References must be part of the header block (before the
    // blank line that separates headers from the body); appending them after
    // the body would make them literal trailing body text per RFC 5322 and
    // break reply threading.
    if let Some(ref reply_to) = draft.in_reply_to {
        let reply_to = sanitize_header_value(reply_to);
        raw.push_str(&format!("In-Reply-To: {}\n", reply_to));
        raw.push_str(&format!("References: {}\n", reply_to));
    }
    raw.push_str("MIME-Version: 1.0\n");

    if let Some(ref html) = draft.body_html {
        let boundary = "boundary_company_os";
        raw.push_str(&format!(
            "Content-Type: multipart/alternative; boundary=\"{}\"\n\n",
            boundary
        ));
        raw.push_str(&format!("--{}\n", boundary));
        raw.push_str("Content-Type: text/plain; charset=UTF-8\n\n");
        raw.push_str(&draft.body);
        raw.push_str(&format!("\n--{}\n", boundary));
        raw.push_str("Content-Type: text/html; charset=UTF-8\n\n");
        raw.push_str(html);
        raw.push_str(&format!("\n--{}--", boundary));
    } else {
        raw.push_str("Content-Type: text/plain; charset=UTF-8\n\n");
        raw.push_str(&draft.body);
    }

    raw
}

fn base64_encode_url_safe(data: &[u8]) -> String {
    use base64::Engine;
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(data)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classify_labels_correctly() {
        assert!(matches!(
            classify_labels(&["CATEGORY_PROMOTIONS".into()]),
            EmailCategory::Promotions
        ));
        assert!(matches!(
            classify_labels(&["CATEGORY_SOCIAL".into()]),
            EmailCategory::Social
        ));
        assert!(matches!(
            classify_labels(&["CATEGORY_PRIMARY".into(), "INBOX".into()]),
            EmailCategory::Inbox
        ));
        assert!(matches!(
            classify_labels(&["STARRED".into()]),
            EmailCategory::Starred
        ));
    }

    #[test]
    fn build_mime_raw_basic() {
        let draft = EmailDraft {
            id: None,
            to: vec!["alice@example.com".into()],
            cc: vec![],
            bcc: vec![],
            subject: "Hello".into(),
            body: "Hi Alice".into(),
            body_html: None,
            in_reply_to: None,
            thread_id: None,
            attachments: vec![],
        };
        let raw = build_mime_raw(&draft);
        assert!(raw.contains("To: alice@example.com"));
        assert!(raw.contains("Subject: Hello"));
        assert!(raw.contains("Hi Alice"));
    }

    #[test]
    fn build_mime_raw_with_html() {
        let draft = EmailDraft {
            id: None,
            to: vec!["bob@example.com".into()],
            cc: vec!["carol@example.com".into()],
            bcc: vec![],
            subject: "Report".into(),
            body: "See attached".into(),
            body_html: Some("<b>See attached</b>".into()),
            in_reply_to: Some("msg123".into()),
            thread_id: None,
            attachments: vec![],
        };
        let raw = build_mime_raw(&draft);
        assert!(raw.contains("Cc: carol@example.com"));
        assert!(raw.contains("multipart/alternative"));
        assert!(raw.contains("In-Reply-To: msg123"));
    }
}
