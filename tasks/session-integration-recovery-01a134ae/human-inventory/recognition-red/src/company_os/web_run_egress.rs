//! Per-company egress governance for the batched `web.run` search tool
//! (bead hsm-nanocodex-web-search-verticals-aua; contract §6).
//!
//! Two non-optional Company OS deltas over the upstream design live here:
//!
//! 1. **Conversation egress is consent-gated and OFF by default** (§6.1).
//!    `web_run` never populates `SearchRequest.input` on its own; a caller
//!    that wants context-dependent queries must pass this gate, and every
//!    consented egress is receipted before the wire call.
//! 2. **The model-supplied `domains` allowlist is untrusted** (§6.2). It is
//!    re-enforced server-side here against the company's configured
//!    authorized destinations; a request naming an unauthorized domain is
//!    refused outright (never silently rewritten).
//!
//! Fail-closed by absence: a company without a policy row has consented to
//! nothing and authorizes no domain filters.

use serde_json::json;
use sqlx::{types::Json as SqlxJson, PgPool, Postgres, Row, Transaction};
use uuid::Uuid;

use crate::tools::web_run::SearchCommands;

const CONFIGURE_ACTION: &str = "authored_web_run_egress_policy_configured";
const EGRESS_ACTION: &str = "authored_web_run_conversation_egress";
const POLICY_SCHEMA: &str = "company_os.web_run_egress_policy.v1";
const MAX_ALLOWED_DOMAINS: usize = 64;
const MAX_DOMAIN_LEN: usize = 253;

/// Effective policy for one company. Absence of a stored row yields
/// [`WebRunEgressPolicy::deny_all`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebRunEgressPolicy {
    pub conversation_egress_consent: bool,
    pub allowed_domains: Vec<String>,
}

impl WebRunEgressPolicy {
    #[must_use]
    pub fn deny_all() -> Self {
        Self {
            conversation_egress_consent: false,
            allowed_domains: Vec::new(),
        }
    }
}

/// Typed refusal. Refusals are normal governed outcomes, not transport
/// errors, and they carry exactly what the operator must authorize.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EgressRefusal {
    /// The model asked to restrict search to domains the company has not
    /// authorized. The request is refused, never silently rewritten.
    UnauthorizedDomains(Vec<String>),
    /// The caller wants to send recent conversation turns to the search
    /// provider but the company has not consented (§6.1).
    ConversationEgressNotConsented,
}

impl std::fmt::Display for EgressRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnauthorizedDomains(domains) => write!(
                f,
                "web.run refused: domains not in the company's authorized destinations: {}",
                domains.join(", ")
            ),
            Self::ConversationEgressNotConsented => write!(
                f,
                "web.run refused: conversation egress requires explicit company consent"
            ),
        }
    }
}

impl std::error::Error for EgressRefusal {}

/// Loads the effective policy; a missing row is the deny-all policy.
///
/// # Errors
///
/// Fails only on database errors — absence is not an error.
pub async fn load_policy(
    pool: &PgPool,
    company_id: Uuid,
) -> Result<WebRunEgressPolicy, sqlx::Error> {
    let row = sqlx::query(
        "SELECT conversation_egress_consent, allowed_domains
           FROM company_web_run_egress_policy WHERE company_id = $1",
    )
    .bind(company_id)
    .fetch_optional(pool)
    .await?;
    Ok(row
        .map(|row| WebRunEgressPolicy {
            conversation_egress_consent: row.get("conversation_egress_consent"),
            allowed_domains: row.get("allowed_domains"),
        })
        .unwrap_or_else(WebRunEgressPolicy::deny_all))
}

fn normalize_domain(raw: &str) -> Result<String, String> {
    let domain = raw.trim().trim_end_matches('.').to_ascii_lowercase();
    if domain.is_empty() || domain.len() > MAX_DOMAIN_LEN {
        return Err(format!("invalid domain length: {raw:?}"));
    }
    let plausible = domain.contains('.')
        && domain
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-');
    if !plausible {
        return Err(format!(
            "domains must be bare registrable names (no scheme, path, port, or wildcard): {raw:?}"
        ));
    }
    Ok(domain)
}

