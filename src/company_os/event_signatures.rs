//! Per-actor attributable signatures over ledger events (bead
//! `hsm-collab-layer-trustworthy-core-eoqe.1`).
//!
//! `dialogue_store` already hash-chains its frames, which makes tampering
//! *detectable*. It does not make authorship *provable*: nobody reading the
//! ledger can tell which actor produced a given entry without trusting the
//! process that wrote it. This module supplies the missing half — a
//! company-scoped registry of Ed25519 public keys bound to principals, and
//! verification that answers "which principal authored this, and was their key
//! valid when it was recorded".
//!
//! # What this module deliberately does not do
//!
//! It performs no authorization. Registering a key is a governed mutation and
//! the caller must already be admitted — this module is the decision layer
//! only, in the same spirit as `acp_session`. It also never signs: private key
//! custody belongs to the broker (agents) or the browser (humans), never to a
//! module that anything in-process can call.
//!
//! # Two properties worth stating explicitly
//!
//! **Validity is judged at record time, not verify time.** Short-lived
//! per-run keys are the intended model, so evaluating validity at verify time
//! would make the archive progressively unverifiable as keys expire — every
//! historical signature would eventually read as invalid. `recorded_at` is
//! therefore the moment the ledger observed the event.
//!
//! **`recorded_at` must be server-observed.** If a signer supplied it, a
//! stolen key could be used after revocation while claiming a timestamp from
//! before it. Pass the ledger's own `created_at`, never a client-provided
//! value.
//!
//! Per-entry signatures answer authorship and nothing more. They cannot detect
//! a ledger that drops entries wholesale — that is what a signed checkpoint
//! over the hash chain is for, and it composes above this module rather than
//! inside it.

use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use chrono::{DateTime, Utc};
use ed25519_dalek::{Signature, Verifier, VerifyingKey};
use openssl::{
    hash::MessageDigest,
    nid::Nid,
    pkey::{Id as PKeyId, PKey},
    sign::Verifier as OpenSslVerifier,
};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

/// Domain separation prefixes. A signature produced for one event class must
/// never verify as another, so each class gets its own prefix and the prefix
/// is versioned. Matches the `APPROVAL_DOMAIN` convention in
/// `personal::md_hygiene::proposal`.
pub const DOMAIN_HITL_OVERRIDE: &[u8] = b"hsm.company_os.hitl_override.v1\0";
pub const DOMAIN_CHANNEL_MESSAGE: &[u8] = b"hsm.company_os.channel_message.v1\0";
pub const DOMAIN_TASK_DECISION: &[u8] = b"hsm.company_os.task_decision.v1\0";
pub const DOMAIN_LEDGER_CHECKPOINT: &[u8] = b"hsm.company_os.ledger_checkpoint.v1\0";

#[derive(Debug)]
pub enum SignatureError {
    Db(sqlx::Error),
    /// No key with this id in this company. Also the answer when a key exists
    /// under a different tenant — never widen this lookup.
    UnknownKey,
    /// The key was marked compromised, which repudiates its past signatures.
    Repudiated,
    /// The event predates the key.
    NotYetValid,
    /// The key had expired when the event was recorded.
    Expired,
    /// The key had already been revoked when the event was recorded.
    RevokedBeforeRecord,
    /// Malformed key or signature material in the registry or the envelope.
    Malformed(String),
    /// The signature does not verify over this payload.
    BadSignature,
    /// The key belongs to a different verification protocol, such as WebAuthn.
    WrongVerificationScheme(String),
}

impl std::fmt::Display for SignatureError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Db(e) => write!(f, "event signature db: {e}"),
            Self::UnknownKey => write!(f, "unknown signing key for this company"),
            Self::Repudiated => write!(f, "signing key is marked compromised"),
            Self::NotYetValid => write!(f, "event predates the signing key"),
            Self::Expired => write!(f, "signing key had expired when the event was recorded"),
            Self::RevokedBeforeRecord => {
                write!(f, "signing key was revoked before the event was recorded")
            }
            Self::Malformed(what) => write!(f, "malformed signature material: {what}"),
            Self::BadSignature => write!(f, "signature does not verify over this payload"),
            Self::WrongVerificationScheme(scheme) => {
                write!(f, "signing key requires the {scheme} verification protocol")
            }
        }
    }
}
impl std::error::Error for SignatureError {}
impl From<sqlx::Error> for SignatureError {
    fn from(e: sqlx::Error) -> Self {
        Self::Db(e)
    }
}

