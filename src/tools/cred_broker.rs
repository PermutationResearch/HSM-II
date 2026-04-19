//! Credential Broker — ephemeral, per-agent scoped env vars with TTL expiry.
//!
//! The broker sits between the credential vault and subprocess launchers.  When an
//! agent run starts, the orchestrator:
//!
//! 1. Requests a **grant** from [`CredBroker::issue_grant`] — receives an opaque `grant_id`.
//! 2. Passes the `grant_id` to the subprocess launcher.
//! 3. The launcher calls [`CredBroker::apply_grant_std`] / [`CredBroker::apply_grant_tokio`]
//!    to inject exactly the granted env vars into the child process — nothing else.
//! 4. After the subprocess exits (or the TTL fires), the grant is revoked; the secrets are
//!    no longer reachable through the broker.
//!
//! The broker **extends** [`super::subprocess_env`]'s philosophy: child processes
//! start with an empty env (via `apply_minimal_env_*`) and only the broker-injected
//! vars are added on top, preventing credential leakage to unrelated subprocesses.
//!
//! ## Thread safety
//!
//! `CredBroker` is `Send + Sync` and holds grants behind a `Mutex<HashMap<…>>`.
//! Grants are expired lazily on every call to [`CredBroker::apply_grant_std`] and
//! at `issue_grant` time (purge old entries before inserting).
//!
//! ## Example
//! ```no_run
//! use std::sync::Arc;
//! use std::time::Duration;
//! use hyper_stigmergy::tools::cred_broker::CredBroker;
//!
//! let broker = Arc::new(CredBroker::new());
//! let grant_id = broker.issue_grant(
//!     "agent-42",
//!     vec![("OPENAI_API_KEY".into(), "sk-…".into())],
//!     Duration::from_secs(300),
//! );
//!
//! let mut cmd = std::process::Command::new("my_agent_binary");
//! // First wipe the env (minimal safe baseline), then inject grant vars.
//! hyper_stigmergy::tools::subprocess_env::apply_minimal_env_std(&mut cmd);
//! broker.apply_grant_std(&grant_id, &mut cmd).unwrap();
//! cmd.spawn().unwrap().wait().unwrap();
//! ```

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use uuid::Uuid;

// ─── Types ───────────────────────────────────────────────────────────────────

/// An active credential grant for one agent run.
#[derive(Debug)]
struct Grant {
    agent_id: String,
    /// env-var name → plaintext secret value (held in memory only for the grant lifetime).
    env_vars: HashMap<String, String>,
    issued_at: Instant,
    ttl: Duration,
}

impl Grant {
    fn is_expired(&self) -> bool {
        self.issued_at.elapsed() > self.ttl
    }
}

/// Error returned when a grant is not found or has expired.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BrokerError {
    /// Grant id is unknown or was already revoked.
    NotFound,
    /// Grant existed but its TTL has passed.
    Expired,
}

impl std::fmt::Display for BrokerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BrokerError::NotFound => write!(f, "credential grant not found or already revoked"),
            BrokerError::Expired => write!(f, "credential grant has expired"),
        }
    }
}
impl std::error::Error for BrokerError {}

// ─── CredBroker ──────────────────────────────────────────────────────────────

/// Thread-safe credential broker.
pub struct CredBroker {
    grants: Mutex<HashMap<String, Grant>>,
}

impl CredBroker {
    /// Create a new empty broker.
    pub fn new() -> Self {
        Self {
            grants: Mutex::new(HashMap::new()),
        }
    }

    /// Issue a new grant for `agent_id` with the given env vars and TTL.
    ///
    /// Expired grants are purged before inserting the new one to bound memory usage.
    /// Returns an opaque `grant_id` string; only code that holds this id can apply
    /// the grant.
    pub fn issue_grant(
        &self,
        agent_id: impl Into<String>,
        env_vars: Vec<(String, String)>,
        ttl: Duration,
    ) -> String {
        let mut grants = self.grants.lock().unwrap();
        // Purge stale grants on each issuance (lazy eviction).
        grants.retain(|_, g| !g.is_expired());

        let grant_id = Uuid::new_v4().to_string();
        grants.insert(
            grant_id.clone(),
            Grant {
                agent_id: agent_id.into(),
                env_vars: env_vars.into_iter().collect(),
                issued_at: Instant::now(),
                ttl,
            },
        );
        grant_id
    }

    /// Explicitly revoke a grant before its TTL expires.
    /// Returns `true` if the grant was present and removed.
    pub fn revoke(&self, grant_id: &str) -> bool {
        self.grants.lock().unwrap().remove(grant_id).is_some()
    }

    /// Number of currently live (non-expired) grants.
    pub fn live_grant_count(&self) -> usize {
        self.grants
            .lock()
            .unwrap()
            .values()
            .filter(|g| !g.is_expired())
            .count()
    }

