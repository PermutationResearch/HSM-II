//! Company OS web extraction facade.
//!
//! `company_web_search` is search-only (SearXNG can not extract page content).
//! This tool gives agents the matching Company OS-native extraction surface:
//! prefer Firecrawl when configured, otherwise fall back to a bounded direct
//! HTTP extract that returns readable text.

use reqwest::Client;
use serde_json::{json, Value};

use super::firecrawl_tool::FirecrawlScrapeTool;
use super::{Tool, ToolOutput};
use crate::tools::security::validate_outbound_url;

const MAX_EXTRACT_URLS: usize = 5;
const MAX_DIRECT_BODY_BYTES: usize = 2 * 1024 * 1024;
const DEFAULT_OUTPUT_CHARS_PER_URL: usize = 5_000;
const MAX_OUTPUT_CHARS_PER_URL: usize = 20_000;

pub struct CompanyWebExtractTool {
    client: Client,
}

impl CompanyWebExtractTool {
    pub fn new() -> Self {
        let client = Client::builder()
            .timeout(std::time::Duration::from_secs(30))
            .redirect(reqwest::redirect::Policy::none())
            .user_agent("HSM-II Company OS/0.1 Web Extract")
            .build()
            .unwrap_or_else(|_| Client::new());
        Self { client }
    }
}

impl Default for CompanyWebExtractTool {
    fn default() -> Self {
        Self::new()
    }
}

fn configured_extract_backend(params: &Value) -> String {
    params
        .get("backend")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase)
        .or_else(|| {
            std::env::var("HSM_WEB_EXTRACT_BACKEND")
                .or_else(|_| std::env::var("WEB_EXTRACT_BACKEND"))
                .ok()
                .map(|s| s.trim().to_ascii_lowercase())
                .filter(|s| !s.is_empty())
        })
        .unwrap_or_else(|| "auto".to_string())
}

fn collect_urls(params: &Value) -> Result<Vec<String>, String> {
    let mut urls = Vec::new();
    if let Some(url) = params.get("url").and_then(|v| v.as_str()) {
        let trimmed = url.trim();
        if !trimmed.is_empty() {
            urls.push(trimmed.to_string());
        }
    }
    if let Some(items) = params.get("urls").and_then(|v| v.as_array()) {
        for item in items {
            if let Some(url) = item.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                urls.push(url.to_string());
            }
        }
    }
    urls.dedup();
    if urls.is_empty() {
        return Err("url or urls is required".to_string());
    }
    if urls.len() > MAX_EXTRACT_URLS {
        urls.truncate(MAX_EXTRACT_URLS);
    }
    Ok(urls)
}

fn output_limit(params: &Value) -> usize {
    params
        .get("max_chars")
        .or_else(|| params.get("maxChars"))
        .and_then(|v| v.as_u64())
        .map(|v| v as usize)
        .unwrap_or(DEFAULT_OUTPUT_CHARS_PER_URL)
        .clamp(1_000, MAX_OUTPUT_CHARS_PER_URL)
}

fn firecrawl_configured() -> bool {
    std::env::var("FIRECRAWL_API_KEY")
        .ok()
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false)
        || std::env::var("FIRECRAWL_API_URL")
            .ok()
            .map(|s| !s.trim().is_empty())
            .unwrap_or(false)
}

fn text_preview(raw: &str, limit: usize) -> (String, bool) {
    let count = raw.chars().count();
    if count <= limit {
        return (raw.to_string(), false);
    }
    (
        raw.chars().take(limit).collect::<String>() + "\n\n[truncated by Company OS web extract]",
        true,
    )
}

fn strip_html_to_text(input: &str) -> String {
    let mut out = String::with_capacity(input.len().min(64_000));
    let mut in_tag = false;
    let mut last_was_space = true;
    for ch in input.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => {
                in_tag = false;
                if !last_was_space {
                    out.push(' ');
                    last_was_space = true;
                }
            }
            _ if in_tag => {}
            _ if ch.is_whitespace() => {
                if !last_was_space {
                    out.push(' ');
                    last_was_space = true;
                }
            }
            _ => {
                out.push(ch);
                last_was_space = false;
            }
        }
    }
    out.replace("&nbsp;", " ")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .trim()
        .to_string()
}

async fn response_text_limited(resp: reqwest::Response, max: usize) -> Result<String, String> {
    if let Some(len) = resp.content_length() {
        if len > max as u64 {
            return Err(format!("response body exceeds {max} bytes"));
        }
    }
    let bytes = resp.bytes().await.map_err(|e| e.to_string())?;
    if bytes.len() > max {
        return Err(format!("response body exceeds {max} bytes"));
    }
    String::from_utf8(bytes.to_vec()).map_err(|e| e.to_string())
}

fn firecrawl_content(output: &ToolOutput, limit: usize) -> (String, bool) {
    let parsed = serde_json::from_str::<Value>(&output.result).unwrap_or(Value::Null);
    let data = parsed.get("data").unwrap_or(&parsed);
    let raw = data
        .get("markdown")
        .or_else(|| data.get("content"))
        .or_else(|| data.get("text"))
        .or_else(|| data.get("html"))
        .or_else(|| data.get("rawHtml"))
        .and_then(|v| v.as_str())
        .unwrap_or(&output.result);
    text_preview(raw, limit)
}