/// The principal a verified signature actually belongs to.
///
/// Always read attribution from here, never from a label inside the payload —
/// `extension_trust` states the same rule: a matching signer label alone never
/// establishes authenticity.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VerifiedSigner {
    pub key_id: String,
    pub principal: String,
    pub principal_kind: String,
    pub principal_id: Option<Uuid>,
}

/// Transport fields accompanying a signed event. These are deliberately not
/// part of the signed payload: `key_id` selects which key to check, and
/// substituting a different one simply fails verification.
#[derive(Clone, Copy, Debug)]
pub struct SignedEnvelope<'a> {
    pub key_id: &'a str,
    pub signature_base64: &'a str,
    /// The moment the ledger recorded the event. MUST be server-observed.
    pub recorded_at: DateTime<Utc>,
}

/// Canonical JSON bytes: object keys sorted recursively so that insertion
/// order never changes the digest. Arrays keep their order, which is data.
///
/// Unlike `extension_trust::canonical_manifest_bytes` this strips nothing —
/// payloads here are built explicitly for signing rather than being documents
/// that carry their own signature field.
pub fn canonical_json_bytes(value: &Value) -> Vec<u8> {
    fn canonicalize(value: &Value) -> Value {
        match value {
            Value::Object(map) => {
                let mut entries: Vec<(&String, &Value)> = map.iter().collect();
                entries.sort_by(|a, b| a.0.cmp(b.0));
                let mut sorted = Map::new();
                for (k, v) in entries {
                    sorted.insert(k.clone(), canonicalize(v));
                }
                Value::Object(sorted)
            }
            Value::Array(items) => Value::Array(items.iter().map(canonicalize).collect()),
            other => other.clone(),
        }
    }
    serde_json::to_vec(&canonicalize(value)).expect("canonical json serializes")
}

/// Hex SHA-256 over the canonical payload bytes.
pub fn payload_digest(payload: &Value) -> String {
    format!("{:x}", Sha256::digest(canonical_json_bytes(payload)))
}

/// The exact bytes a signer covers.
///
/// `company_id` is bound in structurally rather than trusted from the payload,
/// so a signature captured in one tenant cannot be replayed into another even
/// if the payload JSON is identical.
pub fn signing_payload(domain: &[u8], company_id: Uuid, payload_digest: &str) -> Vec<u8> {
    let mut bytes = domain.to_vec();
    bytes.extend_from_slice(company_id.as_bytes());
    bytes.push(0);
    bytes.extend_from_slice(payload_digest.as_bytes());
    bytes
}

/// A key's identity is derived from the key itself, never assigned, so the
/// same public key cannot be registered under two different identities.
pub fn key_id_for(public_key_base64: &str) -> String {
    let digest = Sha256::digest(public_key_base64.as_bytes());
    format!("k_{}", &format!("{digest:x}")[..32])
}

fn decode_verifying_key(public_key_base64: &str) -> Result<VerifyingKey, SignatureError> {
    let bytes: [u8; 32] = BASE64
        .decode(public_key_base64)
        .map_err(|_| SignatureError::Malformed("public key is not base64".into()))?
        .try_into()
        .map_err(|_| SignatureError::Malformed("public key is not 32 bytes".into()))?;
    VerifyingKey::from_bytes(&bytes)
        .map_err(|_| SignatureError::Malformed("public key is not a valid Ed25519 point".into()))
}

fn decode_signature(signature_base64: &str) -> Result<Signature, SignatureError> {
    let bytes: [u8; 64] = BASE64
        .decode(signature_base64.trim())
        .map_err(|_| SignatureError::Malformed("signature is not base64".into()))?
        .try_into()
        .map_err(|_| SignatureError::Malformed("signature is not 64 bytes".into()))?;
    Ok(Signature::from_bytes(&bytes))
}

