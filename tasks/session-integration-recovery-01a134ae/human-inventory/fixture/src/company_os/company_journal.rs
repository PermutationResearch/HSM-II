//! The company journal: one ordered, hash-chained record per company over its
//! append-only ledgers, with signed checkpoints and an export an auditor can
//! verify outside Company OS.
//!
//! Ledger inserts enqueue a digest in the writer's own transaction
//! (`company_journal_pending`, migration `20261001060000`). This module is the
//! sealer: from the automation tick it moves pending rows onto each company's
//! chain (`company_journal_seal`) and then signs a checkpoint over the new head
//! in `company_ledger_checkpoints` under the stream [`JOURNAL_STREAM_KEY`].
//!
//! What a verified export proves: every entry links to its predecessor, the
//! head was signed by a registered sealer key at the recorded time, and each
//! journaled ledger row still has the digest it had when it was journaled. What
//! it does not prove: anything about rows written before journaling began
//! (seq 1 commits only to their counts), or entries sealed after the last
//! checkpoint (the checkpoint cadence is the exposure window).

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    routing::get,
    Json, Router,
};
use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use chrono::{DateTime, Duration, Utc};
use ed25519_dalek::{Signer, SigningKey};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

use crate::console::ConsoleState;

use super::event_signatures::{
    payload_digest, register_signing_key, signing_payload, DOMAIN_LEDGER_CHECKPOINT,
};
use super::ledger_checkpoints::{checkpoint_signing_payload, latest_checkpoint, record_checkpoint};

/// Checkpoint stream for the company journal in `company_ledger_checkpoints`.
pub(crate) const JOURNAL_STREAM_KEY: &str = "company_journal";
/// Principal recorded on sealer keys and checkpoints.
const SEALER_PRINCIPAL: &str = "system:company-journal-sealer";
/// Pending rows sealed per call, and calls per company per tick.
const SEAL_BATCH: i32 = 1_000;
const MAX_BATCHES_PER_TICK: usize = 20;
/// Companies sealed per tick.
const MAX_COMPANIES_PER_TICK: i64 = 100;
/// Sealer keys live in process memory only and are re-registered before they
/// expire, so a stolen key is useful for at most this long.
const SEALER_KEY_TTL_DAYS: i64 = 30;
const SEALER_KEY_RENEW_BEFORE_DAYS: i64 = 1;
const EXPORT_DEFAULT_LIMIT: i64 = 200;
const EXPORT_MAX_LIMIT: i64 = 1_000;
const VERIFY_DIGEST_WINDOW: i64 = 5_000;

#[derive(Debug)]
pub(crate) enum JournalError {
    Db(sqlx::Error),
    Signing(String),
}

impl std::fmt::Display for JournalError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Db(error) => write!(f, "company journal db: {error}"),
            Self::Signing(error) => write!(f, "company journal checkpoint: {error}"),
        }
    }
}

impl From<sqlx::Error> for JournalError {
    fn from(error: sqlx::Error) -> Self {
        Self::Db(error)
    }
}

struct SealerKey {
    key_id: String,
    signing: SigningKey,
    expires_at: DateTime<Utc>,
}

fn sealer_keys() -> &'static Mutex<HashMap<Uuid, SealerKey>> {
    static KEYS: OnceLock<Mutex<HashMap<Uuid, SealerKey>>> = OnceLock::new();
    KEYS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// This process's signing key for one company's checkpoints, registered in the
