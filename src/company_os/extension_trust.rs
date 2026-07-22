//! Extension manifest and trust lifecycle (Task 16).
//!
//! `staged → reviewed → trusted` plus `quarantined | disabled | revoked`.
//! Installation grants nothing; a trusted status requires an explicit operator
//! acknowledgement. Manifest identity is content-addressed by hashing the
//! canonical manifest bytes with signature/checksum fields excluded. Every
//! status change bumps a generation epoch that invokers must present, and kill
//! switches at global/company/extension/version/run scope veto invocation.

use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use ed25519_dalek::{Signature, Verifier, VerifyingKey};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::types::Json as SqlxJson;
use sqlx::PgPool;
use uuid::Uuid;

#[derive(Debug)]
pub enum ExtensionTrustError {
    Db(sqlx::Error),
    /// Unsigned artifact in production mode, tampering, or schema drift.
    ManifestRejected(String),
    /// Illegal lifecycle transition.
    InvalidTransition {
        from: String,
        to: String,
    },
    /// Invocation refused: not trusted, stale epoch, or an active kill switch.
    InvocationRefused(String),
}

impl std::fmt::Display for ExtensionTrustError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Db(e) => write!(f, "extension trust db: {e}"),
            Self::ManifestRejected(reason) => write!(f, "manifest rejected: {reason}"),
            Self::InvalidTransition { from, to } => {
                write!(f, "invalid trust transition {from} -> {to}")
            }
            Self::InvocationRefused(reason) => write!(f, "invocation refused: {reason}"),
        }
    }
}
impl std::error::Error for ExtensionTrustError {}
impl From<sqlx::Error> for ExtensionTrustError {
    fn from(e: sqlx::Error) -> Self {
        Self::Db(e)
    }
}

/// Hash the canonical manifest bytes with signature/checksum fields excluded,
/// object keys recursively sorted (insertion order never changes identity).
pub(crate) fn canonical_manifest_bytes(manifest: &Value) -> Vec<u8> {
    fn canonicalize(value: &Value, top_level: bool) -> Value {
        match value {
            Value::Object(map) => {
                let mut entries: Vec<(&String, &Value)> = map
                    .iter()
                    .filter(|(k, _)| {
                        !(top_level && matches!(k.as_str(), "signature" | "checksum" | "signer"))
                    })
                    .collect();
                entries.sort_by(|a, b| a.0.cmp(b.0));
                let mut sorted = serde_json::Map::new();
                for (k, v) in entries {
                    sorted.insert(k.clone(), canonicalize(v, false));
                }
                Value::Object(sorted)
            }
            Value::Array(items) => {
                Value::Array(items.iter().map(|v| canonicalize(v, false)).collect())
            }
            other => other.clone(),
        }
    }
    serde_json::to_vec(&canonicalize(manifest, true)).expect("canonical manifest serializes")
}

pub fn canonical_manifest_hash(manifest: &Value) -> String {
    format!("{:x}", Sha256::digest(canonical_manifest_bytes(manifest)))
}

/// A signer admitted by company policy. The detached Ed25519 signature in the
/// manifest is verified against this exact key; a matching signer label alone
/// never establishes authenticity.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrustedSigner<'a> {
    pub signer: &'a str,
    pub public_key_base64: &'a str,
}