fn verify_es256_signature(
    public_key_base64: &str,
    message: &[u8],
    signature_base64: &str,
) -> Result<(), SignatureError> {
    let public_key = BASE64
        .decode(public_key_base64.trim())
        .map_err(|_| SignatureError::Malformed("ES256 public key is not base64".into()))?;
    let signature = BASE64
        .decode(signature_base64.trim())
        .map_err(|_| SignatureError::Malformed("ES256 signature is not base64".into()))?;
    let key = PKey::public_key_from_der(&public_key)
        .map_err(|_| SignatureError::Malformed("ES256 public key is not DER".into()))?;
    let mut verifier = OpenSslVerifier::new(MessageDigest::sha256(), &key)
        .map_err(|error| SignatureError::Malformed(format!("ES256 verifier: {error}")))?;
    verifier
        .update(message)
        .map_err(|error| SignatureError::Malformed(format!("ES256 verifier update: {error}")))?;
    let valid = verifier
        .verify(&signature)
        .map_err(|error| SignatureError::Malformed(format!("ES256 verification: {error}")))?;
    if valid {
        Ok(())
    } else {
        Err(SignatureError::BadSignature)
    }
}

/// Register a public key for a principal.
///
/// The caller must already be admitted — this performs no authorization.
/// `expires_at` should be short for agent keys; the intended model is a
/// per-run key rather than a long-lived one per agent.
#[allow(clippy::too_many_arguments)]
pub async fn register_signing_key(
    pool: &PgPool,
    company_id: Uuid,
    principal: &str,
    principal_kind: &str,
    principal_id: Option<Uuid>,
    public_key_base64: &str,
    created_by: &str,
    expires_at: Option<DateTime<Utc>>,
    rotated_from: Option<Uuid>,
) -> Result<(Uuid, String), SignatureError> {
    let mut tx = pool.begin().await.map_err(SignatureError::Db)?;
    let result = register_signing_key_tx(
        &mut tx,
        company_id,
        principal,
        principal_kind,
        principal_id,
        public_key_base64,
        created_by,
        expires_at,
        rotated_from,
    )
    .await;
    match result {
        Ok(value) => {
            tx.commit().await.map_err(SignatureError::Db)?;
            Ok(value)
        }
        Err(error) => {
            let _ = tx.rollback().await;
            Err(error)
        }
    }
}

/// Transaction-owned key registration for governed handlers. The caller owns
/// the transaction so authority, registry mutation, and its receipt can commit
/// or roll back together.
#[allow(clippy::too_many_arguments)]
pub async fn register_signing_key_tx(
    conn: &mut PgConnection,
    company_id: Uuid,
    principal: &str,
    principal_kind: &str,
    principal_id: Option<Uuid>,
    public_key_base64: &str,
    created_by: &str,
    expires_at: Option<DateTime<Utc>>,
    rotated_from: Option<Uuid>,
) -> Result<(Uuid, String), SignatureError> {
    // Reject material the registry could never verify against, at the door
    // rather than at first use.
    decode_verifying_key(public_key_base64)?;
    let key_id = key_id_for(public_key_base64);

    register_signing_key_with_algorithm_tx(
        conn,
        company_id,
        principal,
        principal_kind,
        principal_id,
        "ed25519",
        public_key_base64,
        created_by,
        expires_at,
        rotated_from,
        "detached",
        key_id,
    )
    .await
}

