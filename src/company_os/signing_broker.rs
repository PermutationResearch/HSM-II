//! Signing broker for agent-authored events (bead
//! `hsm-collab-layer-trustworthy-core-eoqe.1`, item 1).
//!
//! Callers get an *operation*, never key material — the same shape
//! `credential_service` uses for OAuth secrets, for the same reason. There is
//! no accessor on this type that returns a `SigningKey`, and adding one would
//! defeat the module.
//!
//! # Why keys are per-run and short-lived
//!
//! This follows the SPIFFE/SPIRE workload-identity model: a workload never
//! holds a long-lived credential, it holds a short-TTL one bound to its current
//! execution. That reframes exfiltration from "can the agent read its key" —
//! which is unanswerable once an agent runs arbitrary code — to "how long is a
//! stolen key useful", which is a number you control. Runs and attempts are
//! already first-class here, so the binding costs nothing structurally.
//!
//! The registry (`event_signatures`) records validity at *record* time, so a
//! key expiring never invalidates the events it already covered.
//!
//! # Scope
//!
//! This is the decision and custody layer only: no transport, no HTTP route.
//! Exposing signing to out-of-process agents needs an admission story of its
//! own — a signing endpoint reachable by anything that can open a socket is
//! precisely the side door `acp_session` was written to prevent — so that is
//! deliberately left to the caller that owns run identity.

use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use chrono::{DateTime, Duration, Utc};
use ed25519_dalek::{Signer, SigningKey};
use rand::RngCore;
use serde_json::Value;
use sqlx::PgPool;
use std::collections::HashMap;
use std::sync::Mutex;
use uuid::Uuid;

use super::event_signatures::{
    key_id_for, payload_digest, register_signing_key, revoke_signing_key, signing_payload,
    SignatureError,
};

#[derive(Debug)]
pub enum BrokerError {
    Db(sqlx::Error),
    Registry(SignatureError),
    /// No key issued for this run, or it was already retired.
    UnknownRun,
    /// The run's key belongs to a different company. Refused rather than
    /// signed, so a run id alone can never reach across tenants.
    TenantMismatch,
    /// The key's validity window has closed. Refused rather than producing a
    /// signature that could never verify.
    Expired,
    /// The in-memory key table was poisoned by a panic in another thread.
    Unavailable,
}

impl std::fmt::Display for BrokerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Db(e) => write!(f, "signing broker db: {e}"),
            Self::Registry(e) => write!(f, "signing broker registry: {e}"),
            Self::UnknownRun => write!(f, "no signing key issued for this run"),
            Self::TenantMismatch => write!(f, "run key belongs to a different company"),
            Self::Expired => write!(f, "run signing key has expired"),
            Self::Unavailable => write!(f, "signing broker key table unavailable"),
        }
    }
}
impl std::error::Error for BrokerError {}
impl From<sqlx::Error> for BrokerError {
    fn from(e: sqlx::Error) -> Self {
        Self::Db(e)
    }
}
impl From<SignatureError> for BrokerError {
    fn from(e: SignatureError) -> Self {
        Self::Registry(e)
    }
}

/// Private key material plus the binding that makes it usable. Never exposed.
///
/// `ed25519_dalek::SigningKey` is built with the `zeroize` feature in this
/// tree, so dropping this clears the secret.
struct RunKey {
    signing: SigningKey,
    key_id: String,
    company_id: Uuid,
    expires_at: DateTime<Utc>,
}

/// Holds run-scoped private keys and signs on their behalf.
#[derive(Default)]
pub struct SigningBroker {
    keys: Mutex<HashMap<Uuid, RunKey>>,
}

/// What a caller learns when a run key is issued. Note the absence of anything
/// secret: the private half stays inside the broker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IssuedRunKey {
    pub key_id: String,
    pub expires_at: DateTime<Utc>,
}