fn verify_manifest_signature(
    manifest: &Value,
    trusted_signers: &[TrustedSigner<'_>],
) -> Result<(), ExtensionTrustError> {
    let signer = manifest
        .get("signer")
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| {
            ExtensionTrustError::ManifestRejected("unsigned production artifact refused".into())
        })?;
    let signature = manifest
        .get("signature")
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| {
            ExtensionTrustError::ManifestRejected("unsigned production artifact refused".into())
        })?;
    let trusted = trusted_signers
        .iter()
        .find(|candidate| candidate.signer == signer)
        .ok_or_else(|| {
            ExtensionTrustError::ManifestRejected(format!("unknown signer `{signer}`"))
        })?;
    let public_key: [u8; 32] = BASE64
        .decode(trusted.public_key_base64)
        .map_err(|_| {
            ExtensionTrustError::ManifestRejected(format!(
                "trusted signer `{signer}` has an invalid public key"
            ))
        })?
        .try_into()
        .map_err(|_| {
            ExtensionTrustError::ManifestRejected(format!(
                "trusted signer `{signer}` has an invalid public key"
            ))
        })?;
    let verifying_key = VerifyingKey::from_bytes(&public_key).map_err(|_| {
        ExtensionTrustError::ManifestRejected(format!(
            "trusted signer `{signer}` has an invalid public key"
        ))
    })?;
    let signature = Signature::from_slice(&BASE64.decode(signature).map_err(|_| {
        ExtensionTrustError::ManifestRejected("manifest signature is not valid base64".into())
    })?)
    .map_err(|_| {
        ExtensionTrustError::ManifestRejected("manifest signature has an invalid length".into())
    })?;
    verifying_key
        .verify(&canonical_manifest_bytes(manifest), &signature)
        .map_err(|_| {
            ExtensionTrustError::ManifestRejected(
                "manifest detached signature verification failed".into(),
            )
        })
}

/// Registered extension row projection.
#[derive(Clone, Debug, sqlx::FromRow)]
pub struct ExtensionRow {
    pub id: Uuid,
    pub extension_id: String,
    pub version: String,
    pub manifest_hash: String,
    pub status: String,
    pub generation_epoch: i64,
}

const REQUIRED_MANIFEST_FIELDS: [&str; 4] =
    ["extension_id", "version", "publisher", "capabilities"];

/// Register (stage) an extension. Never grants authority. In production mode
/// (`require_signature=true`) unsigned artifacts are rejected. The provided
/// expected hash must match the canonical manifest hash (tamper check).
pub async fn register_extension(
    pool: &PgPool,
    company_id: Uuid,
    manifest: &Value,
    expected_hash: &str,
    require_signature: bool,
    trusted_signers: &[TrustedSigner<'_>],
) -> Result<ExtensionRow, ExtensionTrustError> {
    // Schema drift: required fields must exist.
    for field in REQUIRED_MANIFEST_FIELDS {
        if manifest.get(field).is_none() {
            return Err(ExtensionTrustError::ManifestRejected(format!(
                "manifest missing required field `{field}` (schema drift)"
            )));
        }
    }
    // Tamper check: canonical bytes must hash to the expected identity.
    let actual = canonical_manifest_hash(manifest);
    if actual != expected_hash {
        return Err(ExtensionTrustError::ManifestRejected(format!(
            "manifest hash mismatch: expected {expected_hash}, computed {actual}"
        )));
    }
    // Signature policy.
    let signer = manifest.get("signer").and_then(Value::as_str);
    let signature = manifest.get("signature").and_then(Value::as_str);
    if require_signature {
        verify_manifest_signature(manifest, trusted_signers)?;
    }

    let row = sqlx::query_as::<_, ExtensionRow>(
        r#"INSERT INTO company_extensions
           (company_id, extension_id, version, manifest_hash, publisher, signer, signature,
            provenance, requested_capabilities, status)
           VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, 'staged')
           RETURNING id, extension_id, version, manifest_hash, status, generation_epoch"#,
    )
    .bind(company_id)
    .bind(manifest["extension_id"].as_str().unwrap_or_default())
    .bind(manifest["version"].as_str().unwrap_or_default())
    .bind(&actual)
    .bind(manifest["publisher"].as_str().unwrap_or_default())
    .bind(signer)
    .bind(signature)
    .bind(SqlxJson(
        manifest.get("provenance").cloned().unwrap_or(json!({})),
    ))
    .bind(SqlxJson(
        manifest.get("capabilities").cloned().unwrap_or(json!([])),
    ))
    .fetch_one(pool)
    .await?;
    Ok(row)
}