/// Register an ES256 public key in the shared attribution registry.
///
/// WebAuthn credentials keep their serialized authenticator state in a
/// separate mutable table because counters and backup flags can change after
/// authentication. The registry stores only the public DER snapshot needed
/// for WebAuthn attribution and independent historical verification.
#[allow(clippy::too_many_arguments)]
pub async fn register_webauthn_signing_key_tx(
    conn: &mut PgConnection,
    company_id: Uuid,
    principal: &str,
    principal_kind: &str,
    principal_id: Option<Uuid>,
    public_key_der_base64: &str,
    created_by: &str,
    expires_at: Option<DateTime<Utc>>,
    rotated_from: Option<Uuid>,
) -> Result<(Uuid, String), SignatureError> {
    let der = BASE64
        .decode(public_key_der_base64.trim())
        .map_err(|_| SignatureError::Malformed("ES256 public key is not base64".into()))?;
    let pkey = PKey::public_key_from_der(&der)
        .map_err(|_| SignatureError::Malformed("ES256 public key is not DER".into()))?;
    if pkey.id() != PKeyId::EC {
        return Err(SignatureError::Malformed(
            "ES256 public key is not an EC key".into(),
        ));
    }
    let ec_key = pkey
        .ec_key()
        .map_err(|_| SignatureError::Malformed("ES256 public key is not an EC key".into()))?;
    if ec_key.group().curve_name() != Some(Nid::X9_62_PRIME256V1) {
        return Err(SignatureError::Malformed(
            "ES256 public key is not on the P-256 curve".into(),
        ));
    }
    let key_id = key_id_for(public_key_der_base64.trim());
    register_signing_key_with_algorithm_tx(
        conn,
        company_id,
        principal,
        principal_kind,
        principal_id,
        "es256",
        public_key_der_base64.trim(),
        created_by,
        expires_at,
        rotated_from,
        "webauthn",
        key_id,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn register_signing_key_with_algorithm_tx(
    conn: &mut PgConnection,
    company_id: Uuid,
    principal: &str,
    principal_kind: &str,
    principal_id: Option<Uuid>,
    algorithm: &str,
    public_key_base64: &str,
    created_by: &str,
    expires_at: Option<DateTime<Utc>>,
    rotated_from: Option<Uuid>,
    verification_scheme: &str,
    key_id: String,
) -> Result<(Uuid, String), SignatureError> {
    let id = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO company_signing_keys
               (company_id, principal, principal_kind, principal_id,
                algorithm, public_key_base64, key_id, created_by, expires_at, rotated_from,
                verification_scheme)
           VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11)
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(principal)
    .bind(principal_kind)
    .bind(principal_id)
    .bind(algorithm)
    .bind(public_key_base64)
    .bind(&key_id)
    .bind(created_by)
    .bind(expires_at)
    .bind(rotated_from)
    .bind(verification_scheme)
    .fetch_one(&mut *conn)
    .await?;

    Ok((id, key_id))
}

/// Retire a key. Past signatures stay valid unless `compromised` is set —
/// retiring a key is not evidence that its past use was fraudulent.
pub async fn revoke_signing_key(
    pool: &PgPool,
    company_id: Uuid,
    key_id: &str,
    revoked_by: &str,
    reason: &str,
    compromised: bool,
) -> Result<bool, SignatureError> {
    let mut tx = pool.begin().await.map_err(SignatureError::Db)?;
    let result =
        revoke_signing_key_tx(&mut tx, company_id, key_id, revoked_by, reason, compromised).await;
    match result {
        Ok(value) => {
            tx.commit().await.map_err(SignatureError::Db)?;
            Ok(value)
        }
        Err(error) => {
            let _ = tx.rollback().await;
            Err(error)
        }
    }
}

/// Transaction-owned key revocation for governed handlers.
pub async fn revoke_signing_key_tx(
    conn: &mut PgConnection,
    company_id: Uuid,
    key_id: &str,
    revoked_by: &str,
    reason: &str,
    compromised: bool,
) -> Result<bool, SignatureError> {
    let updated = sqlx::query_scalar::<_, Uuid>(
        r#"UPDATE company_signing_keys
              SET status='revoked', revoked_at=now(), revoked_by=$3,
                  revocation_reason=$4, compromised=$5
            WHERE company_id=$1 AND key_id=$2 AND status='active'
            RETURNING id"#,
    )
    .bind(company_id)
    .bind(key_id)
    .bind(revoked_by)
    .bind(reason)
    .bind(compromised)
    .fetch_optional(&mut *conn)
    .await?;
    Ok(updated.is_some())
}

/// Verify a signature and return the principal it belongs to.
///
/// Fails closed on every ambiguity. The lookup is scoped by `company_id`, so a
/// key belonging to another tenant reports `UnknownKey` rather than verifying.
/// Generic over the executor so a caller can verify inside the same
/// transaction that writes the event — the write and its proof should commit
/// or roll back together, never separately.
pub async fn verify_signed_event<'e, E>(
    executor: E,
    company_id: Uuid,
    domain: &[u8],
    payload: &Value,
    envelope: SignedEnvelope<'_>,
) -> Result<VerifiedSigner, SignatureError>
where
    E: sqlx::PgExecutor<'e>,
{
    let row = sqlx::query_as::<
        _,
        (
            String,
            String,
            String,
            String,
            Option<Uuid>,
            DateTime<Utc>,
            Option<DateTime<Utc>>,
            Option<DateTime<Utc>>,
            bool,
            String,
        ),
    >(
        r#"SELECT algorithm, public_key_base64, principal, principal_kind, principal_id,
                  not_before, expires_at, revoked_at, compromised, verification_scheme
             FROM company_signing_keys
            WHERE company_id=$1 AND key_id=$2"#,
    )
    .bind(company_id)
    .bind(envelope.key_id)
    .fetch_optional(executor)
    .await?
    .ok_or(SignatureError::UnknownKey)?;

    let (
        algorithm,
        public_key_base64,
        principal,
        principal_kind,
        principal_id,
        not_before,
        expires_at,
        revoked_at,
        compromised,
        verification_scheme,
    ) = row;

    if verification_scheme != "detached" {
        return Err(SignatureError::WrongVerificationScheme(verification_scheme));
    }

    if compromised {
        return Err(SignatureError::Repudiated);
    }
    if envelope.recorded_at < not_before {
        return Err(SignatureError::NotYetValid);
    }
    if expires_at.is_some_and(|expiry| envelope.recorded_at >= expiry) {
        return Err(SignatureError::Expired);
    }
    if revoked_at.is_some_and(|revoked| envelope.recorded_at >= revoked) {
        return Err(SignatureError::RevokedBeforeRecord);
    }

    let digest = payload_digest(payload);
    let message = signing_payload(domain, company_id, &digest);
    match algorithm.as_str() {
        "ed25519" => {
            let verifying_key = decode_verifying_key(&public_key_base64)?;
            let signature = decode_signature(envelope.signature_base64)?;
            verifying_key
                .verify(&message, &signature)
                .map_err(|_| SignatureError::BadSignature)?;
        }
        "es256" => verify_es256_signature(&public_key_base64, &message, envelope.signature_base64)?,
        other => {
            return Err(SignatureError::Malformed(format!(
                "unsupported signing-key algorithm {other}"
            )));
        }
    }

    Ok(VerifiedSigner {
        key_id: envelope.key_id.to_string(),
        principal,
        principal_kind,
        principal_id,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;
    use ed25519_dalek::{Signer, SigningKey};
    use serde_json::json;

    fn keypair(seed: u8) -> (SigningKey, String) {
        let signing = SigningKey::from_bytes(&[seed; 32]);
        let public = BASE64.encode(signing.verifying_key().to_bytes());
        (signing, public)
    }

    fn sign(signing: &SigningKey, domain: &[u8], company_id: Uuid, payload: &Value) -> String {
        let digest = payload_digest(payload);
        BASE64.encode(
            signing
                .sign(&signing_payload(domain, company_id, &digest))
                .to_bytes(),
        )
    }

    async fn seed_company(pool: &PgPool, slug: &str) -> Uuid {
        sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id",
        )
        .bind(slug)
        .fetch_one(pool)
        .await
        .expect("seed company")
    }

    #[test]
    fn canonical_json_is_insensitive_to_key_order() {
        let a = json!({"b": 1, "a": {"d": 2, "c": [3, 4]}});
        let b = json!({"a": {"c": [3, 4], "d": 2}, "b": 1});
        assert_eq!(payload_digest(&a), payload_digest(&b));
    }

    #[test]
    fn canonical_json_preserves_array_order() {
        // Array order is data, not presentation — reordering must change the
        // digest or a reordered decision list would verify unchanged.
        let a = json!({"steps": [1, 2]});
        let b = json!({"steps": [2, 1]});
        assert_ne!(payload_digest(&a), payload_digest(&b));
    }

    #[test]
    fn key_id_is_derived_from_the_key() {
        let (_, public) = keypair(7);
        assert_eq!(key_id_for(&public), key_id_for(&public));
        let (_, other) = keypair(8);
        assert_ne!(key_id_for(&public), key_id_for(&other));
    }

    #[test]
    fn domains_and_companies_separate_signatures() {
        let (signing, _) = keypair(3);
        let company = Uuid::new_v4();
        let other_company = Uuid::new_v4();
        let payload = json!({"decision": "approve"});
        let digest = payload_digest(&payload);

        let a = signing.sign(&signing_payload(DOMAIN_HITL_OVERRIDE, company, &digest));
        let b = signing.sign(&signing_payload(DOMAIN_TASK_DECISION, company, &digest));
        let c = signing.sign(&signing_payload(
            DOMAIN_HITL_OVERRIDE,
            other_company,
            &digest,
        ));
        assert_ne!(a.to_bytes(), b.to_bytes(), "domains must separate");
        assert_ne!(a.to_bytes(), c.to_bytes(), "companies must separate");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn a_registered_key_verifies_and_attributes_the_principal(pool: PgPool) {
        let company = seed_company(&pool, "sig-verify").await;
        let (signing, public) = keypair(11);
        let principal_id = Uuid::new_v4();
        let (_, key_id) = register_signing_key(
            &pool,
            company,
            "agent-a",
            "company_agent",
            Some(principal_id),
            &public,
            "test",
            None,
            None,
        )
        .await
        .expect("register");

        let payload = json!({"os_decision": "deny", "human_override": "allow"});
        let signature = sign(&signing, DOMAIN_HITL_OVERRIDE, company, &payload);

        let signer = verify_signed_event(
            &pool,
            company,
            DOMAIN_HITL_OVERRIDE,
            &payload,
            SignedEnvelope {
                key_id: &key_id,
                signature_base64: &signature,
                recorded_at: Utc::now(),
            },
        )
        .await
        .expect("a well-formed signature verifies");

        assert_eq!(signer.principal, "agent-a");
        assert_eq!(signer.principal_kind, "company_agent");
        assert_eq!(signer.principal_id, Some(principal_id));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn a_tampered_payload_is_refused(pool: PgPool) {
        let company = seed_company(&pool, "sig-tamper").await;
        let (signing, public) = keypair(12);
        let (_, key_id) = register_signing_key(
            &pool,
            company,
            "agent-a",
            "company_agent",
            None,
            &public,
            "test",
            None,
            None,
        )
        .await
        .expect("register");

        let signed = json!({"os_decision": "deny", "human_override": "allow"});
        let signature = sign(&signing, DOMAIN_HITL_OVERRIDE, company, &signed);

        // The exact attack the append-only trigger cannot catch on its own:
        // a rewritten decision presented with the original signature.
        let tampered = json!({"os_decision": "allow", "human_override": "deny"});
        let err = verify_signed_event(
            &pool,
            company,
            DOMAIN_HITL_OVERRIDE,
            &tampered,
            SignedEnvelope {
                key_id: &key_id,
                signature_base64: &signature,
                recorded_at: Utc::now(),
            },
        )
        .await
        .expect_err("a tampered payload must not verify");
        assert!(matches!(err, SignatureError::BadSignature), "got {err}");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn a_signature_from_another_company_does_not_verify(pool: PgPool) {
        let company = seed_company(&pool, "sig-tenant-a").await;
        let other = seed_company(&pool, "sig-tenant-b").await;
        let (signing, public) = keypair(13);
        let (_, key_id) = register_signing_key(
            &pool,
            company,
            "agent-a",
            "company_agent",
            None,
            &public,
            "test",
            None,
            None,
        )
        .await
        .expect("register");

        let payload = json!({"decision": "approve"});
        let signature = sign(&signing, DOMAIN_TASK_DECISION, company, &payload);

        // Same key, same payload, different tenant: the key is not visible
        // there at all, so this reports UnknownKey rather than verifying.
        let err = verify_signed_event(
            &pool,
            other,
            DOMAIN_TASK_DECISION,
            &payload,
            SignedEnvelope {
                key_id: &key_id,
                signature_base64: &signature,
                recorded_at: Utc::now(),
            },
        )
        .await
        .expect_err("cross-tenant verification must fail");
        assert!(matches!(err, SignatureError::UnknownKey), "got {err}");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn a_signature_for_another_domain_does_not_verify(pool: PgPool) {
        let company = seed_company(&pool, "sig-domain").await;
        let (signing, public) = keypair(14);
        let (_, key_id) = register_signing_key(
            &pool,
            company,
            "agent-a",
            "company_agent",
            None,
            &public,
            "test",
            None,
            None,
        )
        .await
        .expect("register");

        let payload = json!({"decision": "approve"});
        let signature = sign(&signing, DOMAIN_TASK_DECISION, company, &payload);

        let err = verify_signed_event(
            &pool,
            company,
            DOMAIN_HITL_OVERRIDE,
            &payload,
            SignedEnvelope {
                key_id: &key_id,
                signature_base64: &signature,
                recorded_at: Utc::now(),
            },
        )
        .await
        .expect_err("a task-decision signature must not verify as a HITL override");
        assert!(matches!(err, SignatureError::BadSignature), "got {err}");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn revocation_is_not_retroactive_but_compromise_is(pool: PgPool) {
        let company = seed_company(&pool, "sig-revocation").await;
        let (signing, public) = keypair(15);
        let (_, key_id) = register_signing_key(
            &pool,
            company,
            "agent-a",
            "company_agent",
            None,
            &public,
            "test",
            None,
            None,
        )
        .await
        .expect("register");

        let payload = json!({"decision": "approve"});
        let signature = sign(&signing, DOMAIN_TASK_DECISION, company, &payload);
        // Anchor to the key's own validity start rather than wall-clock
        // arithmetic: `not_before` defaults to registration time, so any
        // earlier instant would legitimately report NotYetValid.
        let before = sqlx::query_scalar::<_, DateTime<Utc>>(
            "SELECT not_before FROM company_signing_keys WHERE company_id=$1 AND key_id=$2",
        )
        .bind(company)
        .bind(&key_id)
        .fetch_one(&pool)
        .await
        .expect("read the validity window");

        assert!(
            revoke_signing_key(&pool, company, &key_id, "operator", "rotated out", false)
                .await
                .expect("revoke")
        );

        let envelope = SignedEnvelope {
            key_id: &key_id,
            signature_base64: &signature,
            recorded_at: before,
        };

        // Retiring a key is not evidence its past use was fraudulent.
        verify_signed_event(&pool, company, DOMAIN_TASK_DECISION, &payload, envelope)
            .await
            .expect("a signature recorded before revocation stays valid");

        // But an event recorded after revocation is refused.
        let err = verify_signed_event(
            &pool,
            company,
            DOMAIN_TASK_DECISION,
            &payload,
            SignedEnvelope {
                recorded_at: Utc::now(),
                ..envelope
            },
        )
        .await
        .expect_err("post-revocation use must be refused");
        assert!(
            matches!(err, SignatureError::RevokedBeforeRecord),
            "got {err}"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn a_compromised_key_repudiates_its_history(pool: PgPool) {
        let company = seed_company(&pool, "sig-compromise").await;
        let (signing, public) = keypair(16);
        let (_, key_id) = register_signing_key(
            &pool,
            company,
            "agent-a",
            "company_agent",
            None,
            &public,
            "test",
            None,
            None,
        )
        .await
        .expect("register");
        let payload = json!({"decision": "approve"});
        let signature = sign(&signing, DOMAIN_TASK_DECISION, company, &payload);

        assert!(
            revoke_signing_key(&pool, company, &key_id, "operator", "key exfiltrated", true)
                .await
                .expect("revoke as compromised")
        );

        let err = verify_signed_event(
            &pool,
            company,
            DOMAIN_TASK_DECISION,
            &payload,
            SignedEnvelope {
                key_id: &key_id,
                signature_base64: &signature,
                // Even an event from well before the compromise was declared.
                recorded_at: Utc::now() - Duration::days(30),
            },
        )
        .await
        .expect_err("a compromised key repudiates its history");
        assert!(matches!(err, SignatureError::Repudiated), "got {err}");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn an_expired_key_stays_verifiable_for_events_it_covered(pool: PgPool) {
        // The property that makes short-lived per-run keys usable: expiry must
        // not retroactively invalidate the archive.
        let company = seed_company(&pool, "sig-expiry").await;
        let (signing, public) = keypair(17);
        let expires_at = Utc::now() + Duration::minutes(5);
        let (_, key_id) = register_signing_key(
            &pool,
            company,
            "run-key",
            "service",
            None,
            &public,
            "test",
            Some(expires_at),
            None,
        )
        .await
        .expect("register");

        let payload = json!({"step": "done"});
        let signature = sign(&signing, DOMAIN_CHANNEL_MESSAGE, company, &payload);
        let envelope = SignedEnvelope {
            key_id: &key_id,
            signature_base64: &signature,
            recorded_at: Utc::now(),
        };

        verify_signed_event(&pool, company, DOMAIN_CHANNEL_MESSAGE, &payload, envelope)
            .await
            .expect("in-window events verify");

        let err = verify_signed_event(
            &pool,
            company,
            DOMAIN_CHANNEL_MESSAGE,
            &payload,
            SignedEnvelope {
                recorded_at: expires_at + Duration::seconds(1),
                ..envelope
            },
        )
        .await
        .expect_err("events after expiry must be refused");
        assert!(matches!(err, SignatureError::Expired), "got {err}");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn the_key_registry_is_itself_a_ledger(pool: PgPool) {
        let company = seed_company(&pool, "sig-registry-ledger").await;
        let (_, public) = keypair(18);
        let (id, _) = register_signing_key(
            &pool,
            company,
            "agent-a",
            "company_agent",
            None,
            &public,
            "test",
            None,
            None,
        )
        .await
        .expect("register");

        // Swapping a public key would silently re-attribute every past
        // signature made under this key id.
        let (_, other) = keypair(19);
        let swap = sqlx::query("UPDATE company_signing_keys SET public_key_base64=$2 WHERE id=$1")
            .bind(id)
            .bind(&other)
            .execute(&pool)
            .await
            .expect_err("key material must be immutable");
        assert_eq!(
            swap.as_database_error().and_then(|e| e.code()).as_deref(),
            Some("23514")
        );

        let repoint =
            sqlx::query("UPDATE company_signing_keys SET principal='agent-b' WHERE id=$1")
                .bind(id)
                .execute(&pool)
                .await
                .expect_err("principal binding must be immutable");
        assert_eq!(
            repoint
                .as_database_error()
                .and_then(|e| e.code())
                .as_deref(),
            Some("23514")
        );

        let delete = sqlx::query("DELETE FROM company_signing_keys WHERE id=$1")
            .bind(id)
            .execute(&pool)
            .await
            .expect_err("keys must not be deletable");
        assert_eq!(
            delete.as_database_error().and_then(|e| e.code()).as_deref(),
            Some("23514")
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn the_same_public_key_cannot_be_registered_twice(pool: PgPool) {
        let company = seed_company(&pool, "sig-dup-a").await;
        let other = seed_company(&pool, "sig-dup-b").await;
        let (_, public) = keypair(20);
        register_signing_key(
            &pool,
            company,
            "agent-a",
            "company_agent",
            None,
            &public,
            "test",
            None,
            None,
        )
        .await
        .expect("first registration");

        // Including under a second tenant — two owners for one key would make
        // attribution ambiguous.
        let err = register_signing_key(
            &pool,
            other,
            "agent-b",
            "company_agent",
            None,
            &public,
            "test",
            None,
            None,
        )
        .await
        .expect_err("a key belongs to exactly one principal");
        assert!(matches!(err, SignatureError::Db(_)), "got {err}");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn malformed_key_material_is_refused_at_registration(pool: PgPool) {
        let company = seed_company(&pool, "sig-malformed").await;
        let err = register_signing_key(
            &pool,
            company,
            "agent-a",
            "company_agent",
            None,
            "not-base64!!",
            "test",
            None,
            None,
        )
        .await
        .expect_err("unusable key material must be refused at the door");
        assert!(matches!(err, SignatureError::Malformed(_)), "got {err}");
    }
}
