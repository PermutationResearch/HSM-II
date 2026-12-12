//! SearXNG JSON search adapter for Company OS.
//!
//! This is intentionally search-only. Extraction still belongs to the existing
//! ingest/extract lanes so Company OS can pair free/self-hosted search with a
//! separate content provider when needed.

use anyhow::{anyhow, Result};
use reqwest::{Client, Url};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashSet;

pub const DEFAULT_SEARXNG_TIMEOUT_SECS: u64 = 10;
pub const MAX_SEARXNG_PAGES: u32 = 5;
pub const MAX_SEARXNG_RESULTS: usize = 50;
pub const MAX_SEARXNG_BODY_BYTES: usize = 2 * 1024 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SearxngSearchResult {
    pub title: String,
    pub url: String,
    pub snippet: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub engine: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub published_date: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub score: Option<f64>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SearxngSearchReport {
    pub provider: String,
    pub query: String,
    pub categories: String,
    pub pages_requested: u32,
    pub pages_fetched: u32,
    pub results: Vec<SearxngSearchResult>,
}

pub fn searxng_client() -> Result<Client> {
    Client::builder()
        .timeout(std::time::Duration::from_secs(DEFAULT_SEARXNG_TIMEOUT_SECS))
        .user_agent("HSM-II Company OS/0.1 SearXNG JSON Adapter")
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .build()
        .map_err(Into::into)
}

pub fn normalize_searxng_categories(raw: Option<&str>) -> Result<String> {
    let Some(raw) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok("general".to_string());
    };

    if raw.len() > 120 {
        return Err(anyhow!("categories is too long"));
    }

    let mut out = Vec::new();
    for part in raw.split(',') {
        let item = part.trim().replace(' ', "_").to_ascii_lowercase();
        if item.is_empty() {
            continue;
        }
        if !item
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        {
            return Err(anyhow!("invalid SearXNG category: {item}"));
        }
        out.push(item);
    }

    if out.is_empty() {
        Ok("general".to_string())
    } else {
        Ok(out.join(","))
    }
}

pub fn build_searxng_url(
    base_url: &str,
    query: &str,
    categories: &str,
    page: u32,
    language: Option<&str>,
    time_range: Option<&str>,
    safesearch: Option<u8>,
) -> Result<Url> {
    let mut url = Url::parse(base_url.trim()).map_err(|e| anyhow!("invalid SEARXNG_URL: {e}"))?;
    match url.scheme() {
        "http" | "https" => {}
        _ => return Err(anyhow!("SEARXNG_URL must use http or https")),
    }

    let path = url.path().trim_end_matches('/');
    if path.is_empty() || path == "/" {
        url.set_path("/search");
    } else if !path.ends_with("/search") {
        url.set_path(&format!("{path}/search"));
    }
    url.set_query(None);

    {
        let mut pairs = url.query_pairs_mut();
        pairs
            .append_pair("q", query)
            .append_pair("format", "json")
            .append_pair("categories", categories)
            .append_pair("pageno", &page.max(1).to_string());
        if let Some(language) = language.map(str::trim).filter(|s| !s.is_empty()) {
            pairs.append_pair("language", language);
        }
        if let Some(time_range) = time_range.map(str::trim).filter(|s| !s.is_empty()) {
            pairs.append_pair("time_range", time_range);
        }
        if let Some(safesearch) = safesearch {
            pairs.append_pair("safesearch", &safesearch.min(2).to_string());
        }
    }

    Ok(url)
}

