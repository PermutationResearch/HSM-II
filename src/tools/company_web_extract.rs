//! Company OS web extraction facade.
//!
//! `company_web_search` is search-only (its providers return snippets, not pages).
//! This tool gives agents the matching Company OS-native extraction surface:
//! prefer Firecrawl when configured, otherwise fall back to a bounded direct
//! HTTP extract that returns readable text.

use std::collections::{HashMap, VecDeque};
use std::sync::{Mutex, OnceLock};

#[cfg(test)]
use futures::{Stream, StreamExt};
use regex::Regex;
use reqwest::{header::CONTENT_TYPE, Client, Url};
use serde_json::{json, Value};
use uuid::Uuid;

use super::firecrawl_tool::FirecrawlScrapeTool;
use super::{Tool, ToolOutput};
use crate::tools::security::validate_outbound_url;

const MAX_EXTRACT_URLS: usize = 5;
const MAX_DIRECT_BODY_BYTES: usize = 2 * 1024 * 1024;
const DEFAULT_OUTPUT_CHARS_PER_URL: usize = 5_000;
const MAX_OUTPUT_CHARS_PER_URL: usize = 20_000;
const EXTRACTOR_VERSION: &str = "markdown-v1";
const MAX_CACHE_ENTRIES: usize = 128;

#[derive(Clone, Debug, PartialEq, Eq)]
enum ExtractionMode {
    Full,
    Filtered,
    Objective,
}

#[derive(Clone, Debug)]
struct ExtractionOptions {
    mode: ExtractionMode,
    keywords: Vec<String>,
    objective: Option<String>,
    fresh: bool,
    limit: usize,
}

impl ExtractionOptions {
    fn from_params(params: &Value) -> Result<Self, String> {
        let mode = match params
            .get("mode")
            .and_then(Value::as_str)
            .unwrap_or("full")
            .trim()
            .to_ascii_lowercase()
            .as_str()
        {
            "full" => ExtractionMode::Full,
            "filtered" => ExtractionMode::Filtered,
            "objective" => ExtractionMode::Objective,
            _ => return Err("mode must be full, filtered, or objective".to_string()),
        };
        let keywords = params
            .get("keywords")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        if mode == ExtractionMode::Filtered && keywords.is_empty() {
            return Err("filtered mode requires at least one keyword".to_string());
        }
        let objective = params
            .get("objective")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        if mode == ExtractionMode::Objective {
            return Err(
                "objective mode requires governed model execution; governed model execution is unavailable"
                    .to_string(),
            );
        }
        Ok(Self {
            mode,
            keywords,
            objective,
            fresh: params
                .get("fresh")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            limit: output_limit(params),
        })
    }
}

#[derive(Clone)]
struct CachedExtraction {
    content: String,
    backend: &'static str,
    extraction_path: &'static str,
    source_content_type: String,
    source_token_estimate: usize,
    output_token_estimate: usize,
    truncated: bool,
}

#[derive(Default)]
struct ExtractionCache {
    values: HashMap<String, CachedExtraction>,
    order: VecDeque<String>,
}

fn extraction_cache() -> &'static Mutex<ExtractionCache> {
    static CACHE: OnceLock<Mutex<ExtractionCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(ExtractionCache::default()))
}

fn cache_get(key: &str) -> Option<CachedExtraction> {
    extraction_cache().lock().ok()?.values.get(key).cloned()
}

fn cache_lookup(key: &str, options: &ExtractionOptions) -> Option<CachedExtraction> {
    if options.fresh {
        None
    } else {
        cache_get(key)
    }
}

fn cache_put(key: String, value: CachedExtraction) {
    let Ok(mut cache) = extraction_cache().lock() else {
        return;
    };
    if !cache.values.contains_key(&key) {
        cache.order.push_back(key.clone());
    }
    cache.values.insert(key, value);
    while cache.values.len() > MAX_CACHE_ENTRIES {
        if let Some(oldest) = cache.order.pop_front() {
            cache.values.remove(&oldest);
        }
    }
}