/// signing-key registry on first use and before it expires.
async fn sealer_key(pool: &PgPool, company_id: Uuid) -> Result<(String, SigningKey), JournalError> {
    let renew_after = Utc::now() + Duration::days(SEALER_KEY_RENEW_BEFORE_DAYS);
    if let Some(key) = sealer_keys()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(&company_id)
        .filter(|key| key.expires_at > renew_after)
    {
        return Ok((key.key_id.clone(), key.signing.clone()));
    }
    let mut secret = [0u8; 32];
    rand::RngCore::fill_bytes(&mut rand::rngs::OsRng, &mut secret);
    let signing = SigningKey::from_bytes(&secret);
    let public_key = BASE64.encode(signing.verifying_key().to_bytes());
    let expires_at = Utc::now() + Duration::days(SEALER_KEY_TTL_DAYS);
    let (_, key_id) = register_signing_key(
        pool,
        company_id,
        SEALER_PRINCIPAL,
        "service",
        None,
        &public_key,
        SEALER_PRINCIPAL,
        Some(expires_at),
        None,
    )
    .await
    .map_err(|error| JournalError::Signing(error.to_string()))?;
    sealer_keys()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(
            company_id,
            SealerKey {
                key_id: key_id.clone(),
                signing: signing.clone(),
                expires_at,
            },
        );
    Ok((key_id, signing))
}

/// Outcome of one sealing pass for a company.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SealOutcome {
    pub sealed: i64,
    pub head_seq: i64,
    pub head_hash: String,
    pub checkpointed: bool,
}

/// Seal a company's pending ledger digests onto its chain, then sign a
/// checkpoint over the head when it moved past the last checkpoint.
pub(crate) async fn seal_company(
    pool: &PgPool,
    company_id: Uuid,
) -> Result<SealOutcome, JournalError> {
    let mut sealed_total = 0_i64;
    let mut head: Option<(i64, String)> = None;
    for _ in 0..MAX_BATCHES_PER_TICK {
        let (sealed, head_seq, head_hash): (i32, i64, String) =
            sqlx::query_as("SELECT sealed, head_seq, head_hash FROM company_journal_seal($1, $2)")
                .bind(company_id)
                .bind(SEAL_BATCH)
                .fetch_one(pool)
                .await?;
        sealed_total += i64::from(sealed);
        head = Some((head_seq, head_hash));
        if sealed < SEAL_BATCH {
            break;
        }
    }
    let (head_seq, head_hash) = head.unwrap_or_default();
    let checkpointed = checkpoint_head(pool, company_id, head_seq, &head_hash).await?;
    Ok(SealOutcome {
        sealed: sealed_total,
        head_seq,
        head_hash,
        checkpointed,
    })
}

/// Sign and record a checkpoint over `(head_seq, head_hash)` unless the latest
/// checkpoint already covers it. Returns whether one was recorded.
async fn checkpoint_head(
    pool: &PgPool,
    company_id: Uuid,
    head_seq: i64,
    head_hash: &str,
) -> Result<bool, JournalError> {
    let latest = latest_checkpoint(pool, company_id, JOURNAL_STREAM_KEY)
        .await
        .map_err(|error| JournalError::Signing(error.to_string()))?;
    if latest
        .as_ref()
        .is_some_and(|checkpoint| checkpoint.event_count >= head_seq)
    {
        return Ok(false);
    }
    let (key_id, signing) = sealer_key(pool, company_id).await?;
    let payload = checkpoint_signing_payload(
        JOURNAL_STREAM_KEY,
        head_hash,
        head_seq,
        latest
            .as_ref()
            .map(|checkpoint| checkpoint.chain_head.as_str()),
    );
    let signature = signing.sign(&signing_payload(
        DOMAIN_LEDGER_CHECKPOINT,
        company_id,
        &payload_digest(&payload),
    ));
    record_checkpoint(
        pool,
        company_id,
        JOURNAL_STREAM_KEY,
        head_hash,
        head_seq,
        &key_id,
        &BASE64.encode(signature.to_bytes()),
        SEALER_PRINCIPAL,
    )
    .await
    .map_err(|error| JournalError::Signing(error.to_string()))?;
    Ok(true)
}

/// Automation-tick entry point: seal every company with pending digests.
/// Fail-soft per company; one company's failure never blocks another's.
pub(crate) async fn seal_pending_companies(pool: &PgPool) {
    let companies: Vec<Uuid> = match sqlx::query_scalar(
        "SELECT DISTINCT company_id FROM company_journal_pending ORDER BY company_id LIMIT $1",
    )
    .bind(MAX_COMPANIES_PER_TICK)
    .fetch_all(pool)
    .await
    {
        Ok(companies) => companies,
        Err(error) => {
            tracing::warn!(target: "hsm_company_journal", %error, "could not list companies with pending journal entries");
            return;
        }
    };
    for company_id in companies {
        if let Err(error) = seal_company(pool, company_id).await {
            tracing::warn!(target: "hsm_company_journal", %company_id, %error, "journal sealing failed; pending entries stay queued");
        }
    }
}

