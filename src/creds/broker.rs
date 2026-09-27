//! Credential Broker — materializes vault credentials as ephemeral environment
//! variables scoped to a specific agent, with a TTL after which the session
//! is considered expired and the vars should be re-issued.
//!
//! The broker stores sessions in the same SQLite DB as the vault (the
//! `broker_sessions` table created by [`crate::creds::vault`]).  It never
//! stores the plaintext secret in the DB — only the credential names.  When
//! the caller asks to **materialize** a session it decrypts from the vault
//! on demand.
//!
//! ## Usage pattern
//! ```text
//! // 1. Inject: create a session and get back env var assignments.
//! let (session, env_vars) = broker.inject("ceo-agent", &["OPENAI_API_KEY", "SUPABASE_KEY"], 3600)?;
//!
//! // 2. Later: check if still active.
//! let active = broker.list_active()?;
//!
//! // 3. Revoke early if needed.
//! broker.revoke(&session.id)?;
//! ```

use std::collections::HashMap;

use anyhow::{bail, Context, Result};
use chrono::{DateTime, Duration, Utc};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::vault::Vault;

// ---------------------------------------------------------------------------
// Public types
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BrokerSession {
    pub id: String,
    pub agent_id: String,
    /// Credential names that were injected (not the values).
    pub cred_names: Vec<String>,
    pub expires_at: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
    pub revoked: bool,
}

impl BrokerSession {
    pub fn is_active(&self) -> bool {
        !self.revoked && self.expires_at > Utc::now()
    }

    pub fn ttl_remaining_secs(&self) -> i64 {
        let diff = self.expires_at - Utc::now();
        diff.num_seconds().max(0)
    }
}

// ---------------------------------------------------------------------------
// Broker
// ---------------------------------------------------------------------------

pub struct Broker<'v> {
    vault: &'v Vault,
}

impl<'v> Broker<'v> {
    pub fn new(vault: &'v Vault) -> Self {
        Self { vault }
    }

    /// Create a broker session for `agent_id` with the listed credential names.
    ///
    /// Returns `(session_metadata, env_vars_map)` where `env_vars_map` maps
    /// the uppercase credential name to its decrypted value.  The caller is
    /// responsible for passing these to the agent process.
    pub fn inject(
        &self,
        agent_id: &str,
        cred_names: &[&str],
        ttl_secs: u64,
    ) -> Result<(BrokerSession, HashMap<String, String>)> {
        // Purge stale sessions first.
        self.expire_stale()?;

        // Decrypt all requested credentials up-front so we fail fast if any
        // are missing or can't be decrypted.
        let mut env_vars: HashMap<String, String> = HashMap::new();
        for name in cred_names {
            let value = self
                .vault
                .get(name)
                .with_context(|| format!("broker: credential '{name}' not found in vault"))?;
            // Env var name: uppercase the credential name, replacing non-alnum with `_`.
            let var_name = to_env_var_name(name);
            if let Some(_prev) = env_vars.insert(var_name.clone(), value) {
                bail!(
                    "broker: credential '{name}' maps to env var '{var_name}', which \
                     collides with another requested credential name that already \
                     claimed it — refusing to silently overwrite one secret with another"
                );
            }
        }

        let id = Uuid::new_v4().to_string();
        let now = Utc::now();
        let expires_at = now + Duration::seconds(ttl_secs as i64);
        let cred_names_json = serde_json::to_string(cred_names)?;

        self.vault.conn().execute(
            "INSERT INTO broker_sessions (id, agent_id, cred_names, expires_at, created_at, revoked)
             VALUES (?1, ?2, ?3, ?4, ?5, 0)",
            params![
                id,
                agent_id,
                cred_names_json,
                expires_at.to_rfc3339(),
                now.to_rfc3339(),
            ],
        )?;

        let session = BrokerSession {
            id,
            agent_id: agent_id.to_string(),
            cred_names: cred_names.iter().map(|s| s.to_string()).collect(),
            expires_at,
            created_at: now,
            revoked: false,
        };

        Ok((session, env_vars))
    }

    /// Re-materialise env vars for an existing **active** session.
    /// Useful when the agent needs a fresh copy without re-deriving TTL.
    pub fn materialize(&self, session_id: &str) -> Result<HashMap<String, String>> {
        let session = self.get_session(session_id)?;
        if !session.is_active() {
            bail!(
                "broker session '{}' is {} — cannot materialise",
                session_id,
                if session.revoked {
                    "revoked"
                } else {
                    "expired"
                }
            );
        }
        let mut env_vars = HashMap::new();
        for name in &session.cred_names {
            let value = self.vault.get(name)?;
            env_vars.insert(to_env_var_name(name), value);
        }
        Ok(env_vars)
    }

