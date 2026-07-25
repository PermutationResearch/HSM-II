//! Optional ingestion of successful `web_search`, `browser_get_text`, or `firecrawl_scrape` into the world model.
//!
//! Env:
//! - `HSM_WEB_INGEST=1` — `record_experience` with extractive summary of tool output
//! - `HSM_WEB_INGEST_BELIEFS=1` — also `add_belief_with_extras` (low confidence, observation source)
//! - `HSM_WEB_INGEST_MAX_CHARS` — cap stored text (default 8000)
//! - `HSM_WEB_INGEST_BELIEF_MIN_CHARS` — min body length to add a belief (default 80)

use serde_json::Value;

use crate::hyper_stigmergy::{
    AddBeliefExtras, BeliefSource, ExperienceOutcome, HyperStigmergicMorphogenesis,
};

use super::ToolOutput;

fn env_truthy(key: &str) -> bool {
    match std::env::var(key) {
        Ok(s) => {
            let t = s.trim().to_lowercase();
            matches!(t.as_str(), "1" | "true" | "yes" | "on")
        }
        Err(_) => false,
    }
}

/// Master switch: persist web tool payloads into experiences (+ optional beliefs).
pub fn web_ingest_enabled() -> bool {
    env_truthy("HSM_WEB_INGEST")
}

pub fn web_ingest_beliefs_enabled() -> bool {
    env_truthy("HSM_WEB_INGEST_BELIEFS")
}

