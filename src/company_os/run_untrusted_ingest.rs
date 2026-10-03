//! Run-scoped untrusted-input ledger (`company_run_untrusted_ingest`).
//!
//! A governed run that reads content it does not control (a web extract, an
//! MCP result, an email body, a detached process's output, a connector
//! result) is *tainted* from that moment: instructions inside that content may
//! now steer what the run asks to do. The ledger records, once per
//! `(run, kind, ref)`, when each such source was first seen. Approval
//! producers read it:
//!
//! - `tool_call_approvals` marks a tainted run's request `untrusted_input`
//!   for the person deciding, and refuses to consume a grant decided before
//!   the run first read untrusted content;
//! - `run_capability_actions` sends a tainted run's mutating native actions to
//!   the human doorbell instead of a preference or role/risk auto-allow;
//! - `gateway` forces approval for an outbound send by a tainted run;
//! - `ToolRegistry` raises a `tainted_session` approval signal for mutating
//!   effects inside a tainted Company run.
//!
//! Taint is derived only from what the server observed and recorded here.
//! A caller-supplied flag is never read.

use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

pub(crate) const WEB_EXTRACT: &str = "web_extract";
pub(crate) const MCP_RESULT: &str = "mcp_result";
pub(crate) const EMAIL_BODY: &str = "email_body";

/// At most this many sources are copied into an approval request payload.
pub(crate) const PAYLOAD_SOURCES_LIMIT: usize = 16;
/// Summary prefix shown to the person deciding a tainted run's request.
pub(crate) const SUMMARY_PREFIX: &str = "UNTRUSTED INPUT: ";

const SOURCE_REF_MAX_CHARS: usize = 256;
const TOOL_NAME_MAX_CHARS: usize = 256;
const MAX_REFS_PER_RESULT: usize = 8;
const SCAN_MAX_DEPTH: usize = 8;
const SCAN_MAX_CONTAINERS: usize = 4_096;
const UNTRUSTED_TRUST_LABEL: &str = "untrusted_external";

/// Tools whose output is fetched from the open web or a browser page.
const WEB_EXTRACT_TOOLS: &[&str] = &[
    "company_web_extract",
    "company_web_search",
    "company_wideband_search",
    "company_memory_ingest_web",
    "company_browser_snapshot_capture",
    "web_fetch",
    "web_search",
    "firecrawl_scrape",
    "http_request",
];
/// Browser tools that only manage the session and return no page content.
const BROWSER_CONTROL_TOOLS: &[&str] = &["browser_close", "browser_wait"];
/// Native tools that read raw email (`src/tools/email_tools.rs`).
const EMAIL_READ_TOOLS: &[&str] = &["read_eml", "maildir_read", "maildir_list"];
const MAIL_WORDS: &[&str] = &["mail", "inbox"];
const MAIL_READ_VERBS: &[&str] = &["read", "search", "get", "list", "inbox", "thread", "fetch"];

/// Bounded walk over the result's containers; strings are never scanned, so
/// a page that merely quotes the label does not count, and the walk is cheap.
fn walk_objects<'a>(
    value: &'a Value,
    mut visit: impl FnMut(&'a serde_json::Map<String, Value>) -> bool,
) {
    let mut stack = vec![(value, 0usize)];
    let mut containers = 0usize;
    while let Some((current, depth)) = stack.pop() {
        containers += 1;
        if containers > SCAN_MAX_CONTAINERS {
            return;
        }
        let children: Box<dyn Iterator<Item = &'a Value>> = match current {
            Value::Object(map) => {
                if visit(map) {
                    return;
                }
                Box::new(map.values())
            }
            Value::Array(items) => Box::new(items.iter()),
            _ => continue,
        };
        if depth >= SCAN_MAX_DEPTH {
            continue;
        }
        for child in children {
            if child.is_object() || child.is_array() {
                stack.push((child, depth + 1));
            }
        }
    }
}

fn carries_untrusted_marker(result: &Value) -> bool {
    let mut found = false;
    walk_objects(result, |map| {
        found = map.get("source_trust").and_then(Value::as_str) == Some(UNTRUSTED_TRUST_LABEL);
        found
    });
    found
}