pub async fn search_searxng(
    client: &Client,
    base_url: &str,
    query: &str,
    categories: &str,
    pages: u32,
    limit: usize,
    language: Option<&str>,
    time_range: Option<&str>,
    safesearch: Option<u8>,
) -> Result<SearxngSearchReport> {
    let query = query.trim();
    if query.is_empty() {
        return Err(anyhow!("query is required"));
    }

    let pages_requested = pages.clamp(1, MAX_SEARXNG_PAGES);
    let limit = limit.clamp(1, MAX_SEARXNG_RESULTS);
    let mut results = Vec::new();
    let mut seen = HashSet::new();
    let mut pages_fetched = 0;

    for page in 1..=pages_requested {
        let url = build_searxng_url(
            base_url, query, categories, page, language, time_range, safesearch,
        )?;
        let response = client.get(url).send().await?;
        let status = response.status();
        let body = response.bytes().await?;
        if body.len() > MAX_SEARXNG_BODY_BYTES {
            return Err(anyhow!(
                "SearXNG response exceeded {MAX_SEARXNG_BODY_BYTES} bytes"
            ));
        }
        let text = String::from_utf8_lossy(&body);
        if !status.is_success() {
            return Err(anyhow!(
                "SearXNG HTTP {}: {}",
                status.as_u16(),
                text.chars().take(500).collect::<String>()
            ));
        }

        let parsed: Value = serde_json::from_str(&text)?;
        let Some(items) = parsed.get("results").and_then(|v| v.as_array()) else {
            return Err(anyhow!("SearXNG JSON did not contain a results array"));
        };
        pages_fetched += 1;
        if items.is_empty() {
            break;
        }

        for item in items {
            if results.len() >= limit {
                break;
            }
            let Some(url) = item.get("url").and_then(|v| v.as_str()).map(str::trim) else {
                continue;
            };
            if url.is_empty() || !seen.insert(url.to_string()) {
                continue;
            }
            let title = item
                .get("title")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(url)
                .to_string();
            let snippet = item
                .get("content")
                .or_else(|| item.get("snippet"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .chars()
                .take(1000)
                .collect::<String>();

            results.push(SearxngSearchResult {
                title,
                url: url.to_string(),
                snippet,
                engine: item
                    .get("engine")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string()),
                category: item
                    .get("category")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string()),
                published_date: item
                    .get("publishedDate")
                    .or_else(|| item.get("published_date"))
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string()),
                score: item.get("score").and_then(|v| v.as_f64()),
            });
        }

        if results.len() >= limit {
            break;
        }
    }

    Ok(SearxngSearchReport {
        provider: "searxng".to_string(),
        query: query.to_string(),
        categories: categories.to_string(),
        pages_requested,
        pages_fetched,
        results,
    })
}

pub fn format_searxng_results(report: &SearxngSearchReport) -> String {
    if report.results.is_empty() {
        return format!(
            "SearXNG returned no results for `{}` in categories `{}`.",
            report.query, report.categories
        );
    }

    let mut out = format!(
        "SearXNG results for `{}` ({}, {} page{} fetched):\n\n",
        report.query,
        report.categories,
        report.pages_fetched,
        if report.pages_fetched == 1 { "" } else { "s" }
    );
    for (idx, result) in report.results.iter().enumerate() {
        out.push_str(&format!(
            "{}. {}\n   URL: {}\n",
            idx + 1,
            result.title,
            result.url
        ));
        if !result.snippet.is_empty() {
            out.push_str(&format!("   {}\n", result.snippet));
        }
        if let Some(engine) = &result.engine {
            out.push_str(&format!("   Engine: {engine}\n"));
        }
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_searxng_json_url_with_category_and_page() {
        let url = build_searxng_url(
            "http://127.0.0.1:8888",
            "agent memory",
            "science,news",
            3,
            Some("en"),
            Some("month"),
            Some(2),
        )
        .unwrap();
        assert_eq!(
            url.as_str(),
            "http://127.0.0.1:8888/search?q=agent+memory&format=json&categories=science%2Cnews&pageno=3&language=en&time_range=month&safesearch=2"
        );
    }

    #[tokio::test]
    async fn search_never_forwards_the_query_to_a_redirect_target() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;
        let redirect = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", origin.local_addr().unwrap());
        let location = format!("http://{}/unexpected", redirect.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (mut socket, _) = origin.accept().await.unwrap();
            let mut request = [0; 4096];
            socket.read_exact(&mut request[..3]).await.unwrap();
            socket.read(&mut request).await.unwrap();
            let response = format!("HTTP/1.1 307 Temporary Redirect\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            socket.write_all(response.as_bytes()).await.unwrap();
        });
        let result = search_searxng(
            &searxng_client().unwrap(),
            &base,
            "company-only",
            "general",
            1,
            5,
            None,
            None,
            None,
        )
        .await;
        server.await.unwrap();
        assert!(result.unwrap_err().to_string().contains("307"));
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(50), redirect.accept())
                .await
                .is_err()
        );
    }

    #[test]
    fn normalizes_categories_for_searxng() {
        assert_eq!(normalize_searxng_categories(None).unwrap(), "general");
        assert_eq!(
            normalize_searxng_categories(Some("News, Science, social media")).unwrap(),
            "news,science,social_media"
        );
        assert!(normalize_searxng_categories(Some("news;<script>")).is_err());
    }
}