#[derive(Debug, Default, Deserialize)]
struct ExportQuery {
    after_seq: Option<i64>,
    limit: Option<i64>,
}

fn http_db(context: &'static str) -> impl Fn(sqlx::Error) -> (StatusCode, Json<Value>) {
    move |error| super::db_err(context, error)
}

/// The latest checkpoint for the journal stream and the keys that signed the
/// stream's checkpoints, so an export carries what is needed to verify it.
async fn checkpoint_evidence(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
) -> Result<(Value, Value), (StatusCode, Json<Value>)> {
    let checkpoint: Option<Value> = sqlx::query_scalar(
        r#"SELECT jsonb_build_object(
                  'id', id, 'stream_key', stream_key, 'chain_head', chain_head,
                  'event_count', event_count, 'prev_chain_head', prev_chain_head,
                  'prev_checkpoint_id', prev_checkpoint_id, 'signing_key_id', signing_key_id,
                  'signature_base64', signature_base64, 'created_at', created_at)
             FROM company_ledger_checkpoints
            WHERE company_id=$1 AND stream_key=$2
            ORDER BY event_count DESC LIMIT 1"#,
    )
    .bind(company_id)
    .bind(JOURNAL_STREAM_KEY)
    .fetch_optional(&mut **tx)
    .await
    .map_err(http_db("journal checkpoint"))?;
    let keys: Value = sqlx::query_scalar(
        r#"SELECT COALESCE(jsonb_agg(DISTINCT jsonb_build_object(
                  'key_id', key.key_id, 'public_key_base64', key.public_key_base64,
                  'algorithm', key.algorithm, 'principal', key.principal,
                  'not_before', key.not_before, 'expires_at', key.expires_at,
                  'status', key.status, 'compromised', key.compromised)), '[]'::jsonb)
             FROM company_ledger_checkpoints checkpoint
             JOIN company_signing_keys key
               ON key.company_id=checkpoint.company_id AND key.key_id=checkpoint.signing_key_id
            WHERE checkpoint.company_id=$1 AND checkpoint.stream_key=$2"#,
    )
    .bind(company_id)
    .bind(JOURNAL_STREAM_KEY)
    .fetch_one(&mut **tx)
    .await
    .map_err(http_db("journal signing keys"))?;
    Ok((checkpoint.unwrap_or(Value::Null), keys))
}

/// `GET …/journal` — one page of the company's chain for auditors. Each entry
/// carries its link fields; the response carries the latest signed checkpoint
/// and the public keys that signed the stream, so the page can be verified
/// without trusting this server.
async fn export_journal(
    State(state): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Query(query): Query<ExportQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let limit = query.limit.unwrap_or(EXPORT_DEFAULT_LIMIT);
    if !(1..=EXPORT_MAX_LIMIT).contains(&limit) {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error": format!("limit must be between 1 and {EXPORT_MAX_LIMIT}")})),
        ));
    }
    let after_seq = query.after_seq.unwrap_or(0).max(0);
    let pool = state.company_db.as_ref().ok_or_else(super::no_db)?;
    let mut tx = pool.begin().await.map_err(http_db("journal export"))?;
    super::http_ops::require_company_read_principal_tx(&mut tx, company_id, &headers).await?;
    let entries: Vec<Value> = sqlx::query_scalar(
        r#"SELECT jsonb_build_object(
                  'seq', seq, 'source_table', source_table, 'source_id', source_id,
                  'entry_keys', entry_keys, 'entry_digest', entry_digest,
                  'prev_hash', prev_hash, 'entry_hash', entry_hash, 'sealed_at', sealed_at)
             FROM company_journal_entries
            WHERE company_id=$1 AND seq > $2
            ORDER BY seq LIMIT $3"#,
    )
    .bind(company_id)
    .bind(after_seq)
    .bind(limit)
    .fetch_all(&mut *tx)
    .await
    .map_err(http_db("journal export"))?;
    let (checkpoint, signing_keys) = checkpoint_evidence(&mut tx, company_id).await?;
    tx.commit().await.map_err(http_db("journal export"))?;
    let next_after_seq = (entries.len() as i64 == limit)
        .then(|| entries.last().and_then(|entry| entry["seq"].as_i64()))
        .flatten();
    Ok(Json(json!({
        "schema": "hsm.company_os.journal_export.v1",
        "company_id": company_id,
        "stream_key": JOURNAL_STREAM_KEY,
        "link_hash": "sha256(prev_hash \\n seq \\n source_table \\n source_id \\n entry_digest), hex",
        "checkpoint_signing": "ed25519 over domain || company_id || 0x00 || sha256(canonical checkpoint payload)",
        "entries": entries,
        "next_after_seq": next_after_seq,
        "checkpoint": checkpoint,
        "signing_keys": signing_keys,
    })))
}