/// Upserts the company's egress policy and mints the governance receipt in
/// the same transaction. `actor` must already be an authenticated principal
/// resolved by the calling surface.
///
/// # Errors
///
/// Fails on invalid domain entries (fail-closed: nothing is stored) or on
/// database errors.
pub async fn configure_policy(
    pool: &PgPool,
    company_id: Uuid,
    conversation_egress_consent: bool,
    allowed_domains: &[String],
    actor: &str,
) -> Result<Uuid, anyhow::Error> {
    let mut tx = pool.begin().await?;
    let receipt_id = configure_policy_tx(
        &mut tx,
        company_id,
        conversation_egress_consent,
        allowed_domains,
        actor,
    )
    .await?;
    tx.commit().await?;
    Ok(receipt_id)
}

pub(crate) async fn configure_policy_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    conversation_egress_consent: bool,
    allowed_domains: &[String],
    actor: &str,
) -> Result<Uuid, anyhow::Error> {
    if actor.trim().is_empty() {
        anyhow::bail!("actor is required");
    }
    if allowed_domains.len() > MAX_ALLOWED_DOMAINS {
        anyhow::bail!("at most {MAX_ALLOWED_DOMAINS} authorized domains");
    }
    let mut normalized = Vec::with_capacity(allowed_domains.len());
    for raw in allowed_domains {
        let domain = normalize_domain(raw).map_err(|e| anyhow::anyhow!(e))?;
        if !normalized.contains(&domain) {
            normalized.push(domain);
        }
    }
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
        "conversation_egress_consent": conversation_egress_consent,
        "allowed_domains": normalized,
    })))
    .fetch_one(&mut **tx)
    .await?;
    sqlx::query(
        r#"INSERT INTO company_web_run_egress_policy
               (company_id, conversation_egress_consent, allowed_domains, updated_by, receipt_id)
           VALUES ($1, $2, $3, $4, $5)
           ON CONFLICT (company_id)
           DO UPDATE SET conversation_egress_consent = EXCLUDED.conversation_egress_consent,
                         allowed_domains = EXCLUDED.allowed_domains,
                         updated_by = EXCLUDED.updated_by,
                         receipt_id = EXCLUDED.receipt_id,
                         updated_at = now()"#,
    )
    .bind(company_id)
    .bind(conversation_egress_consent)
    .bind(&normalized)
    .bind(actor)
    .bind(receipt_id)
    .execute(&mut **tx)
    .await?;
    Ok(receipt_id)
}

/// Server-side enforcement for one already-validated command set.
///
/// `wants_conversation_egress` is the CALLER's intent to populate
/// `SearchRequest.input`; passing consented conversation content also
/// requires [`record_conversation_egress`] before the wire call.
///
/// # Errors
///
/// Returns the typed refusal; the caller surfaces it as a governed outcome.
pub fn enforce(
    policy: &WebRunEgressPolicy,
    commands: &SearchCommands,
    wants_conversation_egress: bool,
) -> Result<(), EgressRefusal> {
    if wants_conversation_egress && !policy.conversation_egress_consent {
        return Err(EgressRefusal::ConversationEgressNotConsented);
    }
    let mut unauthorized: Vec<String> = Vec::new();
    let queries = commands
        .search_query
        .iter()
        .flatten()
        .chain(commands.image_query.iter().flatten());
    for query in queries {
        for raw in query.domains.iter().flatten() {
            let requested = raw.trim().trim_end_matches('.').to_ascii_lowercase();
            if !policy.allowed_domains.contains(&requested) && !unauthorized.contains(&requested) {
                unauthorized.push(requested);
            }
        }
    }
    if unauthorized.is_empty() {
        Ok(())
    } else {
        Err(EgressRefusal::UnauthorizedDomains(unauthorized))
    }
}