fn is_web_tool(name: &str) -> bool {
    WEB_EXTRACT_TOOLS.contains(&name)
        || (name.starts_with("browser_") && !BROWSER_CONTROL_TOOLS.contains(&name))
}

/// MCP-routed tools: the provider-canonical `mcp__<server>__<tool>` form
/// (`hsm_agent_tools::tool_search::canonical_tool_name`) and the catalog key
/// form `mcp.<connector>.<tool>` (`mcp_registry::discovered_tool_key`).
fn is_mcp_tool(name: &str) -> bool {
    name.starts_with("mcp__") || name.starts_with("mcp.")
}

fn is_mail_read_tool(name: &str) -> bool {
    EMAIL_READ_TOOLS.contains(&name)
        || (is_mcp_tool(name)
            && MAIL_WORDS.iter().any(|word| name.contains(word))
            && MAIL_READ_VERBS.iter().any(|verb| name.contains(verb)))
}

/// The `source_kind` a tool result contributes to its run's taint, if any.
///
/// - `web_extract`: the result carries `source_trust: "untrusted_external"`
///   at top level or in nested metadata, or the tool fetches web/browser
///   content;
/// - `email_body`: a raw-mail read tool, native or MCP-routed;
/// - `mcp_result`: any other MCP-routed tool.
pub(crate) fn classify_tool_result(tool_name: &str, result: &Value) -> Option<&'static str> {
    let name = tool_name.trim().to_ascii_lowercase();
    if carries_untrusted_marker(result) || is_web_tool(&name) {
        return Some(WEB_EXTRACT);
    }
    if is_mail_read_tool(&name) {
        return Some(EMAIL_BODY);
    }
    if is_mcp_tool(&name) {
        return Some(MCP_RESULT);
    }
    None
}

fn bounded_text(value: &str, max_chars: usize) -> String {
    value
        .chars()
        .map(|character| {
            if character.is_control() {
                ' '
            } else {
                character
            }
        })
        .take(max_chars)
        .collect::<String>()
        .trim()
        .to_owned()
}

/// `web:<host>` for a URL, without scheme, credentials, path, query or
/// fragment: enough for a person to recognise the source, never a secret.
fn url_host_ref(url: &str) -> Option<String> {
    let (_, rest) = url.trim().split_once("://")?;
    let authority = rest.split(['/', '?', '#']).next()?;
    let host = authority.rsplit('@').next()?.to_ascii_lowercase();
    if host.is_empty() || host.chars().any(|character| character.is_whitespace()) {
        return None;
    }
    Some(format!("web:{host}"))
}

/// Source refs for one classified result: distinct URL hosts for web content
/// (at most [`MAX_REFS_PER_RESULT`]), otherwise the tool itself.
fn source_refs(kind: &str, tool_name: &str, result: &Value) -> Vec<String> {
    let mut refs: Vec<String> = Vec::new();
    if kind == WEB_EXTRACT {
        walk_objects(result, |map| {
            if let Some(reference) = map
                .get("url")
                .and_then(Value::as_str)
                .and_then(url_host_ref)
            {
                if !refs.contains(&reference) {
                    refs.push(reference);
                }
            }
            refs.len() >= MAX_REFS_PER_RESULT
        });
    }
    if refs.is_empty() {
        refs.push(format!("tool:{}", tool_name.trim()));
    }
    refs.into_iter()
        .map(|reference| bounded_text(&reference, SOURCE_REF_MAX_CHARS))
        .filter(|reference| !reference.is_empty())
        .collect()
}

