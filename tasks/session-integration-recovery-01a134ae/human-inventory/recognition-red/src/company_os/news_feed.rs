//! Per-company AI-news feed policy plus the governed RSS fetch/parse step.
//!
//! Fail-closed by absence: a company without a policy row has no configured
//! feed and cannot run digests. The policy stores exactly one operator-chosen
//! feed URL; the fetch path never accepts a caller-supplied URL. Modeled on
//! [`super::web_run_egress`] (policy + receipt in one transaction) and fetched
//! through [`crate::tools::security::governed_outbound_client`] (SSRF
//! validation, DNS pinning, redirects off).

use quick_xml::events::Event;
use quick_xml::Reader;
use serde_json::json;
use sqlx::{types::Json as SqlxJson, PgPool, Postgres, Transaction};
use uuid::Uuid;

use crate::tools::security::{governed_outbound_client, validate_outbound_url};

const CONFIGURE_ACTION: &str = "news_feed_policy_configured";
const POLICY_SCHEMA: &str = "company_os.news_feed_policy.v1";

const FETCH_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);
const MAX_BODY_BYTES: usize = 2 * 1024 * 1024;
const MAX_ITEMS: usize = 30;
const MAX_TITLE_BYTES: usize = 512;
const MAX_LINK_BYTES: usize = 2048;
const MAX_SUMMARY_BYTES: usize = 4096;
const MAX_AUTHOR_BYTES: usize = 128;

/// Effective policy for one company. Absence of a stored row yields
/// [`NewsFeedPolicy::deny_all`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewsFeedPolicy {
    pub feed_url: Option<String>,
    pub enabled: bool,
    pub model_id: Option<String>,
}

impl NewsFeedPolicy {
    #[must_use]
    pub fn deny_all() -> Self {
        Self {
            feed_url: None,
            enabled: false,
            model_id: None,
        }
    }
}

/// Loads the effective policy; a missing row is the deny-all policy.
///
/// # Errors
///
/// Fails only on database errors — absence is not an error.
pub async fn load_policy(pool: &PgPool, company_id: Uuid) -> Result<NewsFeedPolicy, sqlx::Error> {
    let row: Option<(String, bool, Option<String>)> = sqlx::query_as(
        "SELECT feed_url, enabled, model_id
           FROM company_news_feed_policy WHERE company_id = $1",
    )
    .bind(company_id)
    .fetch_optional(pool)
    .await?;
    Ok(row
        .map(|(feed_url, enabled, model_id)| NewsFeedPolicy {
            feed_url: Some(feed_url),
            enabled,
            model_id,
        })
        .unwrap_or_else(NewsFeedPolicy::deny_all))
}

/// Upserts the company's news feed policy and mints the governance receipt in
/// the caller's transaction. Validation is fail-closed: an invalid URL stores
/// nothing. `actor` must already be an authenticated principal resolved by the
/// calling surface.
///
/// # Errors
///
/// Fails on an invalid feed URL, a blank actor, or database errors.
pub(crate) async fn configure_news_feed_policy_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    feed_url: &str,
    enabled: bool,
    model_id: Option<&str>,
    actor: &str,
) -> Result<Uuid, anyhow::Error> {
    if actor.trim().is_empty() {
        anyhow::bail!("actor is required");
    }
    let url = validate_outbound_url(feed_url).map_err(|e| anyhow::anyhow!(e))?;
    let normalized = url.to_string();
    if normalized.len() > MAX_LINK_BYTES {
        anyhow::bail!("feed URL exceeds {MAX_LINK_BYTES} bytes");
    }
    let model_id = model_id.map(str::trim).filter(|m| !m.is_empty());
    let receipt_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO governance_events
             (company_id, actor, action, subject_type, subject_id, payload, severity, origin)
           VALUES ($1, $2, $3, 'company', $1::text, $4, 'info', 'external')
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(actor)
    .bind(CONFIGURE_ACTION)
    .bind(SqlxJson(json!({
        "schema": POLICY_SCHEMA,
        "feed_url": normalized,
        "enabled": enabled,
        "model_id": model_id,
    })))
    .fetch_one(&mut **tx)
    .await?;
    sqlx::query(
        r#"INSERT INTO company_news_feed_policy
               (company_id, feed_url, enabled, model_id, updated_by, receipt_id)
           VALUES ($1, $2, $3, $4, $5, $6)
           ON CONFLICT (company_id)
           DO UPDATE SET feed_url = EXCLUDED.feed_url,
                         enabled = EXCLUDED.enabled,
                         model_id = EXCLUDED.model_id,
                         updated_by = EXCLUDED.updated_by,
                         receipt_id = EXCLUDED.receipt_id,
                         updated_at = now()"#,
    )
    .bind(company_id)
    .bind(&normalized)
    .bind(enabled)
    .bind(model_id)
    .bind(actor)
    .bind(receipt_id)
    .execute(&mut **tx)
    .await?;
    Ok(receipt_id)
}

