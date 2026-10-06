//! Document Creation — Google Docs API + PowerPoint generation.
//!
//! Extends NotebookReport with capabilities to create, read, and update
//! Google Docs documents and generate PowerPoint presentations from structured content.

use serde::{Deserialize, Serialize};

// ── Types ─────────────────────────────────────────────────────────────

/// Document types that can be created.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum DocumentType {
    GoogleDoc,
    PowerPoint,
    Markdown,
    Jupyter,
}

/// A slide for PowerPoint presentations.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Slide {
    pub title: String,
    pub content: Vec<SlideContent>,
    pub notes: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum SlideContent {
    Text(String),
    BulletList(Vec<String>),
    Table {
        headers: Vec<String>,
        rows: Vec<Vec<String>>,
    },
    Image {
        url: String,
        alt: String,
    },
    CodeBlock {
        language: String,
        code: String,
    },
}

/// A complete presentation.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Presentation {
    pub title: String,
    pub author: String,
    pub date: String,
    pub slides: Vec<Slide>,
    pub metadata: PresentationMetadata,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PresentationMetadata {
    pub theme: String,
    pub tags: Vec<String>,
}

/// Google Docs document structure.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GoogleDoc {
    pub document_id: Option<String>,
    pub title: String,
    pub body: Vec<DocumentBlock>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum DocumentBlock {
    Heading1(String),
    Heading2(String),
    Heading3(String),
    Paragraph(String),
    BulletList(Vec<String>),
    NumberedList(Vec<String>),
    CodeBlock {
        language: String,
        code: String,
    },
    Table {
        headers: Vec<String>,
        rows: Vec<Vec<String>>,
    },
    HorizontalRule,
    Quote(String),
}

/// Document creation result.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DocumentResult {
    pub success: bool,
    pub document_id: Option<String>,
    pub url: Option<String>,
    pub message: String,
}

// ── GoogleDocsManager ─────────────────────────────────────────────────

/// Google Docs API manager.
pub struct GoogleDocsManager {
    access_token: String,
}

impl GoogleDocsManager {
    pub fn new(access_token: String) -> Self {
        Self { access_token }
    }

    /// Create a new Google Doc.
    pub async fn create_document(&self, title: &str) -> DocumentResult {
        let client = reqwest::Client::new();
        let url = "https://docs.googleapis.com/v1/documents";
        let body = serde_json::json!({
            "title": title
        });
        let resp = client
            .post(url)
            .bearer_auth(&self.access_token)
            .header("Content-Type", "application/json")
            .json(&body)
            .send()
            .await;

        match resp {
            Ok(r) if r.status().is_success() => {
                if let Ok(doc) = r.json::<serde_json::Value>().await {
                    let doc_id = doc["documentId"].as_str().unwrap_or("").to_string();
                    DocumentResult {
                        success: true,
                        document_id: Some(doc_id.clone()),
                        url: Some(format!("https://docs.google.com/document/d/{}", doc_id)),
                        message: format!("Document '{}' created", title),
                    }
                } else {
                    DocumentResult {
                        success: false,
                        document_id: None,
                        url: None,
                        message: "Failed to parse response".into(),
                    }
                }
            }
            Ok(r) => {
                let body = r.text().await.unwrap_or_default();
                DocumentResult {
                    success: false,
                    document_id: None,
                    url: None,
                    message: format!("Docs API error: {}", body),
                }
            }
            Err(e) => DocumentResult {
                success: false,
                document_id: None,
                url: None,
                message: format!("Request failed: {}", e),
            },
        }
    }

    /// Read a Google Doc's content.
    pub async fn read_document(&self, document_id: &str) -> Option<GoogleDoc> {
        let client = reqwest::Client::new();
        let url = format!("https://docs.googleapis.com/v1/documents/{}", document_id);
        let resp = client
            .get(&url)
            .bearer_auth(&self.access_token)
            .send()
            .await;

        match resp {
            Ok(r) if r.status().is_success() => {
                if let Ok(doc) = r.json::<serde_json::Value>().await {
                    let title = doc["title"].as_str().unwrap_or("").to_string();
                    let body = parse_doc_body(&doc["body"]);
                    return Some(GoogleDoc {
                        document_id: Some(document_id.to_string()),
                        title,
                        body,
                    });
                }
                None
            }
            _ => None,
        }
    }

