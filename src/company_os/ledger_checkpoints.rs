//! Signed checkpoints over the dialogue hash chain (bead
//! `hsm-collab-layer-trustworthy-core-eoqe.1`, item 4).
//!
//! `event_signatures` answers *who authored an entry*. It cannot answer
//! *is the ledger still whole*: an attacker who can rewrite the store deletes
//! the signed rows outright, and everything remaining verifies perfectly. The
//! tamper-evident-logging literature separates these for exactly that reason —
//! Certificate Transparency (RFC 6962) signs per-entry *and* publishes a Signed
//! Tree Head, because neither substitutes for the other.
//!
//! A checkpoint commits to the chain's state at a moment: `(stream, head,
//! event_count, predecessor head)`, signed. A sequence of them is itself a
//! chain, so the history of the history is tamper-evident.
//!
//! # What this detects
//!
//! - **Truncation** — a later checkpoint covering fewer events than an earlier
//!   one. Refused by a database trigger, not by this module, because the
//!   attacker worth guarding against is one who can write the table directly.
//! - **Equivocation** — two checkpoints at the same `event_count` with
//!   different heads, i.e. the store presented two histories. The unique index
//!   on `(company_id, stream_key, event_count)` turns that into a failed
//!   insert instead of two rows that quietly disagree.
//! - **A dropped checkpoint** — each row links its predecessor's head and id.
//!
//! # What this does not do
//!
//! It does not prove a *particular entry* is in the chain. That is an inclusion
//! proof, and a flat previous-frame hash chain cannot produce one cheaply — it
//! would need a Merkle tree. Stated here so the guarantee is not overread: a
//! verified checkpoint chain means the head advanced consistently and nothing
//! was truncated between checkpoints, not that any given message survives.
//!
//! Entries appended *after* the last checkpoint are unprotected by definition.
//! Checkpoint cadence is therefore the window an attacker has, and it is a
//! deployment decision rather than something this module can fix.

use chrono::{DateTime, Utc};
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

use super::dialogue_store::DialogueStore;
use super::event_signatures::{
    verify_signed_event, SignatureError, SignedEnvelope, DOMAIN_LEDGER_CHECKPOINT,
};

#[derive(Debug)]
pub enum CheckpointError {
    Db(sqlx::Error),
    /// The signature did not cover this checkpoint's actual chain position.
    Signature(SignatureError),
    /// The chain broke: a link, a signature, or the ordering.
    ChainBroken(String),
}

impl std::fmt::Display for CheckpointError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Db(e) => write!(f, "ledger checkpoint db: {e}"),
            Self::Signature(e) => write!(f, "ledger checkpoint signature: {e}"),
            Self::ChainBroken(why) => write!(f, "ledger checkpoint chain broken: {why}"),
        }
    }
}
impl std::error::Error for CheckpointError {}
impl From<sqlx::Error> for CheckpointError {
    fn from(e: sqlx::Error) -> Self {
        Self::Db(e)
    }
}
impl From<SignatureError> for CheckpointError {
    fn from(e: SignatureError) -> Self {
        Self::Signature(e)
    }
}

/// The chain state a checkpoint would commit to right now.
pub fn stream_state(store: &DialogueStore) -> (String, i64) {
    (store.chain_head().to_string(), store.event_count() as i64)
}