/// One parsed feed item. Every field is untrusted external data, already
/// bounded to the caps above; the link has passed `validate_outbound_url`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FeedItem {
    pub title: String,
    pub link: String,
    pub summary: String,
    pub published_raw: Option<String>,
    /// RSS `<author>` — the posting account/handle when the feed carries one.
    pub author: Option<String>,
    /// First RSS `<category>` on the item.
    pub category: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FetchedFeed {
    pub feed_title: Option<String>,
    pub items: Vec<FeedItem>,
}

/// Fetches and parses the configured RSS feed. Bounded: 15s request timeout,
/// 2 MiB body cap, at most [`MAX_ITEMS`] items with per-field byte caps.
///
/// # Errors
///
/// SSRF-blocked or unparseable URL, transport failure, non-success status,
/// oversized body, or a body with no parseable items.
pub async fn fetch_feed(url: &str) -> Result<FetchedFeed, String> {
    let (client, url) = governed_outbound_client(url).await?;
    let response = client
        .get(url)
        .timeout(FETCH_TIMEOUT)
        .header("accept", "application/rss+xml, application/xml, text/xml")
        .send()
        .await
        .map_err(|error| format!("feed fetch failed: {error}"))?;
    let status = response.status();
    if !status.is_success() {
        return Err(format!("feed fetch returned HTTP {status}"));
    }
    if let Some(len) = response.content_length() {
        if len > MAX_BODY_BYTES as u64 {
            return Err(format!("feed body exceeds {MAX_BODY_BYTES} bytes"));
        }
    }
    let body = response
        .bytes()
        .await
        .map_err(|error| format!("feed body read failed: {error}"))?;
    if body.len() > MAX_BODY_BYTES {
        return Err(format!("feed body exceeds {MAX_BODY_BYTES} bytes"));
    }
    let text = String::from_utf8_lossy(&body);
    let feed = parse_rss(&text)?;
    if feed.items.is_empty() {
        return Err("feed contained no parseable items".to_string());
    }
    Ok(feed)
}