async fn set_tenant_context(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
) -> Result<(), sqlx::Error> {
    // The ledger forces RLS; without the tenant context a read would see no
    // rows and admit, so every entry point installs it itself.
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

/// Record one untrusted source for `run_id`. Idempotent: the first sighting
/// keeps its `first_seen_at`.
pub(crate) async fn note_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    run_id: Uuid,
    source_kind: &str,
    source_ref: &str,
    tool_name: Option<&str>,
) -> Result<(), sqlx::Error> {
    let mut source_ref = bounded_text(source_ref, SOURCE_REF_MAX_CHARS);
    if source_ref.is_empty() {
        source_ref = "unspecified".to_owned();
    }
    let tool_name = tool_name
        .map(|name| bounded_text(name, TOOL_NAME_MAX_CHARS))
        .filter(|name| !name.is_empty());
    set_tenant_context(tx, company_id).await?;
    sqlx::query(
        r#"INSERT INTO company_run_untrusted_ingest
             (company_id, run_id, source_kind, source_ref, tool_name)
           VALUES ($1, $2, $3, $4, $5)
           ON CONFLICT (company_id, run_id, source_kind, source_ref) DO NOTHING"#,
    )
    .bind(company_id)
    .bind(run_id)
    .bind(source_kind)
    .bind(&source_ref)
    .bind(tool_name)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Classify a tool result and, when it is untrusted, record its sources for
/// the run. A result that classifies as trusted writes nothing.
pub(crate) async fn note_tool_result_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    run_id: Uuid,
    tool_name: &str,
    result: &Value,
) -> Result<(), sqlx::Error> {
    let Some(kind) = classify_tool_result(tool_name, result) else {
        return Ok(());
    };
    for source_ref in source_refs(kind, tool_name, result) {
        note_tx(tx, company_id, run_id, kind, &source_ref, Some(tool_name)).await?;
    }
    Ok(())
}

/// Every untrusted source the run has read, oldest first:
/// `(source_kind, source_ref, first_seen_at)`.
pub(crate) async fn untrusted_sources_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    run_id: Uuid,
) -> Result<Vec<(String, String, DateTime<Utc>)>, sqlx::Error> {
    set_tenant_context(tx, company_id).await?;
    sqlx::query_as(
        r#"SELECT source_kind, source_ref, first_seen_at
           FROM company_run_untrusted_ingest
           WHERE company_id=$1 AND run_id=$2
           ORDER BY first_seen_at, source_kind, source_ref"#,
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_all(&mut **tx)
    .await
}

/// True when the run has read any untrusted content.
pub(crate) async fn run_is_tainted_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    run_id: Uuid,
) -> Result<bool, sqlx::Error> {
    set_tenant_context(tx, company_id).await?;
    sqlx::query_scalar(
        r#"SELECT EXISTS(SELECT 1 FROM company_run_untrusted_ingest
                          WHERE company_id=$1 AND run_id=$2)"#,
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_one(&mut **tx)
    .await
}

/// [`run_is_tainted_tx`] on its own read-only tenant transaction, for callers
/// outside a transaction (the tool registry).
pub(crate) async fn run_is_tainted(
    pool: &PgPool,
    company_id: Uuid,
    run_id: Uuid,
) -> Result<bool, sqlx::Error> {
    let mut tx =
        company_os_core::database::begin_read_only_tenant_transaction(pool, company_id).await?;
    let tainted = run_is_tainted_tx(&mut tx, company_id, run_id).await?;
    tx.rollback().await?;
    Ok(tainted)
}