fn cache_key(url: &str, options: &ExtractionOptions) -> Result<String, String> {
    let mut canonical = Url::parse(url).map_err(|e| e.to_string())?;
    canonical.set_fragment(None);
    if (canonical.scheme() == "https" && canonical.port() == Some(443))
        || (canonical.scheme() == "http" && canonical.port() == Some(80))
    {
        canonical
            .set_port(None)
            .map_err(|_| "invalid port".to_string())?;
    }
    let mode = match options.mode {
        ExtractionMode::Full => "full",
        ExtractionMode::Filtered => "filtered",
        ExtractionMode::Objective => "objective",
    };
    Ok(format!(
        "{}|{}|{}|{}|{}|{}",
        canonical,
        EXTRACTOR_VERSION,
        mode,
        options.keywords.join("\u{1f}"),
        options.objective.as_deref().unwrap_or(""),
        options.limit
    ))
}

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

fn decode_html_entities(input: &str) -> String {
    input
        .replace("&nbsp;", " ")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
}

fn normalize_markdown(input: &str) -> String {
    let mut output = String::new();
    let mut blank = false;
    for line in input.lines().map(str::trim) {
        if line.is_empty() {
            if !blank && !output.is_empty() {
                output.push_str("\n\n");
            }
            blank = true;
        } else {
            output.push_str(line);
            output.push('\n');
            blank = false;
        }
    }
    output.trim().to_string()
}

fn attribute(tag: &str, name: &str) -> Option<String> {
    let pattern = format!(
        r#"(?i)\b{}\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+))"#,
        regex::escape(name)
    );
    let captures = Regex::new(&pattern).ok()?.captures(tag)?;
    captures
        .get(1)
        .or_else(|| captures.get(2))
        .or_else(|| captures.get(3))
        .map(|value| decode_html_entities(value.as_str()))
}

fn is_native_markdown(url: &str, content_type: Option<&str>) -> bool {
    let by_type = content_type
        .and_then(|value| value.split(';').next())
        .map(str::trim)
        .is_some_and(|value| {
            value.eq_ignore_ascii_case("text/markdown")
                || value.eq_ignore_ascii_case("text/x-markdown")
        });
    by_type
        || Url::parse(url)
            .ok()
            .map(|url| url.path().to_ascii_lowercase())
            .is_some_and(|path| path.ends_with(".md") || path.ends_with(".mdx"))
}

fn markdown_alternate_url(base_url: &str, html: &str) -> Option<String> {
    let links = Regex::new(r"(?is)<link\b[^>]*>").ok()?;
    let base = Url::parse(base_url).ok()?;
    let alternate = links.find_iter(html).find_map(|found| {
        let tag = found.as_str();
        let rel = attribute(tag, "rel").unwrap_or_default();
        let kind = attribute(tag, "type").unwrap_or_default();
        if rel
            .split_ascii_whitespace()
            .any(|part| part.eq_ignore_ascii_case("alternate"))
            && (kind.eq_ignore_ascii_case("text/markdown")
                || kind.eq_ignore_ascii_case("text/x-markdown"))
        {
            attribute(tag, "href")
                .and_then(|href| base.join(&href).ok())
                .map(|url| url.to_string())
        } else {
            None
        }
    });
    alternate
}