#[async_trait::async_trait]
impl Tool for CompanyWebExtractTool {
    fn name(&self) -> &str {
        "company_web_extract"
    }

    fn description(&self) -> &str {
        "Fetch and extract readable content from one or more URLs for Company OS work. Uses Firecrawl when configured or requested, otherwise falls back to a bounded direct HTTP extract. Pair with company_web_search when using search-only providers like SearXNG."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "url": {
                    "type": "string",
                    "description": "Single absolute http(s) URL to extract."
                },
                "urls": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "Optional list of up to 5 absolute http(s) URLs to extract."
                },
                "backend": {
                    "type": "string",
                    "enum": ["auto", "firecrawl", "direct"],
                    "description": "Extraction backend. auto uses Firecrawl when configured, otherwise direct."
                },
                "max_chars": {
                    "type": "integer",
                    "description": "Maximum characters returned per URL, default 5000, max 20000."
                }
            }
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let urls = match collect_urls(&params) {
            Ok(urls) => urls,
            Err(e) => return ToolOutput::error(format!("company_web_extract: {e}")),
        };
        let limit = output_limit(&params);
        let backend = configured_extract_backend(&params);
        if !matches!(backend.as_str(), "auto" | "firecrawl" | "direct") {
            return ToolOutput::error(
                "company_web_extract: backend must be auto, firecrawl, or direct",
            );
        }

        let use_firecrawl = backend == "firecrawl" || (backend == "auto" && firecrawl_configured());
        let firecrawl = FirecrawlScrapeTool::new();
        let mut blocks = Vec::new();
        let mut metadata = Vec::new();

        for url in urls {
            if let Err(e) = validate_outbound_url(&url) {
                metadata.push(json!({ "url": url, "success": false, "error": e }));
                blocks.push(format!("## {url}\n\nERROR: outbound URL refused: {e}"));
                continue;
            }

            if use_firecrawl {
                let out = firecrawl
                    .execute(json!({ "url": url, "formats": "markdown" }))
                    .await;
                if out.success {
                    let (content, truncated) = firecrawl_content(&out, limit);
                    metadata.push(json!({
                        "url": url,
                        "success": true,
                        "backend": "firecrawl",
                        "truncated": truncated,
                    }));
                    blocks.push(format!("## {url}\n\n{content}"));
                    continue;
                }
                if backend == "firecrawl" {
                    metadata.push(json!({
                        "url": url,
                        "success": false,
                        "backend": "firecrawl",
                        "error": out.error,
                    }));
                    blocks.push(format!(
                        "## {url}\n\nERROR: Firecrawl extract failed: {}",
                        out.error.unwrap_or_else(|| "unknown error".to_string())
                    ));
                    continue;
                }
            }

            match self.client.get(&url).send().await {
                Ok(resp) => {
                    let status = resp.status();
                    if status.is_redirection() {
                        metadata.push(json!({
                            "url": url,
                            "success": false,
                            "backend": "direct",
                            "status": status.as_u16(),
                            "error": "redirect blocked",
                        }));
                        blocks.push(format!("## {url}\n\nERROR: redirect blocked ({status})"));
                        continue;
                    }
                    if !status.is_success() {
                        metadata.push(json!({
                            "url": url,
                            "success": false,
                            "backend": "direct",
                            "status": status.as_u16(),
                        }));
                        blocks.push(format!("## {url}\n\nERROR: HTTP {status}"));
                        continue;
                    }
                    match response_text_limited(resp, MAX_DIRECT_BODY_BYTES).await {
                        Ok(body) => {
                            let readable = strip_html_to_text(&body);
                            let (content, truncated) = text_preview(&readable, limit);
                            metadata.push(json!({
                                "url": url,
                                "success": true,
                                "backend": "direct",
                                "truncated": truncated,
                            }));
                            blocks.push(format!("## {url}\n\n{content}"));
                        }
                        Err(e) => {
                            metadata.push(json!({
                                "url": url,
                                "success": false,
                                "backend": "direct",
                                "error": e,
                            }));
                            blocks.push(format!("## {url}\n\nERROR: {e}"));
                        }
                    }
                }
                Err(e) => {
                    metadata.push(json!({
                        "url": url,
                        "success": false,
                        "backend": "direct",
                        "error": e.to_string(),
                    }));
                    blocks.push(format!("## {url}\n\nERROR: request failed: {e}"));
                }
            }
        }

        let any_success = metadata
            .iter()
            .any(|m| m.get("success").and_then(|v| v.as_bool()).unwrap_or(false));
        let result = blocks.join("\n\n---\n\n");
        let output = if any_success {
            ToolOutput::success(result)
        } else {
            ToolOutput::error(result)
        };
        output.with_metadata(json!({
            "tool": "company_web_extract",
            "backend": if use_firecrawl { "firecrawl" } else { "direct" },
            "results": metadata,
        }))
    }
}