fn max_ingest_chars() -> usize {
    std::env::var("HSM_WEB_INGEST_MAX_CHARS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(8000)
        .clamp(500, 100_000)
}

fn min_belief_body_chars() -> usize {
    std::env::var("HSM_WEB_INGEST_BELIEF_MIN_CHARS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(80)
        .clamp(20, 10_000)
}

fn truncate_body(s: &str, max_chars: usize) -> String {
    let t = s.trim();
    let n = t.chars().count();
    if n <= max_chars {
        return t.to_string();
    }
    let take = max_chars.saturating_sub(24);
    let head: String = t.chars().take(take).collect();
    format!("{head}… [truncated, {n} chars total]")
}

/// Web tools whose successful output may enter the world model. Company OS's
/// own web surface (`company_web_search`, `company_web_extract`) and the
/// governed batched surface (`company_web_run`, bead
/// hsm-nanocodex-web-search-verticals-aua) belong here alongside the original
/// three: ingestion that only recognises the legacy tool names is blind to the
/// surface Company OS work actually uses.
const INGESTIBLE_WEB_TOOLS: &[&str] = &[
    "web_search",
    "browser_get_text",
    "firecrawl_scrape",
    "company_web_search",
    "company_web_extract",
    COMPANY_WEB_RUN,
];

/// The canonical governed web surface. Its `result` is only a status line
/// ("web.run completed (200)"); the searched text lives in `metadata`.
const COMPANY_WEB_RUN: &str = "company_web_run";

/// Concatenated `output` of every part the governed surface returned.
fn web_run_body(metadata: Option<&Value>) -> String {
    let Some(parts) = metadata
        .and_then(|m| m.get("parts"))
        .and_then(|p| p.as_array())
    else {
        return String::new();
    };
    parts
        .iter()
        .filter_map(|part| part.get("output").and_then(|o| o.as_str()))
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// True when every requested vertical produced citations. A `false` here means
/// the backend silently omitted something that was asked for, so the text is
/// incomplete evidence rather than a sourced answer.
fn web_run_verified(metadata: Option<&Value>) -> bool {
    metadata
        .and_then(|m| m.get("verified"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
}

/// Plain text body for summarization / storage.
fn extract_ingest_body(tool_name: &str, output: &ToolOutput) -> String {
    let result = output.result.as_str();
    if tool_name == COMPANY_WEB_RUN {
        // Never fall back to `result` here: it is a status line, and storing
        // "web.run completed (200)" as an experience would be pure noise.
        return web_run_body(output.metadata.as_ref());
    }
    if tool_name == "browser_get_text" {
        if let Ok(v) = serde_json::from_str::<Value>(result) {
            if let Some(t) = v.get("text").and_then(|x| x.as_str()) {
                return t.to_string();
            }
        }
    }
    if tool_name == "firecrawl_scrape" {
        if let Ok(v) = serde_json::from_str::<Value>(result) {
            if let Some(m) = v.get("markdown").and_then(|x| x.as_str()) {
                return m.to_string();
            }
            if let Some(m) = v
                .get("data")
                .and_then(|d| d.get("markdown"))
                .and_then(|x| x.as_str())
            {
                return m.to_string();
            }
            return serde_json::to_string_pretty(&v).unwrap_or_else(|_| result.to_string());
        }
    }
    result.to_string()
}

fn build_context(tool_name: &str, params: &Value) -> String {
    match tool_name {
        "web_search" => {
            let q = params
                .get("query")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            format!("tool=web_search query={q} ingest=HSM_WEB_INGEST")
        }
        "browser_get_text" => {
            let sel = params
                .get("selector")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let sid = params
                .get("session_id")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            format!(
                "tool=browser_get_text selector={} session_id={} ingest=HSM_WEB_INGEST",
                sel.trim(),
                sid.trim()
            )
        }
        "firecrawl_scrape" => {
            let u = params
                .get("url")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            format!("tool=firecrawl_scrape url={u} ingest=HSM_WEB_INGEST")
        }
        "company_web_search" => {
            let q = params
                .get("query")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            format!("tool=company_web_search query={q} ingest=HSM_WEB_INGEST")
        }
        "company_web_extract" => {
            let urls = params
                .get("urls")
                .and_then(|v| v.as_array())
                .map(|list| {
                    list.iter()
                        .filter_map(|u| u.as_str())
                        .collect::<Vec<_>>()
                        .join(",")
                })
                .or_else(|| {
                    params
                        .get("url")
                        .and_then(|v| v.as_str())
                        .map(str::to_string)
                })
                .unwrap_or_default();
            format!("tool=company_web_extract urls={urls} ingest=HSM_WEB_INGEST")
        }
        COMPANY_WEB_RUN => {
            let queries = params
                .get("search_query")
                .and_then(|v| v.as_array())
                .map(|list| {
                    list.iter()
                        .filter_map(|q| q.get("q").and_then(|v| v.as_str()))
                        .collect::<Vec<_>>()
                        .join(" | ")
                })
                .unwrap_or_default();
            format!("tool={COMPANY_WEB_RUN} query={queries} ingest=HSM_WEB_INGEST")
        }
        _ => format!("tool={tool_name} ingest=HSM_WEB_INGEST"),
    }
}

/// After a successful web tool, record experience and optionally a low-confidence belief.
pub fn ingest_web_tool_success(
    world: &mut HyperStigmergicMorphogenesis,
    tool_name: &str,
    params: &Value,
    output: &ToolOutput,
) {
    if !web_ingest_enabled() {
        return;
    }
    if !output.success {
        return;
    }
    if !INGESTIBLE_WEB_TOOLS.contains(&tool_name) {
        return;
    }

    let raw = extract_ingest_body(tool_name, output);
    let capped = truncate_body(&raw, max_ingest_chars());
    if capped.trim().len() < 20 {
        return;
    }
    // Provenance gate for the governed surface: an unverified result had a
    // requested vertical produce no citations, so it is incomplete evidence.
    // It may still be recorded as an experience -- what was seen -- but it must
    // never harden into a stored belief.
    let verified = tool_name != COMPANY_WEB_RUN || web_run_verified(output.metadata.as_ref());

    let (l0, l1) = crate::memory::derive_hierarchy(&capped);
    if l0.trim().is_empty() {
        return;
    }

    let description = if l1.len() > 400 {
        format!("{l0}\n\n{}", truncate_body(&l1, 3500))
    } else {
        format!("{l0}\n\n{l1}")
    };
    let mut context = build_context(tool_name, params);
    if !verified {
        context.push_str(" verified=false");
    }

    world.record_experience(
        &description,
        &context,
        ExperienceOutcome::Positive {
            coherence_delta: 0.12,
        },
    );

    if !web_ingest_beliefs_enabled() || !verified {
        return;
    }
    if capped.trim().len() < min_belief_body_chars() {
        return;
    }

    let extras = AddBeliefExtras {
        supporting_evidence: vec![truncate_body(&capped, 2800), context.clone()],
        ..AddBeliefExtras::default()
    };

    let belief_one_liner = if l0.chars().count() > 110 {
        let short: String = l0.chars().take(100).collect();
        format!("{short}…")
    } else {
        l0.clone()
    };

    world.add_belief_with_extras(&belief_one_liner, 0.38, BeliefSource::Observation, extras);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(result: &str) -> ToolOutput {
        ToolOutput::success(result)
    }

    #[test]
    fn extract_browser_get_text_json() {
        let j = r#"{"ok":true,"text":"Hello world page body","session_id":"x"}"#;
        let b = extract_ingest_body("browser_get_text", &ok(j));
        assert!(b.contains("Hello world"));
    }

    #[test]
    fn extract_web_search_plain() {
        let b = extract_ingest_body("web_search", &ok("1. Title\n   URL: https://x\n   snip"));
        assert!(b.starts_with("1. Title"));
    }

    #[test]
    fn extract_firecrawl_markdown() {
        let j = serde_json::json!({
            "markdown": "Title: hello from page",
            "data": {"markdown": "Title: hello from page"}
        })
        .to_string();
        let b = extract_ingest_body("firecrawl_scrape", &ok(&j));
        assert!(b.contains("hello from page"));
    }

    #[test]
    fn company_os_web_surface_is_ingestible() {
        // Ingestion that only knows the legacy tool names is blind to the
        // surface Company OS work actually uses.
        for tool in [
            "company_web_search",
            "company_web_extract",
            "company_web_run",
        ] {
            assert!(
                INGESTIBLE_WEB_TOOLS.contains(&tool),
                "{tool} must reach the world model"
            );
        }
    }

    #[test]
    fn web_run_body_comes_from_metadata_not_the_status_line() {
        // company_web_run's `result` is only a status line; the searched text
        // is in metadata.parts[].output. Reading `result` would store noise.
        let output = ok("web.run completed (200)").with_metadata(serde_json::json!({
            "parts": [
                { "output": "Ferris is the Rust mascot.", "missing_verticals": [] },
                { "output": "Crab, unofficial, since 2016.", "missing_verticals": [] }
            ],
            "verified": true
        }));
        let body = extract_ingest_body(COMPANY_WEB_RUN, &output);
        assert!(body.contains("Ferris is the Rust mascot."));
        assert!(body.contains("since 2016"));
        assert!(
            !body.contains("web.run completed"),
            "the status line must never be stored as evidence"
        );
    }

    #[test]
    fn web_run_without_parts_yields_no_body() {
        // No silent fallback to the status line when the envelope is empty.
        let output = ok("web.run completed (200)");
        assert_eq!(extract_ingest_body(COMPANY_WEB_RUN, &output), "");
        let empty = ok("web.run completed (200)")
            .with_metadata(serde_json::json!({ "parts": [], "verified": true }));
        assert_eq!(extract_ingest_body(COMPANY_WEB_RUN, &empty), "");
    }

    #[test]
    fn an_uncited_vertical_makes_the_result_unverified() {
        // missing_verticals non-empty => the backend omitted something asked
        // for, so the text is incomplete evidence and must not become a belief.
        let unverified = ok("web.run completed (200)").with_metadata(serde_json::json!({
            "parts": [{ "output": "partial", "missing_verticals": ["finance"] }],
            "verified": false
        }));
        assert!(!web_run_verified(unverified.metadata.as_ref()));
        let verified = ok("web.run completed (200)").with_metadata(serde_json::json!({
            "parts": [{ "output": "complete", "missing_verticals": [] }],
            "verified": true
        }));
        assert!(web_run_verified(verified.metadata.as_ref()));
        // A missing flag is treated as unverified, never as a pass.
        assert!(!web_run_verified(ok("x").metadata.as_ref()));
    }

    #[test]
    fn context_names_the_company_surface_and_its_query() {
        let ctx = build_context(
            COMPANY_WEB_RUN,
            &serde_json::json!({ "search_query": [{ "q": "rust mascot" }, { "q": "ferris" }] }),
        );
        assert!(ctx.contains("tool=company_web_run"));
        assert!(ctx.contains("rust mascot | ferris"));

        let search = build_context(
            "company_web_search",
            &serde_json::json!({ "query": "governed admission" }),
        );
        assert!(search.contains("tool=company_web_search"));
        assert!(search.contains("governed admission"));

        let extract = build_context(
            "company_web_extract",
            &serde_json::json!({ "urls": ["https://a", "https://b"] }),
        );
        assert!(extract.contains("tool=company_web_extract"));
        assert!(extract.contains("https://a,https://b"));
    }
}