#[derive(Debug, Default, Deserialize)]
struct VerifyQuery {
    from_seq: Option<i64>,
}

/// `GET …/journal/verify` — re-derive the chain and the signed checkpoints from
/// the database alone, and re-digest journaled ledger rows from `from_seq`
/// (default: the most recent window) to detect rows changed after journaling.
async fn verify_journal(
    State(state): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Query(query): Query<VerifyQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let pool = state.company_db.as_ref().ok_or_else(super::no_db)?;
    let mut tx = pool.begin().await.map_err(http_db("journal verify"))?;
    super::http_ops::require_company_read_principal_tx(&mut tx, company_id, &headers).await?;
    let head_seq: i64 = sqlx::query_scalar(
        "SELECT COALESCE(max(seq), 0) FROM company_journal_entries WHERE company_id=$1",
    )
    .bind(company_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(http_db("journal verify"))?;
    let broken_link: Option<i64> =
        sqlx::query_scalar("SELECT company_journal_verify_links($1, 1, $2)")
            .bind(company_id)
            .bind(head_seq)
            .fetch_one(&mut *tx)
            .await
            .map_err(http_db("journal verify links"))?;
    let digest_from = query
        .from_seq
        .unwrap_or(head_seq - VERIFY_DIGEST_WINDOW + 1)
        .max(2);
    let changed_rows: Vec<Value> = sqlx::query_scalar(
        r#"SELECT jsonb_build_object('seq', entry.seq, 'source_table', entry.source_table,
                                     'source_id', entry.source_id)
             FROM company_journal_entries AS entry
            WHERE entry.company_id=$1 AND entry.seq BETWEEN $2 AND $3
              AND company_journal_source_digest(entry.company_id, entry.source_table,
                                                entry.source_id, entry.entry_keys)
                  IS DISTINCT FROM entry.entry_digest
            ORDER BY entry.seq LIMIT 100"#,
    )
    .bind(company_id)
    .bind(digest_from)
    .bind(digest_from + VERIFY_DIGEST_WINDOW - 1)
    .fetch_all(&mut *tx)
    .await
    .map_err(http_db("journal verify digests"))?;
    tx.commit().await.map_err(http_db("journal verify"))?;
    let checkpoints =
        super::ledger_checkpoints::verify_stream(pool, company_id, JOURNAL_STREAM_KEY).await;
    let (checkpoints_ok, checkpoint_count, checkpoint_error) = match &checkpoints {
        Ok(verification) => (true, verification.checkpoints, None),
        Err(error) => (false, 0, Some(error.to_string())),
    };
    let ok = broken_link.is_none() && changed_rows.is_empty() && checkpoints_ok;
    Ok(Json(json!({
        "ok": ok,
        "head_seq": head_seq,
        "first_broken_link_seq": broken_link,
        "changed_ledger_rows": changed_rows,
        "digests_checked_from_seq": digest_from,
        "digests_checked_through_seq": (digest_from + VERIFY_DIGEST_WINDOW - 1).min(head_seq),
        "checkpoints_verified": checkpoints_ok,
        "checkpoint_count": checkpoint_count,
        "checkpoint_error": checkpoint_error,
    })))
}