    /// All sessions that are not revoked and not expired.
    pub fn list_active(&self) -> Result<Vec<BrokerSession>> {
        let now = Utc::now().to_rfc3339();
        let mut stmt = self.vault.conn().prepare(
            "SELECT id, agent_id, cred_names, expires_at, created_at, revoked
             FROM broker_sessions
             WHERE revoked = 0 AND expires_at > ?1
             ORDER BY created_at DESC",
        )?;
        let rows: Vec<SessionRow> = stmt
            .query_map(params![now], session_from_row)?
            .collect::<rusqlite::Result<_>>()?;
        rows_to_sessions(rows)
    }

    /// All sessions (active, expired, and revoked).
    pub fn list_all(&self) -> Result<Vec<BrokerSession>> {
        let mut stmt = self.vault.conn().prepare(
            "SELECT id, agent_id, cred_names, expires_at, created_at, revoked
             FROM broker_sessions
             ORDER BY created_at DESC",
        )?;
        let rows: Vec<SessionRow> = stmt
            .query_map([], session_from_row)?
            .collect::<rusqlite::Result<_>>()?;
        rows_to_sessions(rows)
    }

    /// Revoke a session before its TTL expires.
    pub fn revoke(&self, session_id: &str) -> Result<()> {
        let n = self.vault.conn().execute(
            "UPDATE broker_sessions SET revoked = 1 WHERE id = ?1",
            params![session_id],
        )?;
        if n == 0 {
            bail!("broker session '{session_id}' not found");
        }
        Ok(())
    }

    /// Delete all sessions past their TTL.  Returns the count deleted.
    pub fn expire_stale(&self) -> Result<usize> {
        let now = Utc::now().to_rfc3339();
        let n = self.vault.conn().execute(
            "DELETE FROM broker_sessions WHERE expires_at <= ?1 AND revoked = 0",
            params![now],
        )?;
        Ok(n)
    }

    // -----------------------------------------------------------------------
    // Helpers
    // -----------------------------------------------------------------------

    fn get_session(&self, id: &str) -> Result<BrokerSession> {
        let mut stmt = self.vault.conn().prepare(
            "SELECT id, agent_id, cred_names, expires_at, created_at, revoked
             FROM broker_sessions WHERE id = ?1",
        )?;
        let rows: Vec<SessionRow> = stmt
            .query_map(params![id], session_from_row)?
            .collect::<rusqlite::Result<_>>()?;
        let sessions = rows_to_sessions(rows)?;
        sessions
            .into_iter()
            .next()
            .ok_or_else(|| anyhow::anyhow!("broker session '{id}' not found"))
    }
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// `my-supabase-key` → `MY_SUPABASE_KEY`
fn to_env_var_name(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_alphanumeric() {
                c.to_uppercase().next().unwrap()
            } else {
                '_'
            }
        })
        .collect()
}

type SessionRow = (String, String, String, String, String, i64);

fn session_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<SessionRow> {
    Ok((
        row.get(0)?,
        row.get(1)?,
        row.get(2)?,
        row.get(3)?,
        row.get(4)?,
        row.get(5)?,
    ))
}

fn rows_to_sessions(rows: Vec<SessionRow>) -> Result<Vec<BrokerSession>> {
    let mut out = Vec::new();
    for (id, agent_id, cred_names_json, expires_at, created_at, revoked) in rows {
        let cred_names: Vec<String> = serde_json::from_str(&cred_names_json).unwrap_or_default();
        // expires_at/created_at drive session TTL/expiry decisions — a corrupt
        // timestamp must surface as an error, not silently become "now".
        let expires_at = DateTime::parse_from_rfc3339(&expires_at)
            .map(|d| d.with_timezone(&Utc))
            .with_context(|| {
                format!("broker: corrupt expires_at '{expires_at}' for session '{id}'")
            })?;
        let created_at = DateTime::parse_from_rfc3339(&created_at)
            .map(|d| d.with_timezone(&Utc))
            .with_context(|| {
                format!("broker: corrupt created_at '{created_at}' for session '{id}'")
            })?;
        out.push(BrokerSession {
            id,
            agent_id,
            cred_names,
            expires_at,
            created_at,
            revoked: revoked != 0,
        });
    }
    Ok(out)
}