fn strip_tags(input: &str) -> String {
    let tags = Regex::new(r"(?is)<[^>]+>").expect("static tag regex");
    decode_html_entities(tags.replace_all(input, "").as_ref())
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn html_to_gfm(base_url: &str, input: &str) -> String {
    let ignored = Regex::new(
        r"(?is)<!--.*?-->|<(script|style|nav|footer)\b.*?</(script|style|nav|footer)\s*>",
    )
    .expect("static ignored regex");
    let mut html = ignored.replace_all(input, "").to_string();
    let pre = Regex::new(r"(?is)<pre\b[^>]*>\s*<code\b([^>]*)>(.*?)</code>\s*</pre>")
        .expect("static pre regex");
    html = pre
        .replace_all(&html, |caps: &regex::Captures<'_>| {
            let class =
                attribute(caps.get(1).map_or("", |m| m.as_str()), "class").unwrap_or_default();
            let language = class
                .split_ascii_whitespace()
                .find_map(|value| value.strip_prefix("language-"))
                .unwrap_or("");
            let code = decode_html_entities(caps.get(2).map_or("", |m| m.as_str()));
            format!("\n\n```{language}\n{}\n```\n\n", code.trim_matches('\n'))
        })
        .to_string();

    let table = Regex::new(r"(?is)<table\b[^>]*>(.*?)</table>").expect("static table regex");
    let rows = Regex::new(r"(?is)<tr\b[^>]*>(.*?)</tr>").expect("static row regex");
    let cells = Regex::new(r"(?is)<t[hd]\b[^>]*>(.*?)</t[hd]>").expect("static cell regex");
    html = table
        .replace_all(&html, |caps: &regex::Captures<'_>| {
            let data: Vec<Vec<String>> = rows
                .captures_iter(caps.get(1).map_or("", |m| m.as_str()))
                .map(|row| {
                    cells
                        .captures_iter(row.get(1).map_or("", |m| m.as_str()))
                        .map(|cell| {
                            strip_tags(cell.get(1).map_or("", |m| m.as_str())).replace('|', "\\|")
                        })
                        .collect()
                })
                .filter(|row: &Vec<String>| !row.is_empty())
                .collect();
            if data.is_empty() {
                return String::new();
            }
            let width = data.iter().map(Vec::len).max().unwrap_or(1);
            let format_row = |row: &[String]| {
                let mut padded = row.to_vec();
                padded.resize(width, String::new());
                format!("| {} |", padded.join(" | "))
            };
            let mut output = vec![
                format_row(&data[0]),
                format!("| {} |", vec!["---"; width].join(" | ")),
            ];
            output.extend(data.iter().skip(1).map(|row| format_row(row)));
            format!("\n\n{}\n\n", output.join("\n"))
        })
        .to_string();

    let links = Regex::new(r"(?is)<a\b([^>]*)>(.*?)</a>").expect("static link regex");
    let base = Url::parse(base_url).ok();
    html = links
        .replace_all(&html, |caps: &regex::Captures<'_>| {
            let label = strip_tags(caps.get(2).map_or("", |m| m.as_str()));
            let href =
                attribute(caps.get(1).map_or("", |m| m.as_str()), "href").unwrap_or_default();
            let resolved = base
                .as_ref()
                .and_then(|url| url.join(&href).ok())
                .map(|url| url.to_string())
                .unwrap_or(href);
            if resolved.starts_with("http://") || resolved.starts_with("https://") {
                format!("[{label}]({resolved})")
            } else {
                label
            }
        })
        .to_string();
    for level in 1..=6 {
        let headings = Regex::new(&format!(r"(?is)<h{level}\b[^>]*>(.*?)</h{level}>")).unwrap();
        html = headings
            .replace_all(&html, |caps: &regex::Captures<'_>| {
                format!("\n\n{} {}\n\n", "#".repeat(level), strip_tags(&caps[1]))
            })
            .to_string();
    }
    let items = Regex::new(r"(?is)<li\b[^>]*>(.*?)</li>").expect("static item regex");
    let ordered_lists = Regex::new(r"(?is)<ol\b[^>]*>(.*?)</ol>").expect("static ol regex");
    html = ordered_lists
        .replace_all(&html, |caps: &regex::Captures<'_>| {
            let lines = items
                .captures_iter(caps.get(1).map_or("", |m| m.as_str()))
                .enumerate()
                .map(|(index, item)| {
                    format!(
                        "{}. {}",
                        index + 1,
                        strip_tags(item.get(1).map_or("", |m| m.as_str()))
                    )
                })
                .collect::<Vec<_>>()
                .join("\n");
            format!("\n{lines}\n")
        })
        .to_string();
    html = items
        .replace_all(&html, |caps: &regex::Captures<'_>| {
            format!("\n- {}", strip_tags(&caps[1]))
        })
        .to_string();
    let blocks =
        Regex::new(r"(?is)</?(?:p|div|section|article|main|ul|ol|blockquote)\b[^>]*>|<br\s*/?>")
            .expect("static block regex");
    html = blocks.replace_all(&html, "\n\n").to_string();
    normalize_markdown(&decode_html_entities(
        Regex::new(r"(?is)<[^>]+>")
            .unwrap()
            .replace_all(&html, "")
            .as_ref(),
    ))
}