    /// Append content to a Google Doc using batchUpdate.
    pub async fn append_content(
        &self,
        document_id: &str,
        blocks: &[DocumentBlock],
    ) -> DocumentResult {
        let (requests, unsupported, unstyled) = blocks_to_requests(blocks);
        if requests.is_empty() {
            let (success, message) = if unsupported.is_empty() {
                (true, "No content to append".to_string())
            } else {
                (
                    false,
                    format!(
                        "No content appended: block type(s) not supported by this converter: {}",
                        unsupported.join(", ")
                    ),
                )
            };
            return DocumentResult {
                success,
                document_id: Some(document_id.to_string()),
                url: None,
                message,
            };
        }

        let client = reqwest::Client::new();
        let url = format!(
            "https://docs.googleapis.com/v1/documents/{}:batchUpdate",
            document_id
        );
        let body = serde_json::json!({
            "requests": requests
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
                let mut message = "Document content appended".to_string();
                if unstyled {
                    message.push_str(
                        "; heading/bullet/numbered/quote formatting was not applied (inserted as plain text)",
                    );
                }
                if !unsupported.is_empty() {
                    message.push_str(&format!(
                        "; skipped unsupported block type(s): {}",
                        unsupported.join(", ")
                    ));
                }
                DocumentResult {
                    success: true,
                    document_id: Some(document_id.to_string()),
                    url: Some(format!(
                        "https://docs.google.com/document/d/{}",
                        document_id
                    )),
                    message,
                }
            }
            Ok(r) => {
                let body = r.text().await.unwrap_or_default();
                DocumentResult {
                    success: false,
                    document_id: None,
                    url: None,
                    message: format!("Docs API error: {}", body),
                }
            }
            Err(e) => DocumentResult {
                success: false,
                document_id: None,
                url: None,
                message: format!("Request failed: {}", e),
            },
        }
    }
}

// ── PowerPoint Generation ─────────────────────────────────────────────

/// Generate a PowerPoint presentation as a PPTX-compatible JSON structure.
/// Returns the presentation as a JSON value that can be serialized to .pptx via a template engine.
pub fn generate_presentation(presentation: &Presentation) -> serde_json::Value {
    let slides_json: Vec<serde_json::Value> = presentation
        .slides
        .iter()
        .enumerate()
        .map(|(i, slide)| {
            let content_json: Vec<serde_json::Value> = slide
                .content
                .iter()
                .map(|c| match c {
                    SlideContent::Text(text) => serde_json::json!({
                        "type": "text",
                        "value": text
                    }),
                    SlideContent::BulletList(items) => serde_json::json!({
                        "type": "bullets",
                        "items": items
                    }),
                    SlideContent::Table { headers, rows } => serde_json::json!({
                        "type": "table",
                        "headers": headers,
                        "rows": rows
                    }),
                    SlideContent::Image { url, alt } => serde_json::json!({
                        "type": "image",
                        "url": url,
                        "alt": alt
                    }),
                    SlideContent::CodeBlock { language, code } => serde_json::json!({
                        "type": "code",
                        "language": language,
                        "code": code
                    }),
                })
                .collect();

            serde_json::json!({
                "slide_number": i + 1,
                "title": slide.title,
                "content": content_json,
                "notes": slide.notes,
            })
        })
        .collect();

    serde_json::json!({
        "presentation": {
            "title": presentation.title,
            "author": presentation.author,
            "date": presentation.date,
            "slide_count": presentation.slides.len(),
            "theme": presentation.metadata.theme,
            "tags": presentation.metadata.tags,
        },
        "slides": slides_json,
    })
}

/// Generate a report-style presentation from analysis results.
pub fn generate_report_presentation(
    title: &str,
    author: &str,
    sections: &[(String, Vec<String>)],
) -> Presentation {
    let mut slides = Vec::new();

    // Title slide
    slides.push(Slide {
        title: title.to_string(),
        content: vec![SlideContent::Text(format!("Prepared by {}", author))],
        notes: None,
    });

    // Section slides
    for (section_title, items) in sections {
        slides.push(Slide {
            title: section_title.clone(),
            content: vec![SlideContent::BulletList(items.clone())],
            notes: None,
        });
    }

    // Conclusion slide
    slides.push(Slide {
        title: "Questions & Discussion".into(),
        content: vec![SlideContent::Text("Thank you for your attention".into())],
        notes: None,
    });

    Presentation {
        title: title.to_string(),
        author: author.to_string(),
        date: chrono::Utc::now().format("%Y-%m-%d").to_string(),
        slides,
        metadata: PresentationMetadata {
            theme: "default".into(),
            tags: vec!["auto-generated".into()],
        },
    }
}

// ── Document Block Helpers ────────────────────────────────────────────