    /// Inject the grant's env vars into a `std::process::Command`.
    ///
    /// Call [`super::subprocess_env::apply_minimal_env_std`] *first* to clear the
    /// inherited env; this adds only the scoped credential vars on top.
    ///
    /// Returns [`BrokerError::Expired`] if the grant's TTL has elapsed.
    /// Returns [`BrokerError::NotFound`] if the grant_id is unknown.
    pub fn apply_grant_std(
        &self,
        grant_id: &str,
        cmd: &mut std::process::Command,
    ) -> Result<(), BrokerError> {
        let grants = self.grants.lock().unwrap();
        let grant = grants.get(grant_id).ok_or(BrokerError::NotFound)?;
        if grant.is_expired() {
            return Err(BrokerError::Expired);
        }
        for (k, v) in &grant.env_vars {
            cmd.env(k, v);
        }
        Ok(())
    }

    /// Tokio variant of [`apply_grant_std`].
    pub fn apply_grant_tokio(
        &self,
        grant_id: &str,
        cmd: &mut tokio::process::Command,
    ) -> Result<(), BrokerError> {
        let grants = self.grants.lock().unwrap();
        let grant = grants.get(grant_id).ok_or(BrokerError::NotFound)?;
        if grant.is_expired() {
            return Err(BrokerError::Expired);
        }
        for (k, v) in &grant.env_vars {
            cmd.env(k, v);
        }
        Ok(())
    }

    /// Return the agent_id associated with a grant (for audit logging).
    pub fn grant_agent_id(&self, grant_id: &str) -> Option<String> {
        let grants = self.grants.lock().unwrap();
        grants.get(grant_id).map(|g| g.agent_id.clone())
    }

    /// Return the env-var names (not values) granted — useful for audit logs.
    pub fn grant_var_names(&self, grant_id: &str) -> Vec<String> {
        let grants = self.grants.lock().unwrap();
        match grants.get(grant_id) {
            Some(g) => g.env_vars.keys().cloned().collect(),
            None => vec![],
        }
    }

    /// Remaining TTL for a grant.  Returns `None` if not found.
    pub fn remaining_ttl(&self, grant_id: &str) -> Option<Duration> {
        let grants = self.grants.lock().unwrap();
        let g = grants.get(grant_id)?;
        let elapsed = g.issued_at.elapsed();
        if elapsed >= g.ttl {
            None // expired
        } else {
            Some(g.ttl - elapsed)
        }
    }

    /// Purge all expired grants manually (otherwise done lazily at `issue_grant`).
    pub fn purge_expired(&self) {
        self.grants.lock().unwrap().retain(|_, g| !g.is_expired());
    }
}

impl Default for CredBroker {
    fn default() -> Self {
        Self::new()
    }
}

// ─── Tests ───────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn issue_and_apply() {
        let broker = CredBroker::new();
        let grant_id = broker.issue_grant(
            "agent-1",
            vec![("MY_KEY".into(), "secret_val".into())],
            Duration::from_secs(60),
        );
        assert_eq!(broker.live_grant_count(), 1);

        let mut cmd = std::process::Command::new("echo");
        super::super::subprocess_env::apply_minimal_env_std(&mut cmd);
        broker.apply_grant_std(&grant_id, &mut cmd).unwrap();
        // Just verifying no error; we can't easily inspect cmd's env without spawning.
        assert_eq!(broker.grant_agent_id(&grant_id).unwrap(), "agent-1");
    }

    #[test]
    fn expired_grant_returns_error() {
        let broker = CredBroker::new();
        let grant_id = broker.issue_grant(
            "agent-2",
            vec![("X".into(), "y".into())],
            Duration::from_nanos(1), // expires immediately
        );
        // Wait a tiny bit to ensure the nanos have elapsed.
        std::thread::sleep(Duration::from_millis(5));
        let mut cmd = std::process::Command::new("echo");
        let result = broker.apply_grant_std(&grant_id, &mut cmd);
        assert_eq!(result, Err(BrokerError::Expired));
    }

    #[test]
    fn revoke_removes_grant() {
        let broker = CredBroker::new();
        let gid = broker.issue_grant("a", vec![("K".into(), "v".into())], Duration::from_secs(60));
        assert!(broker.revoke(&gid));
        let mut cmd = std::process::Command::new("echo");
        assert_eq!(broker.apply_grant_std(&gid, &mut cmd), Err(BrokerError::NotFound));
    }

    #[test]
    fn var_names_audit() {
        let broker = CredBroker::new();
        let gid = broker.issue_grant(
            "audit-test",
            vec![
                ("OPENAI_API_KEY".into(), "sk-…".into()),
                ("DB_PASSWORD".into(), "hunter2".into()),
            ],
            Duration::from_secs(10),
        );
        let mut names = broker.grant_var_names(&gid);
        names.sort();
        assert_eq!(names, vec!["DB_PASSWORD", "OPENAI_API_KEY"]);
    }

    #[test]
    fn purge_expired_cleans_up() {
        let broker = CredBroker::new();
        broker.issue_grant("a", vec![], Duration::from_nanos(1));
        broker.issue_grant("b", vec![], Duration::from_secs(60));
        std::thread::sleep(Duration::from_millis(5));
        broker.purge_expired();
        assert_eq!(broker.live_grant_count(), 1);
    }
}