/// The exact facts a checkpoint signer covers.
///
/// One definition, used by the signer and by both verification paths. The
/// predecessor's head is included so a signature commits to the checkpoint's
/// *position* in the chain, not merely to a head value that might belong
/// anywhere.
pub fn checkpoint_signing_payload(
    stream_key: &str,
    chain_head: &str,
    event_count: i64,
    prev_chain_head: Option<&str>,
) -> Value {
    json!({
        "chain_head": chain_head,
        "event_count": event_count,
        "prev_chain_head": prev_chain_head,
        "stream_key": stream_key,
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckpointHead {
    pub id: Uuid,
    pub chain_head: String,
    pub event_count: i64,
}

/// The current head of a stream's checkpoint chain, if it has one.
///
/// A signer must read this first: the payload it signs has to name this exact
/// predecessor, or [`record_checkpoint`] will reject the signature.
pub async fn latest_checkpoint(
    pool: &PgPool,
    company_id: Uuid,
    stream_key: &str,
) -> Result<Option<CheckpointHead>, CheckpointError> {
    let row = sqlx::query_as::<_, (Uuid, String, i64)>(
        "SELECT id, chain_head, event_count
           FROM company_ledger_checkpoints
          WHERE company_id=$1 AND stream_key=$2
          ORDER BY event_count DESC LIMIT 1",
    )
    .bind(company_id)
    .bind(stream_key)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|(id, chain_head, event_count)| CheckpointHead {
        id,
        chain_head,
        event_count,
    }))
}

/// Record a signed checkpoint.
///
/// The predecessor link is **derived here**, never accepted from the caller. A
/// signer that signed a stale position therefore fails verification rather than
/// recording a checkpoint whose signature and chain position disagree.
pub async fn record_checkpoint(
    pool: &PgPool,
    company_id: Uuid,
    stream_key: &str,
    chain_head: &str,
    event_count: i64,
    key_id: &str,
    signature_base64: &str,
    created_by: &str,
) -> Result<Uuid, CheckpointError> {
    let mut tx = pool.begin().await?;

    // Locked for the duration so two concurrent checkpointers cannot both read
    // the same predecessor and race to extend it.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1), hashtext($2))")
        .bind(company_id.to_string())
        .bind(stream_key)
        .execute(&mut *tx)
        .await?;

    let prior = sqlx::query_as::<_, (Uuid, String, i64)>(
        "SELECT id, chain_head, event_count
           FROM company_ledger_checkpoints
          WHERE company_id=$1 AND stream_key=$2
          ORDER BY event_count DESC LIMIT 1",
    )
    .bind(company_id)
    .bind(stream_key)
    .fetch_optional(&mut *tx)
    .await?;

    let (prev_id, prev_head) = match &prior {
        Some((id, head, _)) => (Some(*id), Some(head.as_str())),
        None => (None, None),
    };

    let (id, recorded_at) = sqlx::query_as::<_, (Uuid, DateTime<Utc>)>(
        r#"INSERT INTO company_ledger_checkpoints
               (company_id, stream_key, chain_head, event_count,
                prev_chain_head, prev_checkpoint_id, signing_key_id,
                signature_base64, created_by)
           VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9)
           RETURNING id, created_at"#,
    )
    .bind(company_id)
    .bind(stream_key)
    .bind(chain_head)
    .bind(event_count)
    .bind(prev_head)
    .bind(prev_id)
    .bind(key_id)
    .bind(signature_base64)
    .bind(created_by)
    .fetch_one(&mut *tx)
    .await?;

    // Verified inside the transaction and against the row's own server-assigned
    // created_at, so an unverifiable checkpoint never commits.
    verify_signed_event(
        &mut *tx,
        company_id,
        DOMAIN_LEDGER_CHECKPOINT,
        &checkpoint_signing_payload(stream_key, chain_head, event_count, prev_head),
        SignedEnvelope {
            key_id,
            signature_base64,
            recorded_at,
        },
    )
    .await?;

    tx.commit().await?;
    Ok(id)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StreamVerification {
    pub checkpoints: usize,
    pub head: Option<CheckpointHead>,
}

/// Re-verify a stream's whole checkpoint chain from the database alone.
///
/// This is the audit path: it trusts nothing that wrote the rows, re-deriving
/// each signed payload from stored columns and re-checking every signature and
/// every link.
pub async fn verify_stream(
    pool: &PgPool,
    company_id: Uuid,
    stream_key: &str,
) -> Result<StreamVerification, CheckpointError> {
    let rows = sqlx::query_as::<
        _,
        (
            Uuid,
            String,
            i64,
            Option<String>,
            Option<Uuid>,
            String,
            String,
            DateTime<Utc>,
        ),
    >(
        "SELECT id, chain_head, event_count, prev_chain_head, prev_checkpoint_id,
                signing_key_id, signature_base64, created_at
           FROM company_ledger_checkpoints
          WHERE company_id=$1 AND stream_key=$2
          ORDER BY event_count ASC",
    )
    .bind(company_id)
    .bind(stream_key)
    .fetch_all(pool)
    .await?;

    let mut expected_prev: Option<(Uuid, String)> = None;
    let mut head = None;

    for (
        id,
        chain_head,
        event_count,
        prev_chain_head,
        prev_checkpoint_id,
        key_id,
        signature,
        created_at,
    ) in &rows
    {
        match (&expected_prev, prev_chain_head, prev_checkpoint_id) {
            (None, Some(_), _) => {
                return Err(CheckpointError::ChainBroken(format!(
                    "checkpoint {id} claims a predecessor but is first in the stream"
                )));
            }
            (Some((expected_id, expected_head)), Some(claimed_head), Some(claimed_id)) => {
                if claimed_head != expected_head || claimed_id != expected_id {
                    return Err(CheckpointError::ChainBroken(format!(
                        "checkpoint {id} does not link its predecessor"
                    )));
                }
            }
            (Some(_), _, _) => {
                return Err(CheckpointError::ChainBroken(format!(
                    "checkpoint {id} is missing its predecessor link"
                )));
            }
            (None, None, _) => {}
        }

        verify_signed_event(
            pool,
            company_id,
            DOMAIN_LEDGER_CHECKPOINT,
            &checkpoint_signing_payload(
                stream_key,
                chain_head,
                *event_count,
                prev_chain_head.as_deref(),
            ),
            SignedEnvelope {
                key_id,
                signature_base64: signature,
                recorded_at: *created_at,
            },
        )
        .await
        .map_err(|e| {
            CheckpointError::ChainBroken(format!("checkpoint {id} failed verification: {e}"))
        })?;

        expected_prev = Some((*id, chain_head.clone()));
        head = Some(CheckpointHead {
            id: *id,
            chain_head: chain_head.clone(),
            event_count: *event_count,
        });
    }

    Ok(StreamVerification {
        checkpoints: rows.len(),
        head,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::company_os::event_signatures::{
        payload_digest, register_signing_key, signing_payload,
    };
    use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
    use ed25519_dalek::{Signer, SigningKey};

    struct Signerkit {
        company_id: Uuid,
        signing: SigningKey,
        key_id: String,
    }

    async fn signerkit(pool: &PgPool, slug: &str) -> Signerkit {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id",
        )
        .bind(slug)
        .fetch_one(pool)
        .await
        .expect("seed company");
        let signing = SigningKey::from_bytes(&[9u8; 32]);
        let public = BASE64.encode(signing.verifying_key().to_bytes());
        let (_, key_id) = register_signing_key(
            pool,
            company_id,
            "checkpointer",
            "service",
            None,
            &public,
            "test",
            None,
            None,
        )
        .await
        .expect("register checkpoint key");
        Signerkit {
            company_id,
            signing,
            key_id,
        }
    }

    fn sign(kit: &Signerkit, stream: &str, head: &str, count: i64, prev: Option<&str>) -> String {
        let payload = checkpoint_signing_payload(stream, head, count, prev);
        BASE64.encode(
            kit.signing
                .sign(&signing_payload(
                    DOMAIN_LEDGER_CHECKPOINT,
                    kit.company_id,
                    &payload_digest(&payload),
                ))
                .to_bytes(),
        )
    }

    async fn checkpoint(
        pool: &PgPool,
        kit: &Signerkit,
        stream: &str,
        head: &str,
        count: i64,
        prev: Option<&str>,
    ) -> Result<Uuid, CheckpointError> {
        let signature = sign(kit, stream, head, count, prev);
        record_checkpoint(
            pool,
            kit.company_id,
            stream,
            head,
            count,
            &kit.key_id,
            &signature,
            "test",
        )
        .await
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn a_checkpoint_chain_verifies_from_the_database_alone(pool: PgPool) {
        let kit = signerkit(&pool, "checkpoint-happy").await;
        checkpoint(&pool, &kit, "thread-a", "hash1", 10, None)
            .await
            .expect("first checkpoint");
        checkpoint(&pool, &kit, "thread-a", "hash2", 25, Some("hash1"))
            .await
            .expect("second checkpoint");
        checkpoint(&pool, &kit, "thread-a", "hash3", 40, Some("hash2"))
            .await
            .expect("third checkpoint");

        let verified = verify_stream(&pool, kit.company_id, "thread-a")
            .await
            .expect("the chain verifies");
        assert_eq!(verified.checkpoints, 3);
        assert_eq!(verified.head.unwrap().event_count, 40);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn truncation_is_refused(pool: PgPool) {
        // The attack per-entry signatures cannot see: the store loses entries,
        // and everything that remains still verifies.
        let kit = signerkit(&pool, "checkpoint-truncation").await;
        checkpoint(&pool, &kit, "thread-a", "hash1", 40, None)
            .await
            .expect("first checkpoint");

        let err = checkpoint(&pool, &kit, "thread-a", "hash2", 12, Some("hash1"))
            .await
            .expect_err("a shrinking ledger must be refused");
        let CheckpointError::Db(db) = err else {
            panic!("expected a database refusal, got {err}")
        };
        assert_eq!(
            db.as_database_error().and_then(|e| e.code()).as_deref(),
            Some("23514")
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn equivocation_at_the_same_height_is_refused(pool: PgPool) {
        // Two different histories presented at the same length.
        let kit = signerkit(&pool, "checkpoint-fork").await;
        checkpoint(&pool, &kit, "thread-a", "hash1", 10, None)
            .await
            .expect("first checkpoint");

        let err = checkpoint(&pool, &kit, "thread-a", "different-hash", 10, Some("hash1"))
            .await
            .expect_err("a second head at the same height must be refused");
        let CheckpointError::Db(db) = err else {
            panic!("expected a database refusal, got {err}")
        };
        assert_eq!(
            db.as_database_error().and_then(|e| e.code()).as_deref(),
            Some("23505"),
            "unique violation on (company, stream, event_count)"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn a_checkpoint_signed_for_a_stale_position_is_refused(pool: PgPool) {
        // The predecessor link is derived server-side, so signing against an
        // out-of-date head cannot produce a recordable checkpoint.
        let kit = signerkit(&pool, "checkpoint-stale").await;
        checkpoint(&pool, &kit, "thread-a", "hash1", 10, None)
            .await
            .expect("first checkpoint");

        let err = checkpoint(&pool, &kit, "thread-a", "hash2", 25, None)
            .await
            .expect_err("signing as if first must be refused");
        assert!(
            matches!(
                err,
                CheckpointError::Signature(SignatureError::BadSignature)
            ),
            "got {err}"
        );

        // And nothing was recorded.
        let verified = verify_stream(&pool, kit.company_id, "thread-a")
            .await
            .expect("chain still verifies");
        assert_eq!(verified.checkpoints, 1);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn a_forged_checkpoint_body_does_not_verify(pool: PgPool) {
        let kit = signerkit(&pool, "checkpoint-forged").await;
        let signature = sign(&kit, "thread-a", "hash1", 10, None);
        // Sign one head, submit another.
        let err = record_checkpoint(
            &pool,
            kit.company_id,
            "thread-a",
            "attacker-head",
            10,
            &kit.key_id,
            &signature,
            "test",
        )
        .await
        .expect_err("a substituted head must not verify");
        assert!(
            matches!(
                err,
                CheckpointError::Signature(SignatureError::BadSignature)
            ),
            "got {err}"
        );
        let verified = verify_stream(&pool, kit.company_id, "thread-a")
            .await
            .expect("verify");
        assert_eq!(verified.checkpoints, 0, "the rejected insert rolled back");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn checkpoints_are_append_only(pool: PgPool) {
        let kit = signerkit(&pool, "checkpoint-append-only").await;
        checkpoint(&pool, &kit, "thread-a", "hash1", 10, None)
            .await
            .expect("first checkpoint");

        // Rewriting a checkpoint would let the record of the record be edited.
        let update = sqlx::query(
            "UPDATE company_ledger_checkpoints SET chain_head='rewritten' WHERE company_id=$1",
        )
        .bind(kit.company_id)
        .execute(&pool)
        .await
        .expect_err("checkpoints must be append-only");
        assert_eq!(
            update.as_database_error().and_then(|e| e.code()).as_deref(),
            Some("23514")
        );

        let delete = sqlx::query("DELETE FROM company_ledger_checkpoints WHERE company_id=$1")
            .bind(kit.company_id)
            .execute(&pool)
            .await
            .expect_err("checkpoints must not be deletable");
        assert_eq!(
            delete.as_database_error().and_then(|e| e.code()).as_deref(),
            Some("23514")
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn streams_are_independent(pool: PgPool) {
        let kit = signerkit(&pool, "checkpoint-streams").await;
        checkpoint(&pool, &kit, "thread-a", "a1", 40, None)
            .await
            .expect("stream a");
        // A different stream starts fresh; the monotonicity rule is per-stream,
        // not global, or one busy thread would block every quiet one.
        checkpoint(&pool, &kit, "thread-b", "b1", 5, None)
            .await
            .expect("stream b is independent");

        assert_eq!(
            verify_stream(&pool, kit.company_id, "thread-a")
                .await
                .unwrap()
                .checkpoints,
            1
        );
        assert_eq!(
            verify_stream(&pool, kit.company_id, "thread-b")
                .await
                .unwrap()
                .checkpoints,
            1
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn stream_state_reads_the_live_chain_head(pool: PgPool) {
        // Binds this module to the store it checkpoints: if dialogue_store's
        // head stops advancing on append, checkpoints silently stop meaning
        // anything, and this is what would catch it.
        use hsm_core::dialogue_event::{
            DialogueEvent, DialogueEventId, DialogueEventPayload, ProviderRef, ThreadId,
        };
        use hsm_core::CompanyId;

        fn event(seq: u64, id: u128, parent: Option<u128>) -> DialogueEvent {
            let payload = if seq == 0 {
                DialogueEventPayload::Header {
                    thread_title: "t".into(),
                    created_by: "op".into(),
                    provider: ProviderRef {
                        provider: "anthropic".into(),
                        model: "claude-opus-4-8".into(),
                        credential_ref: None,
                    },
                }
            } else {
                DialogueEventPayload::UserMessage {
                    text: format!("m{seq}"),
                }
            };
            DialogueEvent::new(
                DialogueEventId::new(Uuid::from_u128(id)),
                parent.map(|p| DialogueEventId::new(Uuid::from_u128(p))),
                seq,
                1000 + seq,
                CompanyId::new(Uuid::from_u128(0xAA)),
                ThreadId::new(Uuid::from_u128(0xBB)),
                payload,
            )
        }

        let _ = &pool;
        let dir = tempfile::tempdir().expect("tempdir");
        let mut store = DialogueStore::open(dir.path()).expect("open store");

        let (head, count) = stream_state(&store);
        assert!(head.is_empty() && count == 0, "a fresh store has no head");

        store.append(&event(0, 1, None)).expect("append header");
        let (head_one, count_one) = stream_state(&store);
        assert_eq!(count_one, 1);
        assert!(!head_one.is_empty(), "appending must advance the head");

        store.append(&event(1, 2, Some(1))).expect("append message");
        let (head_two, count_two) = stream_state(&store);
        assert_eq!(count_two, 2);
        assert_ne!(head_one, head_two, "each append must move the head");
    }
}