/// Read-only audit routes over the company journal.
pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/journal",
            get(export_journal),
        )
        .route(
            "/api/company/companies/:company_id/journal/verify",
            get(verify_journal),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn seed_company(pool: &PgPool, slug: &str) -> Uuid {
        sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
            .bind(slug)
            .fetch_one(pool)
            .await
            .expect("seed company")
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn sealing_chains_ledger_rows_and_signs_a_verifiable_checkpoint(pool: PgPool) {
        let company_id = seed_company(&pool, "journal-seal").await;
        for n in 0..3 {
            sqlx::query(
                "INSERT INTO governance_events(company_id,actor,action,subject_type,subject_id,payload) VALUES($1,'owner','journal_probe','task',$2,'{}')",
            )
            .bind(company_id)
            .bind(format!("t{n}"))
            .execute(&pool)
            .await
            .expect("ledger row");
        }

        // Creating the company wrote ledger rows of its own; every pending row seals.
        let pending: i64 =
            sqlx::query_scalar("SELECT count(*) FROM company_journal_pending WHERE company_id=$1")
                .bind(company_id)
                .fetch_one(&pool)
                .await
                .expect("pending count");
        assert!(pending >= 3, "the three ledger rows were enqueued");
        let first = seal_company(&pool, company_id).await.expect("seal");
        assert_eq!(
            first.sealed, pending,
            "every committed ledger row is sealed"
        );
        assert_eq!(first.head_seq, pending + 1, "the baseline is seq 1");
        assert!(first.checkpointed, "a moved head is checkpointed");

        let again = seal_company(&pool, company_id).await.expect("seal again");
        assert_eq!(again.sealed, 0);
        assert!(
            !again.checkpointed,
            "an unchanged head is not checkpointed twice"
        );

        let verification =
            super::super::ledger_checkpoints::verify_stream(&pool, company_id, JOURNAL_STREAM_KEY)
                .await
                .expect("the signed checkpoint chain verifies from the database alone");
        assert_eq!(verification.checkpoints, 1);
        let broken: Option<i64> =
            sqlx::query_scalar("SELECT company_journal_verify_links($1, 1, 1000)")
                .bind(company_id)
                .fetch_one(&pool)
                .await
                .expect("verify links");
        assert_eq!(broken, None, "every link verifies");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn a_rewritten_ledger_row_is_detected(pool: PgPool) {
        let company_id = seed_company(&pool, "journal-tamper").await;
        sqlx::query(
            "INSERT INTO governance_events(company_id,actor,action,subject_type,subject_id,payload) VALUES($1,'owner','journal_probe','task','victim','{}')",
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("ledger row");
        seal_company(&pool, company_id).await.expect("seal");

        // Only someone able to bypass the ledger's own guard can do this.
        sqlx::query("ALTER TABLE governance_events_stored DISABLE TRIGGER USER")
            .execute(&pool)
            .await
            .expect("disable guard");
        sqlx::query("UPDATE governance_events_stored SET action='rewritten' WHERE company_id=$1")
            .bind(company_id)
            .execute(&pool)
            .await
            .expect("rewrite");
        sqlx::query("ALTER TABLE governance_events_stored ENABLE TRIGGER USER")
            .execute(&pool)
            .await
            .expect("enable guard");

        let changed: i64 = sqlx::query_scalar(
            r#"SELECT count(*) FROM company_journal_entries e
                WHERE e.company_id=$1 AND e.seq>1
                  AND company_journal_source_digest(e.company_id,e.source_table,e.source_id,e.entry_keys)
                      IS DISTINCT FROM e.entry_digest"#,
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("digest check");
        assert_eq!(
            changed, 1,
            "the rewritten row no longer matches its journal digest"
        );
    }
}