/// Convert DocumentBlocks to Google Docs API batchUpdate requests.
///
/// Returns the requests, the labels of any block kinds that have no
/// batchUpdate translation yet (so callers can report their omission instead
/// of claiming a silent success), and whether any emitted request represents
/// a block whose Google Docs paragraph style (heading/bullet/numbered/quote)
/// is not actually applied — this function only ever emits plain-text
/// `insertText` requests, so styled blocks land as unstyled text.
fn blocks_to_requests(blocks: &[DocumentBlock]) -> (Vec<serde_json::Value>, Vec<&'static str>, bool) {
    let mut requests = Vec::new();
    let mut unsupported = Vec::new();
    let mut unstyled = false;
    for block in blocks {
        match block {
            DocumentBlock::Heading1(text) => {
                requests.push(insert_text_request(text, "HEADING_1"));
                unstyled = true;
            }
            DocumentBlock::Heading2(text) => {
                requests.push(insert_text_request(text, "HEADING_2"));
                unstyled = true;
            }
            DocumentBlock::Heading3(text) => {
                requests.push(insert_text_request(text, "HEADING_3"));
                unstyled = true;
            }
            DocumentBlock::Paragraph(text) => {
                requests.push(insert_text_request(text, "NORMAL_TEXT"));
            }
            DocumentBlock::BulletList(items) => {
                for item in items {
                    requests.push(insert_text_request(item, "BULLET"));
                }
                unstyled = true;
            }
            DocumentBlock::NumberedList(items) => {
                for item in items {
                    requests.push(insert_text_request(item, "NUMBERED"));
                }
                unstyled = true;
            }
            DocumentBlock::Quote(text) => {
                requests.push(insert_text_request(text, "NORMAL_TEXT"));
                unstyled = true;
            }
            DocumentBlock::HorizontalRule => {
                requests.push(serde_json::json!({
                    "insertInlineImage": {
                        "location": { "endOfSegmentLocation": {} },
                        "uri": "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg=="
                    }
                }));
            }
            DocumentBlock::Table { .. } => {
                unsupported.push("table");
            }
            DocumentBlock::CodeBlock { .. } => {
                unsupported.push("code block");
            }
        }
    }
    (requests, unsupported, unstyled)
}

/// `_style` (HEADING_1/BULLET/NUMBERED/etc.) is accepted for callers'
/// documentation purposes but is not applied: doing so correctly requires a
/// Docs API `updateParagraphStyle`/`createParagraphBullets` request against
/// the exact index range of the inserted text, which this endOfSegmentLocation
/// insertion strategy does not track. See `blocks_to_requests`'s `unstyled`
/// flag, which callers use to disclose this instead of claiming full styling.
/// A trailing newline is appended so consecutive blocks land in separate
/// paragraphs instead of running together.
fn insert_text_request(text: &str, _style: &str) -> serde_json::Value {
    serde_json::json!({
        "insertText": {
            "location": { "endOfSegmentLocation": {} },
            "text": format!("{text}\n")
        }
    })
}

fn parse_doc_body(body: &serde_json::Value) -> Vec<DocumentBlock> {
    let mut blocks = Vec::new();
    if let Some(content) = body["content"].as_array() {
        for element in content {
            if let Some(paragraph) = element.get("paragraph") {
                let text = paragraph["elements"]
                    .as_array()
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|e| e["textRun"]["content"].as_str())
                            .collect::<String>()
                    })
                    .unwrap_or_default()
                    .trim()
                    .to_string();

                if text.is_empty() {
                    continue;
                }

                let style = paragraph["paragraphStyle"]["namedStyleType"]
                    .as_str()
                    .unwrap_or("NORMAL_TEXT");

                let block = match style {
                    "HEADING_1" => DocumentBlock::Heading1(text),
                    "HEADING_2" => DocumentBlock::Heading2(text),
                    "HEADING_3" => DocumentBlock::Heading3(text),
                    _ => DocumentBlock::Paragraph(text),
                };
                blocks.push(block);
            }
        }
    }
    blocks
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generate_presentation_basic() {
        let pres = Presentation {
            title: "Q1 Review".into(),
            author: "Agent".into(),
            date: "2026-06-22".into(),
            slides: vec![Slide {
                title: "Overview".into(),
                content: vec![SlideContent::BulletList(vec![
                    "Revenue up 15%".into(),
                    "Costs down 8%".into(),
                ])],
                notes: None,
            }],
            metadata: PresentationMetadata {
                theme: "default".into(),
                tags: vec![],
            },
        };
        let json = generate_presentation(&pres);
        assert_eq!(json["presentation"]["title"], "Q1 Review");
        assert_eq!(json["slides"][0]["title"], "Overview");
        assert_eq!(json["slides"][0]["content"][0]["type"], "bullets");
    }

    #[test]
    fn generate_report_presentation_creates_slides() {
        let sections = vec![
            ("Findings".into(), vec!["Item 1".into(), "Item 2".into()]),
            ("Recommendations".into(), vec!["Do X".into()]),
        ];
        let pres = generate_report_presentation("Report", "Agent", &sections);
        assert_eq!(pres.slides.len(), 4); // title + 2 sections + conclusion
    }

    #[test]
    fn blocks_to_requests_has_entries() {
        let blocks = vec![
            DocumentBlock::Heading1("Title".into()),
            DocumentBlock::Paragraph("Body text".into()),
            DocumentBlock::BulletList(vec!["A".into(), "B".into()]),
        ];
        let (requests, unsupported, unstyled) = blocks_to_requests(&blocks);
        assert!(requests.len() >= 3);
        assert!(unsupported.is_empty());
        assert!(unstyled);
    }
}