/// Audit receipt for one consented conversation egress (§6.1): call after
/// [`enforce`] passes with `wants_conversation_egress` and BEFORE the wire
/// call. Records shape metadata only — never the conversation content.
///
/// # Errors
///
/// Fails on database errors; the caller must not egress without the receipt.
pub async fn record_conversation_egress(
    pool: &PgPool,
    company_id: Uuid,
    actor: &str,
    request_id: &str,
    input_items: usize,
) -> Result<Uuid, sqlx::Error> {
    sqlx::query_scalar(
        r#"INSERT INTO governance_events
             (company_id, actor, action, subject_type, subject_id, payload, severity, origin)
           VALUES ($1, $2, $3, 'web_run_request', $4, $5, 'info', 'external')
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(actor)
    .bind(EGRESS_ACTION)
    .bind(request_id)
    .bind(SqlxJson(json!({
        "schema": POLICY_SCHEMA,
        "input_items": input_items,
        "note": "conversation content redacted upstream; this receipt records shape only",
    })))
    .fetch_one(pool)
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::web_run::SearchQuery;
    use sqlx::PgPool;

    async fn company(pool: &PgPool) -> Uuid {
        sqlx::query_scalar(
            r#"INSERT INTO companies (slug, display_name, hsmii_home, metadata)
               VALUES ($1, 'Egress Co', '/tmp/egress', '{}')
               RETURNING id"#,
        )
        .bind(format!("egress-{}", Uuid::new_v4()))
        .fetch_one(pool)
        .await
        .expect("company")
    }

    fn commands_with_domains(domains: &[&str]) -> SearchCommands {
        SearchCommands {
            search_query: Some(vec![SearchQuery {
                q: "hsm".into(),
                recency: None,
                domains: Some(domains.iter().map(|d| (*d).to_owned()).collect()),
            }]),
            ..SearchCommands::default()
        }
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn absent_policy_fails_closed(pool: PgPool) {
        let company_id = company(&pool).await;
        let policy = load_policy(&pool, company_id).await.unwrap();
        assert_eq!(policy, WebRunEgressPolicy::deny_all());
        assert_eq!(
            enforce(&policy, &SearchCommands::default(), true),
            Err(EgressRefusal::ConversationEgressNotConsented)
        );
        assert_eq!(
            enforce(&policy, &commands_with_domains(&["example.com"]), false),
            Err(EgressRefusal::UnauthorizedDomains(vec![
                "example.com".into()
            ]))
        );
        // No domain filter and no egress intent needs no policy at all.
        assert_eq!(enforce(&policy, &SearchCommands::default(), false), Ok(()));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn configured_policy_enforces_domains_and_receipts_consent(pool: PgPool) {
        let company_id = company(&pool).await;
        let other_company = company(&pool).await;
        let receipt = configure_policy(
            &pool,
            company_id,
            true,
            &["Docs.Example.com.".into(), "example.org".into()],
            "operator",
        )
        .await
        .expect("configure");

        let policy = load_policy(&pool, company_id).await.unwrap();
        assert!(policy.conversation_egress_consent);
        assert_eq!(
            policy.allowed_domains,
            vec!["docs.example.com", "example.org"]
        );

        // The configuration receipt exists and is tenant-bound.
        let (actor, action): (String, String) = sqlx::query_as(
            "SELECT actor, action FROM governance_events WHERE id = $1 AND company_id = $2",
        )
        .bind(receipt)
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("configure receipt");
        assert_eq!(
            (actor.as_str(), action.as_str()),
            ("operator", CONFIGURE_ACTION)
        );

        // Authorized domains pass (case/dot-insensitively); an unauthorized
        // one refuses the whole request and names the offender.
        assert_eq!(
            enforce(
                &policy,
                &commands_with_domains(&["DOCS.EXAMPLE.COM"]),
                false
            ),
            Ok(())
        );
        assert_eq!(
            enforce(
                &policy,
                &commands_with_domains(&["example.org", "evil.example.net"]),
                false
            ),
            Err(EgressRefusal::UnauthorizedDomains(vec![
                "evil.example.net".into()
            ]))
        );

        // Consented conversation egress passes enforce and is receipted.
        assert_eq!(enforce(&policy, &SearchCommands::default(), true), Ok(()));
        let egress_receipt = record_conversation_egress(&pool, company_id, "operator", "req-1", 2)
            .await
            .expect("egress receipt");
        let payload: (SqlxJson<serde_json::Value>,) =
            sqlx::query_as("SELECT payload FROM governance_events WHERE id = $1 AND action = $2")
                .bind(egress_receipt)
                .bind(EGRESS_ACTION)
                .fetch_one(&pool)
                .await
                .expect("egress receipt row");
        assert_eq!(payload.0 .0["input_items"], 2);

        // Tenant isolation: the other company's policy is still deny-all.
        let foreign = load_policy(&pool, other_company).await.unwrap();
        assert_eq!(foreign, WebRunEgressPolicy::deny_all());
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn invalid_domains_are_rejected_without_storing(pool: PgPool) {
        let company_id = company(&pool).await;
        for bad in [
            "https://example.com",
            "example.com/path",
            "no-dot",
            " ",
            "*.example.com",
        ] {
            assert!(
                configure_policy(&pool, company_id, false, &[bad.into()], "operator")
                    .await
                    .is_err(),
                "{bad:?} must be rejected"
            );
        }
        assert_eq!(
            load_policy(&pool, company_id).await.unwrap(),
            WebRunEgressPolicy::deny_all(),
            "nothing was stored"
        );
    }
}