impl SigningBroker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Mint a fresh keypair for a run, register the public half, and retain
    /// the private half in memory.
    ///
    /// The caller must already be admitted — this performs no authorization.
    pub async fn issue_run_key(
        &self,
        pool: &PgPool,
        company_id: Uuid,
        run_id: Uuid,
        principal: &str,
        principal_kind: &str,
        principal_id: Option<Uuid>,
        ttl: Duration,
        issued_by: &str,
    ) -> Result<IssuedRunKey, BrokerError> {
        // dalek's `rand_core` feature is off in this tree, so seed directly.
        // An Ed25519 secret is 32 uniform random bytes, which is exactly what
        // `from_bytes` expects.
        let mut secret = [0u8; 32];
        rand::rngs::OsRng.fill_bytes(&mut secret);
        let signing = SigningKey::from_bytes(&secret);
        // The buffer is redundant once the key owns a copy.
        secret.fill(0);

        let public_key_base64 = BASE64.encode(signing.verifying_key().to_bytes());
        let expires_at = Utc::now() + ttl;

        // Register before retaining: if the registry refuses, the broker must
        // not be left holding a key nothing can verify against.
        let (_, key_id) = register_signing_key(
            pool,
            company_id,
            principal,
            principal_kind,
            principal_id,
            &public_key_base64,
            issued_by,
            Some(expires_at),
            None,
        )
        .await?;
        debug_assert_eq!(key_id, key_id_for(&public_key_base64));

        let mut keys = self.keys.lock().map_err(|_| BrokerError::Unavailable)?;
        keys.insert(
            run_id,
            RunKey {
                signing,
                key_id: key_id.clone(),
                company_id,
                expires_at,
            },
        );

        Ok(IssuedRunKey { key_id, expires_at })
    }

    /// Sign a payload as the run's principal.
    pub fn sign_for_run(
        &self,
        run_id: Uuid,
        company_id: Uuid,
        domain: &[u8],
        payload: &Value,
    ) -> Result<(String, String), BrokerError> {
        self.sign_for_run_at(run_id, company_id, domain, payload, Utc::now())
    }

    /// Expiry-check seam. `now` exists so the window is testable without
    /// sleeping; production callers use [`Self::sign_for_run`].
    fn sign_for_run_at(
        &self,
        run_id: Uuid,
        company_id: Uuid,
        domain: &[u8],
        payload: &Value,
        now: DateTime<Utc>,
    ) -> Result<(String, String), BrokerError> {
        let keys = self.keys.lock().map_err(|_| BrokerError::Unavailable)?;
        let key = keys.get(&run_id).ok_or(BrokerError::UnknownRun)?;

        // Checked before signing, not after: a run id must never be usable to
        // sign into a company the key was not issued for.
        if key.company_id != company_id {
            return Err(BrokerError::TenantMismatch);
        }
        if now >= key.expires_at {
            return Err(BrokerError::Expired);
        }

        let digest = payload_digest(payload);
        let signature = key
            .signing
            .sign(&signing_payload(domain, company_id, &digest));
        Ok((key.key_id.clone(), BASE64.encode(signature.to_bytes())))
    }

    /// Retire a run's key: revoke it in the registry and drop the private half.
    ///
    /// `compromised` repudiates the key's past signatures too, so it is for
    /// suspected exfiltration — not for ordinary end-of-run cleanup.
    pub async fn retire_run_key(
        &self,
        pool: &PgPool,
        company_id: Uuid,
        run_id: Uuid,
        retired_by: &str,
        reason: &str,
        compromised: bool,
    ) -> Result<bool, BrokerError> {
        let key_id = {
            let mut keys = self.keys.lock().map_err(|_| BrokerError::Unavailable)?;
            // Removed here, so the secret is dropped even if the registry
            // update below fails. A key the broker can still sign with after a
            // failed revocation is the worse outcome.
            match keys.remove(&run_id) {
                Some(key) => key.key_id,
                None => return Err(BrokerError::UnknownRun),
            }
        };

        Ok(revoke_signing_key(pool, company_id, &key_id, retired_by, reason, compromised).await?)
    }

    /// Drop keys whose window has closed. They cannot sign anyway; this just
    /// stops the table growing for the lifetime of the process.
    pub fn sweep_expired(&self, now: DateTime<Utc>) -> usize {
        let Ok(mut keys) = self.keys.lock() else {
            return 0;
        };
        let before = keys.len();
        keys.retain(|_, key| now < key.expires_at);
        before - keys.len()
    }

    /// Number of retained keys. For tests and operational visibility — it
    /// reveals a count, never material.
    pub fn retained_keys(&self) -> usize {
        self.keys.lock().map(|keys| keys.len()).unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::company_os::event_signatures::{
        verify_signed_event, SignedEnvelope, DOMAIN_CHANNEL_MESSAGE, DOMAIN_TASK_DECISION,
    };
    use serde_json::json;

    async fn seed_company(pool: &PgPool, slug: &str) -> Uuid {
        sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id",
        )
        .bind(slug)
        .fetch_one(pool)
        .await
        .expect("seed company")
    }

    async fn issue(
        broker: &SigningBroker,
        pool: &PgPool,
        company: Uuid,
        run: Uuid,
    ) -> IssuedRunKey {
        broker
            .issue_run_key(
                pool,
                company,
                run,
                "agent-a",
                "company_agent",
                None,
                Duration::minutes(10),
                "test",
            )
            .await
            .expect("issue run key")
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn a_brokered_signature_verifies_against_the_registry(pool: PgPool) {
        // The property the whole module exists for: what the broker produces
        // is verifiable by an independent reader with no access to the broker.
        let company = seed_company(&pool, "broker-roundtrip").await;
        let broker = SigningBroker::new();
        let run = Uuid::new_v4();
        issue(&broker, &pool, company, run).await;

        let payload = json!({"event": "step_complete", "step": 3});
        let (key_id, signature) = broker
            .sign_for_run(run, company, DOMAIN_CHANNEL_MESSAGE, &payload)
            .expect("sign");

        let signer = verify_signed_event(
            &pool,
            company,
            DOMAIN_CHANNEL_MESSAGE,
            &payload,
            SignedEnvelope {
                key_id: &key_id,
                signature_base64: &signature,
                recorded_at: Utc::now(),
            },
        )
        .await
        .expect("a brokered signature verifies");
        assert_eq!(signer.principal, "agent-a");
        assert_eq!(signer.principal_kind, "company_agent");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn each_run_gets_a_distinct_key(pool: PgPool) {
        let company = seed_company(&pool, "broker-distinct").await;
        let broker = SigningBroker::new();
        let first = issue(&broker, &pool, company, Uuid::new_v4()).await;
        let second = issue(&broker, &pool, company, Uuid::new_v4()).await;
        assert_ne!(
            first.key_id, second.key_id,
            "per-run keys must not be shared, or revoking one run silences another"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn a_run_id_cannot_sign_into_another_company(pool: PgPool) {
        let company = seed_company(&pool, "broker-tenant-a").await;
        let other = seed_company(&pool, "broker-tenant-b").await;
        let broker = SigningBroker::new();
        let run = Uuid::new_v4();
        issue(&broker, &pool, company, run).await;

        let err = broker
            .sign_for_run(run, other, DOMAIN_TASK_DECISION, &json!({"x": 1}))
            .expect_err("cross-tenant signing must be refused");
        assert!(matches!(err, BrokerError::TenantMismatch), "got {err}");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn an_unissued_or_retired_run_cannot_sign(pool: PgPool) {
        let company = seed_company(&pool, "broker-retire").await;
        let broker = SigningBroker::new();
        let run = Uuid::new_v4();

        let err = broker
            .sign_for_run(run, company, DOMAIN_TASK_DECISION, &json!({"x": 1}))
            .expect_err("an unissued run has no key");
        assert!(matches!(err, BrokerError::UnknownRun), "got {err}");

        issue(&broker, &pool, company, run).await;
        assert_eq!(broker.retained_keys(), 1);

        assert!(broker
            .retire_run_key(&pool, company, run, "test", "run finished", false)
            .await
            .expect("retire"));
        assert_eq!(broker.retained_keys(), 0, "the secret must not be retained");

        let err = broker
            .sign_for_run(run, company, DOMAIN_TASK_DECISION, &json!({"x": 1}))
            .expect_err("a retired run cannot sign");
        assert!(matches!(err, BrokerError::UnknownRun), "got {err}");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn signatures_made_before_retirement_still_verify(pool: PgPool) {
        // Ordinary end-of-run retirement is not a repudiation. The work an
        // agent signed during its run must remain attributable afterwards.
        let company = seed_company(&pool, "broker-retire-history").await;
        let broker = SigningBroker::new();
        let run = Uuid::new_v4();
        issue(&broker, &pool, company, run).await;

        let payload = json!({"event": "step_complete"});
        let (key_id, signature) = broker
            .sign_for_run(run, company, DOMAIN_CHANNEL_MESSAGE, &payload)
            .expect("sign");
        let recorded_at = sqlx::query_scalar::<_, DateTime<Utc>>(
            "SELECT not_before FROM company_signing_keys WHERE company_id=$1 AND key_id=$2",
        )
        .bind(company)
        .bind(&key_id)
        .fetch_one(&pool)
        .await
        .expect("read validity start");

        broker
            .retire_run_key(&pool, company, run, "test", "run finished", false)
            .await
            .expect("retire");

        verify_signed_event(
            &pool,
            company,
            DOMAIN_CHANNEL_MESSAGE,
            &payload,
            SignedEnvelope {
                key_id: &key_id,
                signature_base64: &signature,
                recorded_at,
            },
        )
        .await
        .expect("retirement must not repudiate the run's own work");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn an_expired_key_refuses_to_sign(pool: PgPool) {
        // Refusing beats emitting a signature that verification would reject:
        // the failure surfaces at the signer, where the context is.
        let company = seed_company(&pool, "broker-expiry").await;
        let broker = SigningBroker::new();
        let run = Uuid::new_v4();
        let issued = issue(&broker, &pool, company, run).await;

        broker
            .sign_for_run_at(
                run,
                company,
                DOMAIN_TASK_DECISION,
                &json!({"x": 1}),
                issued.expires_at - Duration::seconds(1),
            )
            .expect("in-window signing works");

        let err = broker
            .sign_for_run_at(
                run,
                company,
                DOMAIN_TASK_DECISION,
                &json!({"x": 1}),
                issued.expires_at,
            )
            .expect_err("signing at the expiry instant must be refused");
        assert!(matches!(err, BrokerError::Expired), "got {err}");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn sweeping_drops_only_closed_windows(pool: PgPool) {
        let company = seed_company(&pool, "broker-sweep").await;
        let broker = SigningBroker::new();
        let live = Uuid::new_v4();
        let issued = issue(&broker, &pool, company, live).await;
        assert_eq!(broker.retained_keys(), 1);

        assert_eq!(
            broker.sweep_expired(issued.expires_at - Duration::minutes(1)),
            0
        );
        assert_eq!(broker.retained_keys(), 1, "a live key must survive a sweep");

        assert_eq!(
            broker.sweep_expired(issued.expires_at + Duration::seconds(1)),
            1
        );
        assert_eq!(broker.retained_keys(), 0);
    }
}