/// The earliest tainted run among `task_id`'s running runs, if any. Used where
/// a route knows the task but not the run acting on it.
pub(crate) async fn tainted_running_run_for_task_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    task_id: Uuid,
) -> Result<Option<Uuid>, sqlx::Error> {
    set_tenant_context(tx, company_id).await?;
    sqlx::query_scalar(
        r#"SELECT ingest.run_id
           FROM company_run_untrusted_ingest ingest
           JOIN agent_runs run
             ON run.company_id=ingest.company_id AND run.id=ingest.run_id
           WHERE ingest.company_id=$1 AND run.task_id=$2 AND run.status='running'
           ORDER BY ingest.first_seen_at, ingest.run_id
           LIMIT 1"#,
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_optional(&mut **tx)
    .await
}

/// The earliest `first_seen_at` among `sources`.
pub(crate) fn earliest_seen(sources: &[(String, String, DateTime<Utc>)]) -> Option<DateTime<Utc>> {
    sources.iter().map(|(_, _, seen)| *seen).min()
}

/// Approval-payload projection: at most [`PAYLOAD_SOURCES_LIMIT`] entries.
pub(crate) fn sources_payload(sources: &[(String, String, DateTime<Utc>)]) -> Value {
    Value::Array(
        sources
            .iter()
            .take(PAYLOAD_SOURCES_LIMIT)
            .map(|(kind, reference, seen)| {
                json!({ "kind": kind, "ref": reference, "first_seen_at": seen })
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn web_extract_marker_is_found_at_top_level_and_in_nested_metadata() {
        assert_eq!(
            classify_tool_result("summarize", &json!({"source_trust": "untrusted_external"})),
            Some(WEB_EXTRACT),
            "a top-level marker taints any tool"
        );
        let extract = json!({
            "success": true,
            "result": "## https://example.com\n\nbody",
            "metadata": {
                "tool": "company_web_extract",
                "results": [{"url": "https://example.com/a", "source_trust": "untrusted_external"}],
            },
        });
        assert_eq!(
            classify_tool_result("company_tools_batch", &extract),
            Some(WEB_EXTRACT)
        );
        assert_eq!(
            classify_tool_result(
                "summarize",
                &json!({"metadata": {"source_trust": "trusted"}})
            ),
            None,
            "only the untrusted_external label taints"
        );
        assert_eq!(
            classify_tool_result(
                "read_file",
                &json!({"result": "\"source_trust\": \"untrusted_external\""})
            ),
            None,
            "a string that quotes the label is content, not a marker"
        );
    }

    #[test]
    fn web_and_browser_tools_taint_without_a_marker() {
        for tool in [
            "company_web_extract",
            "web_fetch",
            "web_search",
            "firecrawl_scrape",
            "browser_get_text",
            "Browser_Navigate",
        ] {
            assert_eq!(
                classify_tool_result(tool, &json!({})),
                Some(WEB_EXTRACT),
                "{tool}"
            );
        }
        assert_eq!(classify_tool_result("browser_close", &json!({})), None);
    }

    #[test]
    fn mail_reads_are_email_bodies_and_other_mcp_tools_are_mcp_results() {
        for tool in [
            "read_eml",
            "maildir_read",
            "maildir_list",
            "mcp__outlook__outlook_email_search",
            "mcp.gmail.read_thread",
        ] {
            assert_eq!(
                classify_tool_result(tool, &json!({})),
                Some(EMAIL_BODY),
                "{tool}"
            );
        }
        for tool in ["mcp__fixture__echo", "mcp.acme_mcp.search_docs_"] {
            assert_eq!(
                classify_tool_result(tool, &json!({})),
                Some(MCP_RESULT),
                "{tool}"
            );
        }
        assert_eq!(
            classify_tool_result("mcp__outlook__outlook_send_mail", &json!({})),
            Some(MCP_RESULT),
            "a send is still an MCP result, not an email body"
        );
    }

    #[test]
    fn local_and_internal_tools_are_not_untrusted() {
        for tool in [
            "read_file",
            "bash",
            "company_list_tasks",
            "company_agent_mail_read",
            "grep",
        ] {
            assert_eq!(
                classify_tool_result(tool, &json!({"ok": true})),
                None,
                "{tool}"
            );
        }
    }

    #[test]
    fn web_refs_keep_only_the_host() {
        let refs = source_refs(
            WEB_EXTRACT,
            "company_web_extract",
            &json!({"metadata": {"results": [
                {"url": "https://user:secret@Example.com:8443/path?token=abc#frag"},
                {"url": "https://example.com:8443/other"},
                {"url": "not a url"},
            ]}}),
        );
        assert_eq!(refs, vec!["web:example.com:8443".to_owned()]);
        assert_eq!(
            source_refs(MCP_RESULT, "mcp__fixture__echo", &json!({})),
            vec!["tool:mcp__fixture__echo".to_owned()]
        );
    }

    #[test]
    fn payload_projection_is_bounded() {
        let seen = Utc::now();
        let sources: Vec<(String, String, DateTime<Utc>)> = (0..40)
            .map(|index| (WEB_EXTRACT.to_owned(), format!("web:host{index}"), seen))
            .collect();
        assert_eq!(
            sources_payload(&sources).as_array().map(Vec::len),
            Some(PAYLOAD_SOURCES_LIMIT)
        );
        assert_eq!(earliest_seen(&sources), Some(seen));
        assert_eq!(earliest_seen(&[]), None);
    }
}
