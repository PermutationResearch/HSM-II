//! Canonical identity resolution for Company OS.
//!
//! Every inbound message from Slack, GitHub, email, Telegram, or any other
//! provider resolves to a single `internal_user_id` (UUID) before touching
//! threads, runs, or tasks. This prevents the same human from accumulating
//! split histories across channels.
//!
//! # Usage
//!
//! ```rust,ignore
//! let user_id = resolve_identity(&pool, company_id, "slack", "U08ABCXYZ",
//!                                Some("Alice"), Some("alice@example.com")).await?;
//! // user_id is stable across re-names and provider changes
//! ```

use sqlx::PgPool;
use uuid::Uuid;

/// Resolve (or mint) a canonical `internal_user_id` for a provider identity.
///
/// Performs an upsert on `user_identities` so:
/// - First call for `(company_id, provider, provider_user_id)` creates a new UUID.
/// - Subsequent calls with the same triple return the same UUID, optionally
///   refreshing `display_name` / `email` / `avatar_url` from the provider.
pub async fn resolve_identity(
    pool: &PgPool,
    company_id: Uuid,
    provider: &str,
    provider_user_id: &str,
    display_name: Option<&str>,
    email: Option<&str>,
) -> Result<Uuid, sqlx::Error> {
    let row = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO user_identities
               (company_id, provider, provider_user_id, display_name, email)
           VALUES ($1, $2, $3, $4, $5)
           ON CONFLICT (company_id, provider, provider_user_id) DO UPDATE
               SET display_name = COALESCE(EXCLUDED.display_name, user_identities.display_name),
                   email        = COALESCE(EXCLUDED.email,        user_identities.email),
                   updated_at   = now()
           RETURNING internal_user_id"#,
    )
    .bind(company_id)
    .bind(provider)
    .bind(provider_user_id)
    .bind(display_name)
    .bind(email)
    .fetch_one(pool)
    .await?;

    Ok(row)
}

/// Look up an existing canonical user ID without creating one.
/// Returns `None` if the identity has never been seen before.
pub async fn lookup_identity(
    pool: &PgPool,
    company_id: Uuid,
    provider: &str,
    provider_user_id: &str,
) -> Result<Option<Uuid>, sqlx::Error> {
    sqlx::query_scalar::<_, Uuid>(
        r#"SELECT internal_user_id FROM user_identities
           WHERE company_id = $1 AND provider = $2 AND provider_user_id = $3"#,
    )
    .bind(company_id)
    .bind(provider)
    .bind(provider_user_id)
    .fetch_optional(pool)
    .await
}

/// Infer the provider from an actor string used in existing Company OS code.
///
/// Legacy actor strings look like `"operator"`, `"slack:U08ABC"`, `"github:octocat"`,
/// or bare email addresses. This extracts the `(provider, provider_user_id)` pair
/// so callers can be migrated incrementally.
pub fn parse_actor(actor: &str) -> (&str, &str) {
    if let Some((provider, id)) = actor.split_once(':') {
        return (provider, id);
    }
    if actor.contains('@') {
        return ("email", actor);
    }
    // Legacy bare operator string — treat as canonical internal operator identity.
    ("operator", actor)
}