fn transition_allowed(from: &str, to: &str) -> bool {
    matches!(
        (from, to),
        ("staged", "reviewed")
            | ("reviewed", "trusted")
            | ("staged", "quarantined")
            | ("reviewed", "quarantined")
            | ("trusted", "quarantined")
            | ("trusted", "disabled")
            | ("quarantined", "disabled")
            | ("staged", "revoked")
            | ("reviewed", "revoked")
            | ("trusted", "revoked")
            | ("quarantined", "revoked")
            | ("disabled", "revoked")
    )
}

/// Transition the lifecycle. `trusted` requires an operator acknowledgement.
/// Every transition bumps the generation epoch, invalidating live invokers.
pub async fn transition_extension(
    pool: &PgPool,
    company_id: Uuid,
    row_id: Uuid,
    to: &str,
    operator_ack: Option<&str>,
) -> Result<ExtensionRow, ExtensionTrustError> {
    let current: ExtensionRow = sqlx::query_as(
        "SELECT id, extension_id, version, manifest_hash, status, generation_epoch
         FROM company_extensions WHERE id = $1 AND company_id = $2",
    )
    .bind(row_id)
    .bind(company_id)
    .fetch_one(pool)
    .await?;
    if !transition_allowed(&current.status, to) {
        return Err(ExtensionTrustError::InvalidTransition {
            from: current.status,
            to: to.to_string(),
        });
    }
    if to == "trusted"
        && operator_ack
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .is_none()
    {
        return Err(ExtensionTrustError::InvalidTransition {
            from: current.status,
            to: "trusted (operator acknowledgement required)".to_string(),
        });
    }
    let row = sqlx::query_as::<_, ExtensionRow>(
        r#"UPDATE company_extensions
           SET status = $3,
               acknowledged_by = COALESCE($4, acknowledged_by),
               acknowledged_at = CASE WHEN $4 IS NOT NULL THEN now() ELSE acknowledged_at END,
               generation_epoch = generation_epoch + 1,
               updated_at = now()
           WHERE id = $1 AND company_id = $2
           RETURNING id, extension_id, version, manifest_hash, status, generation_epoch"#,
    )
    .bind(row_id)
    .bind(company_id)
    .bind(to)
    .bind(operator_ack)
    .fetch_one(pool)
    .await?;
    Ok(row)
}

/// Grant capabilities: must be a subset of the requested set.
pub async fn grant_capabilities(
    pool: &PgPool,
    company_id: Uuid,
    row_id: Uuid,
    grants: &[&str],
) -> Result<(), ExtensionTrustError> {
    let requested: SqlxJson<Value> = sqlx::query_scalar(
        "SELECT requested_capabilities FROM company_extensions WHERE id = $1 AND company_id = $2",
    )
    .bind(row_id)
    .bind(company_id)
    .fetch_one(pool)
    .await?;
    let requested: Vec<&str> = requested
        .0
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    for grant in grants {
        if !requested.contains(grant) {
            return Err(ExtensionTrustError::ManifestRejected(format!(
                "grant `{grant}` exceeds requested capabilities"
            )));
        }
    }
    sqlx::query(
        "UPDATE company_extensions SET granted_capabilities = $3, updated_at = now()
         WHERE id = $1 AND company_id = $2",
    )
    .bind(row_id)
    .bind(company_id)
    .bind(SqlxJson(json!(grants)))
    .execute(pool)
    .await?;
    Ok(())
}