/// Truncates on a char boundary at or below `max_bytes`.
fn bound_text(raw: &str, max_bytes: usize) -> String {
    let trimmed = raw.trim();
    if trimmed.len() <= max_bytes {
        return trimmed.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !trimmed.is_char_boundary(end) {
        end -= 1;
    }
    trimmed[..end].to_string()
}

/// Strips HTML tags with a tiny state machine (beehiiv descriptions are HTML)
/// and collapses runs of whitespace. Untrusted input in, plain text out.
fn strip_html(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len().min(MAX_SUMMARY_BYTES * 2));
    let mut in_tag = false;
    for c in raw.chars() {
        match c {
            '<' => in_tag = true,
            '>' if in_tag => {
                in_tag = false;
                out.push(' ');
            }
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    let mut collapsed = String::with_capacity(out.len());
    let mut last_space = false;
    for c in out.chars() {
        if c.is_whitespace() {
            if !last_space && !collapsed.is_empty() {
                collapsed.push(' ');
            }
            last_space = true;
        } else {
            collapsed.push(c);
            last_space = false;
        }
    }
    collapsed.trim().to_string()
}

fn decode_text(decoded: &str) -> String {
    quick_xml::escape::unescape(decoded)
        .map(|c| c.into_owned())
        .unwrap_or_else(|_| decoded.to_string())
}

/// Parses RSS 2.0 `<channel><title>` + `<item>` title/link/description/pubDate
/// with a bounded pull parse. Items with a missing or SSRF-blocked link are
/// dropped, never surfaced.
pub fn parse_rss(text: &str) -> Result<FetchedFeed, String> {
    // No trim_text: quick-xml 0.38 splits text at entity references
    // (`Event::GeneralRef`), and per-event trimming would eat the legitimate
    // spacing around them. `bound_text` trims the assembled field instead.
    let mut reader = Reader::from_str(text);

    #[derive(Default)]
    struct PendingItem {
        title: String,
        link: String,
        summary: String,
        published_raw: Option<String>,
        author: Option<String>,
        category: Option<String>,
    }

    let mut feed_title: Option<String> = None;
    let mut items: Vec<FeedItem> = Vec::new();
    let mut in_item = false;
    let mut pending = PendingItem::default();
    let mut field: Option<&'static str> = None;
    let mut text_buf = String::new();

    loop {
        match reader.read_event() {
            Ok(Event::Start(start)) => {
                let name = start.local_name();
                match name.as_ref() {
                    b"item" => {
                        in_item = true;
                        pending = PendingItem::default();
                    }
                    b"title" => {
                        field = Some("title");
                        text_buf.clear();
                    }
                    b"link" if in_item => {
                        field = Some("link");
                        text_buf.clear();
                    }
                    b"description" if in_item => {
                        field = Some("description");
                        text_buf.clear();
                    }
                    b"pubDate" if in_item => {
                        field = Some("pubDate");
                        text_buf.clear();
                    }
                    b"author" if in_item => {
                        field = Some("author");
                        text_buf.clear();
                    }
                    b"category" if in_item => {
                        field = Some("category");
                        text_buf.clear();
                    }
                    _ => field = None,
                }
            }
            Ok(Event::Text(t)) => {
                if field.is_some() {
                    let decoded = t
                        .decode()
                        .map_err(|error| format!("feed text decode failed: {error}"))?;
                    text_buf.push_str(&decode_text(&decoded));
                }
            }
            Ok(Event::CData(c)) => {
                if field.is_some() {
                    let decoded = c
                        .decode()
                        .map_err(|error| format!("feed cdata decode failed: {error}"))?;
                    text_buf.push_str(&decoded);
                }
            }
            // quick-xml 0.38 surfaces `&#36;` / `&amp;`-style references as
            // their own events instead of leaving them inside Text.
            Ok(Event::GeneralRef(r)) => {
                if field.is_some() {
                    if let Ok(Some(c)) = r.resolve_char_ref() {
                        text_buf.push(c);
                    } else if let Ok(name) = r.decode() {
                        match name.as_ref() {
                            "amp" => text_buf.push('&'),
                            "lt" => text_buf.push('<'),
                            "gt" => text_buf.push('>'),
                            "quot" => text_buf.push('"'),
                            "apos" => text_buf.push('\''),
                            // Unknown entity: keep it visibly unresolved
                            // rather than silently dropping content.
                            other => {
                                text_buf.push('&');
                                text_buf.push_str(other);
                                text_buf.push(';');
                            }
                        }
                    }
                }
            }
            Ok(Event::End(end)) => {
                let name = end.local_name();
                match (name.as_ref(), field.take()) {
                    (b"title", Some("title")) => {
                        if in_item {
                            pending.title = bound_text(&text_buf, MAX_TITLE_BYTES);
                        } else if feed_title.is_none() {
                            feed_title = Some(bound_text(&text_buf, MAX_TITLE_BYTES));
                        }
                    }
                    (b"link", Some("link")) => {
                        pending.link = bound_text(&text_buf, MAX_LINK_BYTES);
                    }
                    (b"description", Some("description")) => {
                        pending.summary = bound_text(&strip_html(&text_buf), MAX_SUMMARY_BYTES);
                    }
                    (b"pubDate", Some("pubDate")) => {
                        let published = bound_text(&text_buf, MAX_TITLE_BYTES);
                        if !published.is_empty() {
                            pending.published_raw = Some(published);
                        }
                    }
                    (b"author", Some("author")) => {
                        let author = bound_text(&text_buf, MAX_AUTHOR_BYTES);
                        if !author.is_empty() {
                            pending.author = Some(author);
                        }
                    }
                    (b"category", Some("category")) => {
                        let category = bound_text(&text_buf, MAX_AUTHOR_BYTES);
                        if !category.is_empty() && pending.category.is_none() {
                            pending.category = Some(category);
                        }
                    }
                    (b"item", _) => {
                        in_item = false;
                        if items.len() < MAX_ITEMS
                            && !pending.title.is_empty()
                            && validate_outbound_url(&pending.link).is_ok()
                        {
                            items.push(FeedItem {
                                title: std::mem::take(&mut pending.title),
                                link: std::mem::take(&mut pending.link),
                                summary: std::mem::take(&mut pending.summary),
                                published_raw: pending.published_raw.take(),
                                author: pending.author.take(),
                                category: pending.category.take(),
                            });
                        }
                    }
                    _ => {}
                }
                text_buf.clear();
            }
            Ok(Event::Eof) => break,
            Ok(_) => {}
            Err(error) => return Err(format!("feed XML parse failed: {error}")),
        }
        if items.len() >= MAX_ITEMS {
            break;
        }
    }
    Ok(FetchedFeed { feed_title, items })
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIXTURE: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<rss version="2.0"><channel>
  <title>Aligned News</title>
  <item>
    <title>Nvidia revenue tops &#36;96 billion</title>
    <link>https://alignednews.com/stories/one</link>
    <description><![CDATA[<p>Tom&rsquo;s Hardware reports <b>revenue</b> above $96 billion.</p>]]></description>
    <pubDate>Wed, 27 Aug 2026 02:00:00 GMT</pubDate>
    <author>tomshardware</author>
    <category>chips</category>
  </item>
  <item>
    <title>Meta settlement</title>
    <link>https://alignednews.com/stories/two</link>
    <description>WIRED reports a teen-safety settlement.</description>
  </item>
  <item>
    <title>No link item</title>
    <description>dropped</description>
  </item>
  <item>
    <title>Blocked link item</title>
    <link>https://localhost/internal</link>
    <description>dropped by SSRF policy</description>
  </item>
</channel></rss>"#;

    #[test]
    fn parses_channel_title_items_cdata_and_entities() {
        let feed = parse_rss(FIXTURE).expect("parse");
        assert_eq!(feed.feed_title.as_deref(), Some("Aligned News"));
        assert_eq!(feed.items.len(), 2);
        assert_eq!(feed.items[0].title, "Nvidia revenue tops $96 billion");
        assert_eq!(feed.items[0].link, "https://alignednews.com/stories/one");
        assert!(feed.items[0].summary.contains("revenue above $96 billion"));
        assert!(!feed.items[0].summary.contains('<'));
        assert_eq!(
            feed.items[0].published_raw.as_deref(),
            Some("Wed, 27 Aug 2026 02:00:00 GMT")
        );
        assert_eq!(feed.items[0].author.as_deref(), Some("tomshardware"));
        assert_eq!(feed.items[0].category.as_deref(), Some("chips"));
        assert_eq!(feed.items[1].published_raw, None);
        assert_eq!(feed.items[1].author, None);
    }

    #[test]
    fn drops_items_with_missing_or_blocked_links() {
        let feed = parse_rss(FIXTURE).expect("parse");
        assert!(feed.items.iter().all(|i| !i.title.contains("item")));
    }

    #[test]
    fn bounds_oversized_fields() {
        let big = "x".repeat(10_000);
        let xml = format!(
            "<rss><channel><title>t</title><item><title>{big}</title>\
             <link>https://alignednews.com/a</link>\
             <description>{big}</description></item></channel></rss>"
        );
        let feed = parse_rss(&xml).expect("parse");
        assert_eq!(feed.items.len(), 1);
        assert!(feed.items[0].title.len() <= MAX_TITLE_BYTES);
        assert!(feed.items[0].summary.len() <= MAX_SUMMARY_BYTES);
    }

    #[test]
    fn malformed_xml_never_panics_and_never_invents_items() {
        for garbage in [
            "",
            "not xml at all",
            "<rss><channel><item><title>x</title>",
            "<<<>>>",
        ] {
            match parse_rss(garbage) {
                Ok(feed) => assert!(feed.items.is_empty(), "no items from {garbage:?}"),
                Err(_) => {}
            }
        }
    }

    #[test]
    fn strip_html_collapses_whitespace() {
        assert_eq!(strip_html("<p>a</p>\n\n  <b>b</b> c"), "a b c".to_string());
    }

    /// Live-network smoke: governed client + real beehiiv/alignednews feed.
    /// Ignored by default so the suite stays hermetic; run explicitly with
    /// `cargo test --lib news_feed -- --ignored`.
    #[tokio::test]
    #[ignore = "requires outbound network access"]
    async fn live_alignednews_feed_fetches_and_parses() {
        let feed = fetch_feed("https://alignednews.com/feed.xml")
            .await
            .expect("live fetch");
        assert!(feed.feed_title.is_some());
        assert!(!feed.items.is_empty() && feed.items.len() <= MAX_ITEMS);
        assert!(feed
            .items
            .iter()
            .all(|i| !i.title.is_empty() && validate_outbound_url(&i.link).is_ok()));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn absent_policy_fails_closed(pool: sqlx::PgPool) {
        let company_id = seed_company(&pool).await;
        let policy = load_policy(&pool, company_id).await.unwrap();
        assert_eq!(policy, NewsFeedPolicy::deny_all());
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn configure_mints_receipt_and_upserts(pool: sqlx::PgPool) {
        let company_id = seed_company(&pool).await;
        let mut tx = pool.begin().await.unwrap();
        let receipt_id = configure_news_feed_policy_tx(
            &mut tx,
            company_id,
            "https://alignednews.com/feed.xml",
            true,
            Some("test-model"),
            "operator@test",
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();

        let policy = load_policy(&pool, company_id).await.unwrap();
        assert_eq!(
            policy.feed_url.as_deref(),
            Some("https://alignednews.com/feed.xml")
        );
        assert!(policy.enabled);
        assert_eq!(policy.model_id.as_deref(), Some("test-model"));

        let (event_company, action): (Uuid, String) =
            sqlx::query_as("SELECT company_id, action FROM governance_events WHERE id = $1")
                .bind(receipt_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(event_company, company_id);
        assert_eq!(action, CONFIGURE_ACTION);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn invalid_url_stores_nothing(pool: sqlx::PgPool) {
        let company_id = seed_company(&pool).await;
        let mut tx = pool.begin().await.unwrap();
        let result = configure_news_feed_policy_tx(
            &mut tx,
            company_id,
            "ftp://alignednews.com/feed.xml",
            true,
            None,
            "operator@test",
        )
        .await;
        assert!(result.is_err());
        drop(tx);
        let policy = load_policy(&pool, company_id).await.unwrap();
        assert_eq!(policy, NewsFeedPolicy::deny_all());
    }

    async fn seed_company(pool: &sqlx::PgPool) -> Uuid {
        sqlx::query_scalar(
            r#"INSERT INTO companies (slug, display_name, hsmii_home, metadata)
               VALUES ($1, 'News Co', '/tmp/news', '{}')
               RETURNING id"#,
        )
        .bind(format!("news-{}", Uuid::new_v4()))
        .fetch_one(pool)
        .await
        .expect("company")
    }
}