fn filter_markdown_sections(markdown: &str, keywords: &[String]) -> String {
    let keywords: Vec<String> = keywords
        .iter()
        .map(|word| word.trim().to_ascii_lowercase())
        .filter(|word| !word.is_empty())
        .collect();
    if keywords.is_empty() {
        return markdown.to_string();
    }
    let mut sections = Vec::new();
    let mut current = String::new();
    for line in markdown.lines() {
        if line.starts_with('#') && !current.trim().is_empty() {
            sections.push(current.trim().to_string());
            current.clear();
        }
        if !current.is_empty() {
            current.push('\n');
        }
        current.push_str(line);
    }
    if !current.trim().is_empty() {
        sections.push(current.trim().to_string());
    }
    sections
        .into_iter()
        .filter(|section| {
            let section = section.to_ascii_lowercase();
            keywords.iter().any(|word| section.contains(word))
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

fn result_metadata(url: &str, request_id: &str, success: bool, cache: &str) -> Value {
    json!({ "url": url, "request_id": request_id, "success": success, "cache": cache,
        "extraction_path": Value::Null, "source_content_type": Value::Null,
        "source_token_estimate": 0, "output_token_estimate": 0, "truncated": false,
        "source_trust": "untrusted_external" })
}

#[cfg(test)]
async fn collect_stream_limited<S, E>(mut stream: S, max: usize) -> Result<Vec<u8>, String>
where
    S: Stream<Item = Result<axum::body::Bytes, E>> + Unpin,
    E: std::fmt::Display,
{
    let mut bytes = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|error| error.to_string())?;
        if bytes.len().saturating_add(chunk.len()) > max {
            return Err(format!("response body exceeds {max} bytes"));
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

async fn response_text_limited(mut resp: reqwest::Response, max: usize) -> Result<String, String> {
    if let Some(len) = resp.content_length() {
        if len > max as u64 {
            return Err(format!("response body exceeds {max} bytes"));
        }
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(|error| error.to_string())? {
        if bytes.len().saturating_add(chunk.len()) > max {
            return Err(format!("response body exceeds {max} bytes"));
        }
        bytes.extend_from_slice(&chunk);
    }
    String::from_utf8(bytes).map_err(|e| e.to_string())
}

async fn fetch_direct(client: &Client, url: &str) -> Result<(String, String), String> {
    validate_outbound_url(url).map_err(|e| format!("outbound URL refused: {e}"))?;
    let resp = client
        .get(url)
        .header(
            reqwest::header::ACCEPT,
            "text/markdown, text/html;q=0.9, text/plain;q=0.8",
        )
        .send()
        .await
        .map_err(|e| format!("request failed: {e}"))?;
    let status = resp.status();
    if status.is_redirection() {
        return Err(format!("redirect blocked ({status})"));
    }
    if !status.is_success() {
        return Err(format!("HTTP {status}"));
    }
    let content_type = resp
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("application/octet-stream")
        .to_string();
    let body = response_text_limited(resp, MAX_DIRECT_BODY_BYTES).await?;
    Ok((body, content_type))
}

#[derive(Debug)]
struct ExtractedSource {
    content: String,
    extraction_path: &'static str,
    source_content_type: String,
    source_bytes: usize,
}

fn source_from_body(
    url: &str,
    body: &str,
    content_type: &str,
    markdown_path: &'static str,
    html_path: &'static str,
) -> ExtractedSource {
    let native_markdown = is_native_markdown(url, Some(content_type));
    let content = if native_markdown {
        body.to_string()
    } else {
        html_to_gfm(url, body)
    };
    ExtractedSource {
        source_bytes: content.len(),
        content,
        extraction_path: if native_markdown {
            markdown_path
        } else {
            html_path
        },
        source_content_type: if native_markdown {
            content_type.to_string()
        } else {
            "text/html".to_string()
        },
    }
}

fn firecrawl_source(output: &ToolOutput, url: &str) -> ExtractedSource {
    let parsed = serde_json::from_str::<Value>(&output.result).unwrap_or(Value::Null);
    let data = parsed.get("data").unwrap_or(&parsed);
    if let Some(markdown) = data
        .get("markdown")
        .or_else(|| data.get("content"))
        .or_else(|| data.get("text"))
        .and_then(|v| v.as_str())
    {
        return ExtractedSource {
            source_bytes: markdown.len(),
            content: markdown.to_string(),
            extraction_path: "firecrawl_markdown",
            source_content_type: "text/markdown".to_string(),
        };
    }
    if let Some(html) = data
        .get("rawHtml")
        .or_else(|| data.get("html"))
        .and_then(Value::as_str)
    {
        let content = html_to_gfm(url, html);
        return ExtractedSource {
            source_bytes: html.len(),
            content,
            extraction_path: "firecrawl_html_to_gfm",
            source_content_type: "text/html".to_string(),
        };
    }
    ExtractedSource {
        source_bytes: output.result.len(),
        content: output.result.clone(),
        extraction_path: "firecrawl_markdown",
        source_content_type: "text/markdown".to_string(),
    }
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
                },
                "keywords": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "Deterministic section-match terms used by filtered mode."
                },
                "mode": {
                    "type": "string",
                    "enum": ["full", "filtered", "objective"],
                    "description": "full returns the document; filtered returns matching Markdown sections; objective requires governed model execution and is currently unavailable."
                },
                "objective": {
                    "type": "string",
                    "description": "Objective for governed model extraction. Never synthesized by the direct extractor."
                },
                "fresh": {
                    "type": "boolean",
                    "description": "Bypass the bounded process cache and fetch a fresh copy."
                }
            }
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let urls = match collect_urls(&params) {
            Ok(urls) => urls,
            Err(e) => return ToolOutput::error(format!("company_web_extract: {e}")),
        };
        let options = match ExtractionOptions::from_params(&params) {
            Ok(options) => options,
            Err(error) => return ToolOutput::error(format!("company_web_extract: {error}")),
        };
        let limit = options.limit;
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
            let request_id = Uuid::new_v4().to_string();
            if let Err(e) = validate_outbound_url(&url) {
                let mut item = result_metadata(&url, &request_id, false, "miss");
                item["error"] = json!(e);
                metadata.push(item);
                blocks.push(format!("## {url}\n\nERROR: outbound URL refused: {e}"));
                continue;
            }

            let key = match cache_key(&url, &options) {
                Ok(key) => format!(
                    "{key}|{}",
                    if use_firecrawl { "firecrawl" } else { "direct" }
                ),
                Err(error) => {
                    let mut item = result_metadata(&url, &request_id, false, "miss");
                    item["error"] = json!(error);
                    metadata.push(item);
                    blocks.push(format!("## {url}\n\nERROR: invalid URL"));
                    continue;
                }
            };
            if let Some(cached) = cache_lookup(&key, &options) {
                metadata.push(json!({
                    "url": url, "request_id": request_id, "success": true,
                    "backend": cached.backend, "cache": "hit",
                    "extraction_path": cached.extraction_path,
                    "source_content_type": cached.source_content_type,
                    "source_token_estimate": cached.source_token_estimate,
                    "output_token_estimate": cached.output_token_estimate,
                    "truncated": cached.truncated,
                    "source_trust": "untrusted_external",
                }));
                blocks.push(format!("## {url}\n\n{}", cached.content));
                continue;
            }

            if use_firecrawl {
                let out = firecrawl
                    .execute(json!({ "url": url, "formats": "markdown" }))
                    .await;
                if out.success {
                    let source = firecrawl_source(&out, &url);
                    let source_token_estimate =
                        hsm_agent_context::approx_tokens(source.source_bytes);
                    let mut content = source.content;
                    if options.mode == ExtractionMode::Filtered {
                        content = filter_markdown_sections(&content, &options.keywords);
                    }
                    let (content, truncated) = text_preview(&content, limit);
                    let cached = CachedExtraction {
                        content: content.clone(),
                        backend: "firecrawl",
                        extraction_path: source.extraction_path,
                        source_content_type: source.source_content_type,
                        source_token_estimate,
                        output_token_estimate: hsm_agent_context::approx_text_tokens(&content),
                        truncated,
                    };
                    cache_put(key.clone(), cached.clone());
                    metadata.push(json!({
                        "url": url,
                        "request_id": request_id,
                        "success": true,
                        "backend": "firecrawl",
                        "cache": "miss",
                        "extraction_path": cached.extraction_path,
                        "source_content_type": cached.source_content_type,
                        "source_token_estimate": cached.source_token_estimate,
                        "output_token_estimate": cached.output_token_estimate,
                        "truncated": truncated,
                        "source_trust": "untrusted_external",
                    }));
                    blocks.push(format!("## {url}\n\n{content}"));
                    continue;
                }
                if backend == "firecrawl" {
                    let mut item = result_metadata(&url, &request_id, false, "miss");
                    item["backend"] = json!("firecrawl");
                    item["error"] = json!(out.error);
                    metadata.push(item);
                    blocks.push(format!(
                        "## {url}\n\nERROR: Firecrawl extract failed: {}",
                        out.error.unwrap_or_else(|| "unknown error".to_string())
                    ));
                    continue;
                }
            }

            match fetch_direct(&self.client, &url).await {
                Ok((body, content_type)) => {
                    let source = if is_native_markdown(&url, Some(&content_type)) {
                        source_from_body(
                            &url,
                            &body,
                            &content_type,
                            "native_markdown",
                            "html_to_gfm",
                        )
                    } else if let Some(alternate) = markdown_alternate_url(&url, &body) {
                        match fetch_direct(&self.client, &alternate).await {
                            Ok((alternate_body, alternate_type)) => source_from_body(
                                &alternate,
                                &alternate_body,
                                &alternate_type,
                                "alternate_markdown",
                                "alternate_html_to_gfm",
                            ),
                            Err(_) => source_from_body(
                                &url,
                                &body,
                                &content_type,
                                "native_markdown",
                                "html_to_gfm",
                            ),
                        }
                    } else {
                        source_from_body(
                            &url,
                            &body,
                            &content_type,
                            "native_markdown",
                            "html_to_gfm",
                        )
                    };
                    let source_token_estimate =
                        hsm_agent_context::approx_tokens(source.source_bytes);
                    let filtered = if options.mode == ExtractionMode::Filtered {
                        filter_markdown_sections(&source.content, &options.keywords)
                    } else {
                        source.content
                    };
                    let (content, truncated) = text_preview(&filtered, limit);
                    let cached = CachedExtraction {
                        content: content.clone(),
                        backend: "direct",
                        extraction_path: source.extraction_path,
                        source_content_type: source.source_content_type,
                        source_token_estimate,
                        output_token_estimate: hsm_agent_context::approx_text_tokens(&content),
                        truncated,
                    };
                    cache_put(key, cached.clone());
                    metadata.push(json!({
                        "url": url, "request_id": request_id, "success": true, "backend": "direct",
                        "cache": "miss", "extraction_path": cached.extraction_path,
                        "source_content_type": cached.source_content_type,
                        "source_token_estimate": cached.source_token_estimate,
                        "output_token_estimate": cached.output_token_estimate,
                        "truncated": cached.truncated, "source_trust": "untrusted_external",
                    }));
                    blocks.push(format!("## {url}\n\n{content}"));
                }
                Err(error) => {
                    let mut item = result_metadata(&url, &request_id, false, "miss");
                    item["backend"] = json!("direct");
                    item["error"] = json!(error);
                    metadata.push(item);
                    blocks.push(format!("## {url}\n\nERROR: {error}"));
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_markdown_detects_content_type_and_path_suffix() {
        assert!(is_native_markdown(
            "https://example.com/docs",
            Some("text/markdown; charset=utf-8")
        ));
        assert!(is_native_markdown(
            "https://example.com/guide.mdx?raw=1",
            Some("text/plain")
        ));
        assert!(!is_native_markdown(
            "https://example.com/guide.html",
            Some("text/html")
        ));
    }

    #[test]
    fn alternate_markdown_link_resolves_relative_url() {
        let html = r#"<html><head><link rel="alternate" type="text/markdown" href="/manual.md"></head></html>"#;
        assert_eq!(
            markdown_alternate_url("https://example.com/docs/page", html).as_deref(),
            Some("https://example.com/manual.md")
        );
    }

    #[test]
    fn html_to_gfm_preserves_document_structure() {
        let html = r#"
            <h1>Guide &amp; API</h1>
            <p>Read <a href="/start">the start</a>.</p>
            <ul><li>First</li><li>Second</li></ul>
            <pre><code class="language-rust">fn main() { println!("hi"); }</code></pre>
            <table><thead><tr><th>Name</th><th>Value</th></tr></thead>
            <tbody><tr><td>mode</td><td>safe</td></tr></tbody></table>
        "#;
        let markdown = html_to_gfm("https://example.com/docs/", html);
        assert!(markdown.contains("# Guide & API"));
        assert!(markdown.contains("[the start](https://example.com/start)"));
        assert!(markdown.contains("- First\n- Second"));
        assert!(markdown.contains("```rust\nfn main() { println!(\"hi\"); }\n```"));
        assert!(markdown.contains("| Name | Value |"));
        assert!(markdown.contains("| --- | --- |"));
        assert!(markdown.contains("| mode | safe |"));
    }

    #[test]
    fn html_to_gfm_preserves_ordered_list_numbering() {
        let html = "<ol><li>First</li><li>Second</li></ol><ul><li>Third</li></ul>";
        let markdown = html_to_gfm("https://example.com/", html);
        assert!(markdown.contains("1. First\n2. Second"));
        assert!(markdown.contains("- Third"));
    }

    #[tokio::test]
    async fn streaming_body_collector_rejects_overflow_without_content_length() {
        let chunks = futures::stream::iter(vec![
            Ok::<_, std::io::Error>(axum::body::Bytes::from_static(b"abcd")),
            Ok::<_, std::io::Error>(axum::body::Bytes::from_static(b"efgh")),
        ]);
        let error = collect_stream_limited(chunks, 6)
            .await
            .expect_err("chunked bodies must be stopped at the cap");
        assert_eq!(error, "response body exceeds 6 bytes");
    }

    #[test]
    fn firecrawl_html_reports_actual_kind_without_pre_truncation() {
        let raw = format!(
            "<h1>Title</h1><p>{}</p>",
            "x".repeat(MAX_OUTPUT_CHARS_PER_URL + 100)
        );
        let output = ToolOutput::success(json!({"data": {"rawHtml": raw}}).to_string());
        let source = firecrawl_source(&output, "https://example.com/docs");
        assert_eq!(source.extraction_path, "firecrawl_html_to_gfm");
        assert_eq!(source.source_content_type, "text/html");
        assert!(source.source_bytes > MAX_OUTPUT_CHARS_PER_URL);
        assert!(source.content.starts_with("# Title"));
    }

    #[test]
    fn alternate_html_reports_html_conversion_path() {
        let source = source_from_body(
            "https://example.com/manual",
            "<h1>Manual</h1>",
            "text/html",
            "alternate_markdown",
            "alternate_html_to_gfm",
        );
        assert_eq!(source.extraction_path, "alternate_html_to_gfm");
        assert_eq!(source.source_content_type, "text/html");
        assert_eq!(source.content, "# Manual");
    }

    #[test]
    fn keyword_filter_keeps_matching_sections_in_source_order() {
        let markdown = "# Intro\nGeneral text.\n\n## Auth\nUse API tokens.\n\n## Billing\nInvoices only.\n\n## Token limits\nRate limit details.";
        let filtered =
            filter_markdown_sections(markdown, &["token".to_string(), "rate limit".to_string()]);
        assert_eq!(
            filtered,
            "## Auth\nUse API tokens.\n\n## Token limits\nRate limit details."
        );
    }

    #[test]
    fn extraction_options_support_modes_fresh_and_keywords() {
        let options = ExtractionOptions::from_params(&json!({
            "mode": "filtered",
            "keywords": ["auth", "tokens"],
            "fresh": true,
            "max_chars": 7000
        }))
        .expect("valid options");
        assert_eq!(options.mode, ExtractionMode::Filtered);
        assert_eq!(options.keywords, vec!["auth", "tokens"]);
        assert!(options.fresh);
        assert_eq!(options.limit, 7000);
    }

    #[test]
    fn objective_mode_is_explicitly_unavailable_without_governed_model() {
        let error = ExtractionOptions::from_params(&json!({
            "mode": "objective",
            "objective": "summarize security"
        }))
        .expect_err("objective execution must not be synthesized locally");
        assert!(error.contains("governed model execution is unavailable"));
    }

    #[test]
    fn cache_key_is_deterministic_and_option_sensitive() {
        let a = ExtractionOptions::from_params(&json!({"mode":"filtered", "keywords":["auth"]}))
            .unwrap();
        let b = ExtractionOptions::from_params(&json!({"mode":"filtered", "keywords":["billing"]}))
            .unwrap();
        assert_eq!(
            cache_key("HTTPS://EXAMPLE.COM:443/docs#top", &a).unwrap(),
            cache_key("https://example.com/docs", &a).unwrap()
        );
        assert_ne!(
            cache_key("https://example.com/docs", &a).unwrap(),
            cache_key("https://example.com/docs", &b).unwrap()
        );
    }

    #[test]
    fn process_cache_evicts_oldest_entries_at_bound() {
        if let Ok(mut cache) = extraction_cache().lock() {
            cache.values.clear();
            cache.order.clear();
        }
        for index in 0..=MAX_CACHE_ENTRIES {
            cache_put(
                format!("bounded-cache-test-{index}"),
                CachedExtraction {
                    content: index.to_string(),
                    backend: "direct",
                    extraction_path: "native_markdown",
                    source_content_type: "text/markdown".to_string(),
                    source_token_estimate: 1,
                    output_token_estimate: 1,
                    truncated: false,
                },
            );
        }
        let cache = extraction_cache().lock().expect("cache lock");
        assert_eq!(cache.values.len(), MAX_CACHE_ENTRIES);
        assert!(!cache.values.contains_key("bounded-cache-test-0"));
        assert!(cache
            .values
            .contains_key(&format!("bounded-cache-test-{MAX_CACHE_ENTRIES}")));
    }

    #[test]
    fn fresh_option_bypasses_an_existing_cache_entry() {
        let mut options = ExtractionOptions::from_params(&json!({})).unwrap();
        let key = "fresh-cache-test";
        cache_put(
            key.to_string(),
            CachedExtraction {
                content: "cached".to_string(),
                backend: "direct",
                extraction_path: "native_markdown",
                source_content_type: "text/markdown".to_string(),
                source_token_estimate: 1,
                output_token_estimate: 1,
                truncated: false,
            },
        );
        assert!(cache_lookup(key, &options).is_some());
        options.fresh = true;
        assert!(cache_lookup(key, &options).is_none());
    }

    #[test]
    fn result_metadata_always_has_required_provenance_fields() {
        let metadata = result_metadata("https://example.com", "request-1", false, "miss");
        for field in [
            "extraction_path",
            "source_content_type",
            "cache",
            "source_token_estimate",
            "output_token_estimate",
            "truncated",
            "request_id",
        ] {
            assert!(metadata.get(field).is_some(), "missing {field}");
        }
    }

    #[test]
    fn schema_exposes_markdown_filtering_and_freshness_options() {
        let schema = CompanyWebExtractTool::new().parameters_schema();
        let properties = schema.get("properties").unwrap();
        assert!(properties.get("keywords").is_some());
        assert!(properties.get("mode").is_some());
        assert!(properties.get("objective").is_some());
        assert!(properties.get("fresh").is_some());
    }
}