/// Authorize one invocation: trusted status, matching epoch, and no active
/// kill switch at any scope. Installation alone never authorizes.
pub async fn authorize_invocation(
    pool: &PgPool,
    company_id: Uuid,
    row_id: Uuid,
    presented_epoch: i64,
    run_id: Option<Uuid>,
) -> Result<(), ExtensionTrustError> {
    let row: ExtensionRow = sqlx::query_as(
        "SELECT id, extension_id, version, manifest_hash, status, generation_epoch
         FROM company_extensions WHERE id = $1 AND company_id = $2",
    )
    .bind(row_id)
    .bind(company_id)
    .fetch_one(pool)
    .await?;
    if row.status != "trusted" {
        return Err(ExtensionTrustError::InvocationRefused(format!(
            "extension is `{}`, not trusted",
            row.status
        )));
    }
    if row.generation_epoch != presented_epoch {
        return Err(ExtensionTrustError::InvocationRefused(format!(
            "stale generation epoch {presented_epoch} (current {})",
            row.generation_epoch
        )));
    }
    let switched: i64 = sqlx::query_scalar(
        r#"SELECT count(*) FROM company_extension_kill_switches
           WHERE active = TRUE AND (
                 scope = 'global'
              OR (scope = 'company' AND company_id = $1)
              OR (scope = 'extension' AND company_id = $1 AND extension_id = $2)
              OR (scope = 'version' AND company_id = $1 AND extension_id = $2 AND version = $3)
              OR (scope = 'run' AND company_id = $1 AND run_id = $4)
           )"#,
    )
    .bind(company_id)
    .bind(&row.extension_id)
    .bind(&row.version)
    .bind(run_id)
    .fetch_one(pool)
    .await?;
    if switched > 0 {
        return Err(ExtensionTrustError::InvocationRefused(
            "an active kill switch vetoes this invocation".into(),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};

    async fn seed_company(pool: &PgPool, slug: &str) -> Uuid {
        sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ($1, $1) RETURNING id",
        )
        .bind(slug)
        .fetch_one(pool)
        .await
        .expect("seed company")
    }

    fn signing_key() -> SigningKey {
        SigningKey::from_bytes(&[7_u8; 32])
    }

    fn manifest(signed: bool) -> Value {
        let mut m = json!({
            "extension_id": "ext.demo",
            "version": "1.0.0",
            "publisher": "acme",
            "capabilities": ["tool:read", "http:get"],
            "provenance": { "repo": "github.com/acme/demo" }
        });
        if signed {
            m["signer"] = json!("acme-signing-key");
            let signature = signing_key().sign(&canonical_manifest_bytes(&m));
            m["signature"] = json!(BASE64.encode(signature.to_bytes()));
        }
        m
    }

    fn trusted_public_key() -> String {
        BASE64.encode(signing_key().verifying_key().as_bytes())
    }

    #[test]
    fn canonical_hash_ignores_signature_and_key_order() {
        let signed = manifest(true);
        let unsigned = manifest(false);
        assert_eq!(
            canonical_manifest_hash(&signed),
            canonical_manifest_hash(&unsigned),
            "signature/checksum/signer fields are excluded from identity"
        );
        let mut tampered = manifest(true);
        tampered["capabilities"] = json!(["tool:read", "fs:write"]);
        assert_ne!(
            canonical_manifest_hash(&signed),
            canonical_manifest_hash(&tampered)
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn installation_never_grants_trust_and_full_lifecycle_works(pool: PgPool) {
        let company = seed_company(&pool, "ext-lifecycle").await;
        let m = manifest(true);
        let hash = canonical_manifest_hash(&m);
        let public_key = trusted_public_key();
        let signers = [TrustedSigner {
            signer: "acme-signing-key",
            public_key_base64: &public_key,
        }];
        let row = register_extension(&pool, company, &m, &hash, true, &signers)
            .await
            .expect("register");
        assert_eq!(row.status, "staged", "installation stages, never trusts");

        // staged extension cannot be invoked.
        let refused =
            authorize_invocation(&pool, company, row.id, row.generation_epoch, None).await;
        assert!(matches!(
            refused,
            Err(ExtensionTrustError::InvocationRefused(_))
        ));

        // staged -> trusted directly is illegal.
        let skip = transition_extension(&pool, company, row.id, "trusted", Some("op")).await;
        assert!(matches!(
            skip,
            Err(ExtensionTrustError::InvalidTransition { .. })
        ));

        // staged -> reviewed -> trusted (ack required).
        let reviewed = transition_extension(&pool, company, row.id, "reviewed", None)
            .await
            .expect("review");
        let no_ack = transition_extension(&pool, company, row.id, "trusted", None).await;
        assert!(matches!(
            no_ack,
            Err(ExtensionTrustError::InvalidTransition { .. })
        ));
        let trusted =
            transition_extension(&pool, company, row.id, "trusted", Some("operator@acme"))
                .await
                .expect("trust");
        assert_eq!(trusted.status, "trusted");
        assert_eq!(trusted.generation_epoch, reviewed.generation_epoch + 1);

        // Invocation with the current epoch succeeds; a stale epoch is refused.
        authorize_invocation(&pool, company, row.id, trusted.generation_epoch, None)
            .await
            .expect("invoke");
        let stale =
            authorize_invocation(&pool, company, row.id, trusted.generation_epoch - 1, None).await;
        assert!(matches!(
            stale,
            Err(ExtensionTrustError::InvocationRefused(_))
        ));

        // Quarantine bumps the epoch and vetoes invocation.
        let quarantined = transition_extension(&pool, company, row.id, "quarantined", None)
            .await
            .expect("quarantine");
        let refused =
            authorize_invocation(&pool, company, row.id, quarantined.generation_epoch, None).await;
        assert!(matches!(
            refused,
            Err(ExtensionTrustError::InvocationRefused(_))
        ));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn unsigned_tampered_unknown_signer_and_drifted_manifests_are_rejected(pool: PgPool) {
        let company = seed_company(&pool, "ext-reject").await;
        // Unsigned in production mode.
        let unsigned = manifest(false);
        let hash = canonical_manifest_hash(&unsigned);
        let public_key = trusted_public_key();
        let signers = [TrustedSigner {
            signer: "acme-signing-key",
            public_key_base64: &public_key,
        }];
        let refused = register_extension(&pool, company, &unsigned, &hash, true, &signers).await;
        assert!(matches!(
            refused,
            Err(ExtensionTrustError::ManifestRejected(_))
        ));

        // Tampered: expected hash disagrees with canonical bytes.
        let signed = manifest(true);
        let refused = register_extension(&pool, company, &signed, "deadbeef", true, &signers).await;
        assert!(matches!(
            refused,
            Err(ExtensionTrustError::ManifestRejected(_))
        ));

        // Recomputing the public hash after modifying signed content does not
        // make the old detached signature valid.
        let mut signature_tampered = signed.clone();
        signature_tampered["capabilities"] = json!(["tool:read", "fs:write"]);
        let recomputed_hash = canonical_manifest_hash(&signature_tampered);
        let refused = register_extension(
            &pool,
            company,
            &signature_tampered,
            &recomputed_hash,
            true,
            &signers,
        )
        .await;
        assert!(matches!(
            refused,
            Err(ExtensionTrustError::ManifestRejected(_))
        ));

        let mut malformed_signature = signed.clone();
        malformed_signature["signature"] = json!("not-base64***");
        let hash = canonical_manifest_hash(&malformed_signature);
        let refused =
            register_extension(&pool, company, &malformed_signature, &hash, true, &signers).await;
        assert!(matches!(
            refused,
            Err(ExtensionTrustError::ManifestRejected(_))
        ));

        // Unknown signer.
        let hash = canonical_manifest_hash(&signed);
        let refused = register_extension(
            &pool,
            company,
            &signed,
            &hash,
            true,
            &[TrustedSigner {
                signer: "someone-else",
                public_key_base64: &public_key,
            }],
        )
        .await;
        assert!(matches!(
            refused,
            Err(ExtensionTrustError::ManifestRejected(_))
        ));

        // Schema drift: required field missing.
        let mut drifted = manifest(true);
        drifted.as_object_mut().unwrap().remove("publisher");
        let hash = canonical_manifest_hash(&drifted);
        let refused = register_extension(&pool, company, &drifted, &hash, true, &signers).await;
        assert!(matches!(
            refused,
            Err(ExtensionTrustError::ManifestRejected(_))
        ));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn grants_are_bounded_by_requests_and_identity_is_immutable(pool: PgPool) {
        let company = seed_company(&pool, "ext-grants").await;
        let m = manifest(true);
        let hash = canonical_manifest_hash(&m);
        let public_key = trusted_public_key();
        let signers = [TrustedSigner {
            signer: "acme-signing-key",
            public_key_base64: &public_key,
        }];
        let row = register_extension(&pool, company, &m, &hash, true, &signers)
            .await
            .expect("register");

        grant_capabilities(&pool, company, row.id, &["tool:read"])
            .await
            .expect("subset grant");
        let excess = grant_capabilities(&pool, company, row.id, &["fs:write"]).await;
        assert!(matches!(
            excess,
            Err(ExtensionTrustError::ManifestRejected(_))
        ));

        // Identity is immutable at the schema level.
        let mutate = sqlx::query("UPDATE company_extensions SET version = '9.9.9' WHERE id = $1")
            .bind(row.id)
            .execute(&pool)
            .await;
        assert!(mutate.is_err(), "identity mutation must be refused");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn kill_switches_veto_at_every_scope(pool: PgPool) {
        let company = seed_company(&pool, "ext-kill").await;
        let m = manifest(true);
        let hash = canonical_manifest_hash(&m);
        let public_key = trusted_public_key();
        let signers = [TrustedSigner {
            signer: "acme-signing-key",
            public_key_base64: &public_key,
        }];
        let row = register_extension(&pool, company, &m, &hash, true, &signers)
            .await
            .expect("register");
        transition_extension(&pool, company, row.id, "reviewed", None)
            .await
            .unwrap();
        let trusted = transition_extension(&pool, company, row.id, "trusted", Some("op"))
            .await
            .unwrap();

        // Baseline: invocable.
        authorize_invocation(&pool, company, row.id, trusted.generation_epoch, None)
            .await
            .expect("invoke");

        for (scope, ext, ver, use_run) in [
            ("global", None::<&str>, None::<&str>, false),
            ("company", None, None, false),
            ("extension", Some("ext.demo"), None, false),
            ("version", Some("ext.demo"), Some("1.0.0"), false),
            ("run", None, None, true),
        ] {
            let run_id = use_run.then(Uuid::new_v4);
            let switch_id: Uuid = sqlx::query_scalar(
                r#"INSERT INTO company_extension_kill_switches
                   (company_id, scope, extension_id, version, run_id, reason)
                   VALUES ($1, $2, $3, $4, $5, 'test') RETURNING id"#,
            )
            .bind((scope != "global").then_some(company))
            .bind(scope)
            .bind(ext)
            .bind(ver)
            .bind(run_id)
            .fetch_one(&pool)
            .await
            .expect("switch");

            let refused =
                authorize_invocation(&pool, company, row.id, trusted.generation_epoch, run_id)
                    .await;
            assert!(
                matches!(refused, Err(ExtensionTrustError::InvocationRefused(_))),
                "{scope} kill switch must veto"
            );

            sqlx::query("UPDATE company_extension_kill_switches SET active = FALSE WHERE id = $1")
                .bind(switch_id)
                .execute(&pool)
                .await
                .expect("deactivate");
        }

        // All switches off: invocable again.
        authorize_invocation(&pool, company, row.id, trusted.generation_epoch, None)
            .await
            .expect("invoke after deactivation");
    }
}
