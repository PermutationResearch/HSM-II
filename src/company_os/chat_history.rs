//! Company-scoped companion transcripts and bounded binary history composition.
//!
//! Raw turns live in the append-only `chat_thread_messages` transcript. Summary
//! nodes are extractive derived artifacts over aligned binary ranges; they do
//! not replace or mutate their source messages.

use serde::Serialize;
use sha2::{Digest, Sha256};
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use super::summary_tree::{
    digest_children, first_sentence_excerpt, summary_char_limit, truncate_utf8, SUMMARY_ALGORITHM,
};
const MAX_USER_MESSAGE_BYTES: usize = 16 * 1024;
const MAX_ASSISTANT_MESSAGE_BYTES: usize = 128 * 1024;
const RECENT_TURN_COUNT: i64 = 8;
const RECENT_HISTORY_BYTES: usize = 8 * 1024;
const DISPLAY_HISTORY_BYTES: usize = 256 * 1024;
const SUMMARY_CONTEXT_BYTES: usize = 6 * 1024;
const MAX_RECALL_BYTES: usize = 2 * 1024;
const SUMMARY_TREE_BYTES: usize = 3 * 1024;
const MAX_RECALL_MESSAGES: usize = 3;

#[derive(Debug)]
pub enum ChatHistoryError {
    NotFound,
    Invalid(&'static str),
    Conflict(&'static str),
    Database(sqlx::Error),
}

impl std::fmt::Display for ChatHistoryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotFound => write!(f, "companion thread not found for this user"),
            Self::Invalid(message) | Self::Conflict(message) => f.write_str(message),
            Self::Database(error) => write!(f, "{error}"),
        }
    }
}

impl From<sqlx::Error> for ChatHistoryError {
    fn from(error: sqlx::Error) -> Self {
        if matches!(&error, sqlx::Error::Database(db) if db.code().as_deref() == Some("23505")) {
            Self::Conflict("chat turn conflicts with an existing transcript entry")
        } else {
            Self::Database(error)
        }
    }
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct TranscriptMessage {
    pub message_id: Uuid,
    pub turn_id: Uuid,
    pub turn_seq: i64,
    pub role: String,
    pub actor: String,
    pub text: String,
    pub at: String,
}

#[derive(Debug, Serialize)]
pub struct TranscriptContext {
    pub thread_id: Uuid,
    pub max_turn_seq: i64,
    pub summary_context: String,
    pub summary_nodes_used: usize,
    pub messages: Vec<TranscriptMessage>,
    pub display_messages: Vec<TranscriptMessage>,
}

#[derive(Debug, Serialize)]
pub struct AppendedMessage {
    pub message_id: Uuid,
    pub turn_id: Uuid,
    pub turn_seq: i64,
    pub role: String,
    pub duplicate: bool,
}

#[derive(Debug, Serialize)]
pub struct SummaryZoom {
    pub start_turn_seq: i64,
    pub end_turn_seq: i64,
    /// `Some(level)` when a summary node covers the range; `None` when the
    /// range has no summary node yet and the raw transcript was returned.
    pub level: Option<i16>,
    /// The two child node summaries (present when `level > 1`).
    pub children: Vec<SummaryChildView>,
    /// The exact source messages (present for a leaf node or a raw fallback).
    pub messages: Vec<ZoomMessage>,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct SummaryChildView {
    pub level: i16,
    pub start_turn_seq: i64,
    pub end_turn_seq: i64,
    pub summary_text: String,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct ZoomMessage {
    pub turn_seq: i64,
    pub role: String,
    pub content: String,
}

#[derive(Debug, sqlx::FromRow)]
struct ExistingMessage {
    id: Uuid,
    turn_id: Option<Uuid>,
    turn_seq: Option<i64>,
    role: String,
    content: String,
}

#[derive(Debug, sqlx::FromRow)]
struct SummaryNode {
    id: Uuid,
    level: i16,
    start_turn_seq: i64,
    end_turn_seq: i64,
    source_digest: String,
    summary_text: String,
}

#[derive(Debug, sqlx::FromRow)]
struct RawSummaryMessage {
    id: Uuid,
    turn_seq: i64,
    role: String,
    content: String,
}

/// Create or resolve the single thread for a company user and roster companion.
pub async fn open_companion_thread(
    pool: &PgPool,
    company_id: Uuid,
    canonical_identity_id: Uuid,
    companion_user_id: Uuid,
    actor: &str,
    companion_agent_id: Uuid,
) -> Result<Uuid, ChatHistoryError> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id).await?;
    let thread_id = open_companion_thread_tx(
        &mut tx,
        company_id,
        canonical_identity_id,
        companion_user_id,
        actor,
        companion_agent_id,
    )
    .await?;
    tx.commit().await?;
    Ok(thread_id)
}

pub(crate) async fn open_companion_thread_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    canonical_identity_id: Uuid,
    companion_user_id: Uuid,
    actor: &str,
    companion_agent_id: Uuid,
) -> Result<Uuid, ChatHistoryError> {
    let companion_exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM company_agents WHERE company_id=$1 AND id=$2 AND status <> 'terminated')",
    )
    .bind(company_id)
    .bind(companion_agent_id)
    .fetch_one(&mut **tx)
    .await?;
    if !companion_exists {
        return Err(ChatHistoryError::NotFound);
    }

    let companion_key = companion_key(companion_agent_id);
    let thread_id = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO chat_threads(
               company_id, actor, canonical_user_id, companion_user_id, companion_key
           ) VALUES($1,$2,$3,$4,$5)
           ON CONFLICT(company_id, companion_user_id, companion_key)
             WHERE companion_user_id IS NOT NULL AND companion_key IS NOT NULL
           DO UPDATE SET updated_at=chat_threads.updated_at
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(actor)
    .bind(canonical_identity_id)
    .bind(companion_user_id)
    .bind(&companion_key)
    .fetch_one(&mut **tx)
    .await?;
    Ok(thread_id)
}

/// Append one human or companion message, serializing turn allocation on the
/// parent thread and making retries idempotent.
pub async fn append_message(
    pool: &PgPool,
    company_id: Uuid,
    companion_user_id: Uuid,
    companion_agent_id: Uuid,
    thread_id: Uuid,
    turn_id: Uuid,
    role: &str,
    content: &str,
    idempotency_key: &str,
) -> Result<AppendedMessage, ChatHistoryError> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id).await?;
    let appended = append_message_tx(
        &mut tx,
        company_id,
        companion_user_id,
        companion_agent_id,
        thread_id,
        turn_id,
        role,
        content,
        idempotency_key,
    )
    .await?;
    tx.commit().await?;
    Ok(appended)
}

pub(crate) async fn append_message_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    companion_user_id: Uuid,
    companion_agent_id: Uuid,
    thread_id: Uuid,
    turn_id: Uuid,
    role: &str,
    content: &str,
    idempotency_key: &str,
) -> Result<AppendedMessage, ChatHistoryError> {
    let role = role.trim();
    let content = content.trim();
    let idempotency_key = idempotency_key.trim();
    if role != "user" && role != "assistant" {
        return Err(ChatHistoryError::Invalid("role must be user or assistant"));
    }
    if content.is_empty() {
        return Err(ChatHistoryError::Invalid("message is required"));
    }
    let max_message_bytes = if role == "user" {
        MAX_USER_MESSAGE_BYTES
    } else {
        MAX_ASSISTANT_MESSAGE_BYTES
    };
    if content.len() > max_message_bytes {
        return Err(ChatHistoryError::Invalid(
            "message exceeds the transcript byte limit",
        ));
    }
    if idempotency_key.is_empty() || idempotency_key.len() > 200 {
        return Err(ChatHistoryError::Invalid(
            "idempotency_key must contain 1 to 200 bytes",
        ));
    }

    require_owned_thread(
        tx,
        company_id,
        companion_user_id,
        companion_agent_id,
        thread_id,
    )
    .await?;

    if let Some(existing) = sqlx::query_as::<_, ExistingMessage>(
        r#"SELECT id, turn_id, turn_seq, role, content
             FROM chat_thread_messages
            WHERE thread_id=$1 AND idempotency_key=$2"#,
    )
    .bind(thread_id)
    .bind(idempotency_key)
    .fetch_optional(&mut **tx)
    .await?
    {
        if existing.role != role || existing.content != content || existing.turn_id != Some(turn_id)
        {
            return Err(ChatHistoryError::Conflict(
                "idempotency_key is already bound to a different transcript message",
            ));
        }
        let turn_seq = existing.turn_seq.ok_or(ChatHistoryError::Conflict(
            "existing transcript message has no turn sequence",
        ))?;
        return Ok(AppendedMessage {
            message_id: existing.id,
            turn_id,
            turn_seq,
            role: role.to_string(),
            duplicate: true,
        });
    }

    let turn_seq = if role == "user" {
        sqlx::query_scalar::<_, i64>(
            r#"UPDATE chat_threads
                  SET next_turn_seq=next_turn_seq+1, updated_at=clock_timestamp()
                WHERE id=$1 AND company_id=$2 AND companion_user_id=$3 AND companion_key=$4
                RETURNING next_turn_seq"#,
        )
        .bind(thread_id)
        .bind(company_id)
        .bind(companion_user_id)
        .bind(companion_key(companion_agent_id))
        .fetch_optional(&mut **tx)
        .await?
        .ok_or(ChatHistoryError::NotFound)?
    } else {
        sqlx::query_scalar::<_, i64>(
            r#"SELECT turn_seq FROM chat_thread_messages
                WHERE thread_id=$1 AND turn_id=$2 AND role='user'
                LIMIT 1"#,
        )
        .bind(thread_id)
        .bind(turn_id)
        .fetch_optional(&mut **tx)
        .await?
        .ok_or(ChatHistoryError::Conflict(
            "assistant message must complete an existing user turn",
        ))?
    };

    let message_id = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO chat_thread_messages(
               thread_id, role, content, turn_id, turn_seq, idempotency_key
           ) VALUES($1,$2,$3,$4,$5,$6)
           RETURNING id"#,
    )
    .bind(thread_id)
    .bind(role)
    .bind(content)
    .bind(turn_id)
    .bind(turn_seq)
    .bind(idempotency_key)
    .fetch_one(&mut **tx)
    .await?;

    if role == "assistant" {
        append_pairwise_summaries_tx(tx, company_id, thread_id, turn_seq).await?;
    }
    Ok(AppendedMessage {
        message_id,
        turn_id,
        turn_seq,
        role: role.to_string(),
        duplicate: false,
    })
}

/// Return the recent verbatim turns, a bounded binary summary of older turns,
/// and a small exact-text recall set for the current operator query.
pub async fn load_context(
    pool: &PgPool,
    company_id: Uuid,
    companion_user_id: Uuid,
    companion_agent_id: Uuid,
    thread_id: Uuid,
    query: &str,
) -> Result<TranscriptContext, ChatHistoryError> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id).await?;
    let context = load_context_tx(
        &mut tx,
        company_id,
        companion_user_id,
        companion_agent_id,
        thread_id,
        query,
    )
    .await?;
    tx.commit().await?;
    Ok(context)
}

pub(crate) async fn load_context_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    companion_user_id: Uuid,
    companion_agent_id: Uuid,
    thread_id: Uuid,
    query: &str,
) -> Result<TranscriptContext, ChatHistoryError> {
    let companion_key = companion_key(companion_agent_id);
    let thread_state: Option<(i64, String)> = sqlx::query_as(
        r#"SELECT thread.next_turn_seq, agent.name
             FROM chat_threads AS thread
             JOIN company_agents AS agent
               ON agent.company_id=thread.company_id
              AND ('agent:' || agent.id::text)=thread.companion_key
            WHERE thread.id=$1 AND thread.company_id=$2
              AND thread.companion_user_id=$3 AND thread.companion_key=$4"#,
    )
    .bind(thread_id)
    .bind(company_id)
    .bind(companion_user_id)
    .bind(&companion_key)
    .fetch_optional(&mut **tx)
    .await?;
    let Some((max_turn_seq, companion_name)) = thread_state else {
        return Err(ChatHistoryError::NotFound);
    };

    let recent_start = (max_turn_seq - RECENT_TURN_COUNT + 1).max(1);
    let recent = sqlx::query_as::<_, TranscriptMessage>(
        r#"SELECT message.id AS message_id,
                  message.turn_id,
                  message.turn_seq,
                  message.role,
                  CASE WHEN message.role='user' THEN 'operator' ELSE $3 END AS actor,
                  message.content AS text,
                  message.created_at::text AS at
             FROM chat_thread_messages AS message
            WHERE message.thread_id=$1 AND message.turn_seq BETWEEN $2 AND $4
              AND message.role IN ('user','assistant')
              AND COALESCE(message.created_at > public.company_retention_cutoff($5, 'messages'), TRUE)
            ORDER BY message.turn_seq ASC,
                     CASE message.role WHEN 'user' THEN 0 ELSE 1 END,
                     message.created_at ASC, message.id ASC"#,
    )
    .bind(thread_id)
    .bind(recent_start)
    .bind(&companion_name)
    .bind(max_turn_seq)
    .bind(company_id)
    .fetch_all(&mut **tx)
    .await?;

    let display_messages = sqlx::query_as::<_, TranscriptMessage>(
        r#"SELECT message.id AS message_id,
                  message.turn_id,
                  message.turn_seq,
                  message.role,
                  CASE WHEN message.role='user' THEN 'operator' ELSE $2 END AS actor,
                  message.content AS text,
                  message.created_at::text AS at
             FROM (
                 SELECT * FROM chat_thread_messages
                  WHERE thread_id=$1 AND turn_seq IS NOT NULL
                    AND role IN ('user','assistant')
                    AND COALESCE(created_at > public.company_retention_cutoff($3, 'messages'), TRUE)
                  ORDER BY turn_seq DESC,
                           CASE role WHEN 'assistant' THEN 0 ELSE 1 END,
                           created_at DESC, id DESC
                  LIMIT 160
             ) AS message
            ORDER BY message.turn_seq ASC,
                     CASE message.role WHEN 'user' THEN 0 ELSE 1 END,
                     message.created_at ASC, message.id ASC"#,
    )
    .bind(thread_id)
    .bind(&companion_name)
    .bind(company_id)
    .fetch_all(&mut **tx)
    .await?;
    let display_messages = fit_display_messages(display_messages);

    let messages = fit_recent_messages(recent);
    let mut summary_context =
        load_binary_summary_context(tx, company_id, thread_id, recent_start - 1).await?;
    append_recalled_messages(
        tx,
        company_id,
        thread_id,
        recent_start,
        query,
        &mut summary_context,
    )
    .await?;
    let summary_nodes_used = summary_context.matches("[summary turns ").count();
    Ok(TranscriptContext {
        thread_id,
        max_turn_seq,
        summary_context,
        summary_nodes_used,
        messages,
        display_messages,
    })
}

/// Expand one summary node back toward its source. A leaf (level 1) yields the
/// exact user/assistant messages it compressed; a higher node yields its two
/// child summaries so the caller can zoom again. A range with no summary node
/// yet falls back to the authoritative raw transcript.
pub async fn zoom_summary(
    pool: &PgPool,
    company_id: Uuid,
    companion_user_id: Uuid,
    companion_agent_id: Uuid,
    thread_id: Uuid,
    start_turn_seq: i64,
    end_turn_seq: i64,
) -> Result<SummaryZoom, ChatHistoryError> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id).await?;
    let zoom = zoom_summary_tx(
        &mut tx,
        company_id,
        companion_user_id,
        companion_agent_id,
        thread_id,
        start_turn_seq,
        end_turn_seq,
    )
    .await?;
    tx.commit().await?;
    Ok(zoom)
}

pub(crate) async fn zoom_summary_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    companion_user_id: Uuid,
    companion_agent_id: Uuid,
    thread_id: Uuid,
    start_turn_seq: i64,
    end_turn_seq: i64,
) -> Result<SummaryZoom, ChatHistoryError> {
    require_owned_thread(
        tx,
        company_id,
        companion_user_id,
        companion_agent_id,
        thread_id,
    )
    .await?;

    let node = sqlx::query_as::<_, SummaryNode>(
        r#"SELECT id, level, start_turn_seq, end_turn_seq, source_digest, summary_text
             FROM chat_thread_summary_nodes
            WHERE company_id=$1 AND thread_id=$2 AND start_turn_seq=$3 AND end_turn_seq=$4
              AND algorithm_version=$5
              AND COALESCE(created_at > public.company_retention_cutoff(company_id, 'messages'), TRUE)"#,
    )
    .bind(company_id)
    .bind(thread_id)
    .bind(start_turn_seq)
    .bind(end_turn_seq)
    .bind(SUMMARY_ALGORITHM)
    .fetch_optional(&mut **tx)
    .await?;

    let Some(node) = node else {
        // No summary node covers this range yet (legacy or still-incomplete).
        // The raw transcript is authoritative, so return the exact messages.
        let messages =
            load_raw_range(tx, company_id, thread_id, start_turn_seq, end_turn_seq).await?;
        return Ok(SummaryZoom {
            start_turn_seq,
            end_turn_seq,
            level: None,
            children: Vec::new(),
            messages,
        });
    };

    if node.level > 1 {
        let half = (node.end_turn_seq - node.start_turn_seq + 1) / 2;
        let left_start = node.start_turn_seq;
        let right_start = left_start + half;
        let children = sqlx::query_as::<_, SummaryChildView>(
            r#"SELECT level, start_turn_seq, end_turn_seq, summary_text
                 FROM chat_thread_summary_nodes
                WHERE company_id=$1 AND thread_id=$2 AND level=$3
                  AND start_turn_seq IN ($4, $5)
                  AND COALESCE(created_at > public.company_retention_cutoff(company_id, 'messages'), TRUE)
                ORDER BY start_turn_seq ASC"#,
        )
        .bind(company_id)
        .bind(thread_id)
        .bind(node.level - 1)
        .bind(left_start)
        .bind(right_start)
        .fetch_all(&mut **tx)
        .await?;
        Ok(SummaryZoom {
            start_turn_seq,
            end_turn_seq,
            level: Some(node.level),
            children,
            messages: Vec::new(),
        })
    } else {
        let messages =
            load_raw_range(tx, company_id, thread_id, start_turn_seq, end_turn_seq).await?;
        Ok(SummaryZoom {
            start_turn_seq,
            end_turn_seq,
            level: Some(node.level),
            children: Vec::new(),
            messages,
        })
    }
}

async fn load_raw_range(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    thread_id: Uuid,
    start_turn_seq: i64,
    end_turn_seq: i64,
) -> Result<Vec<ZoomMessage>, ChatHistoryError> {
    Ok(sqlx::query_as::<_, ZoomMessage>(
        r#"SELECT turn_seq, role, content
             FROM chat_thread_messages
            WHERE thread_id=$1 AND turn_seq BETWEEN $2 AND $3
              AND role IN ('user','assistant')
              AND COALESCE(created_at > public.company_retention_cutoff($4, 'messages'), TRUE)
            ORDER BY turn_seq, CASE role WHEN 'user' THEN 0 ELSE 1 END, created_at, id"#,
    )
    .bind(thread_id)
    .bind(start_turn_seq)
    .bind(end_turn_seq)
    .bind(company_id)
    .fetch_all(&mut **tx)
    .await?)
}

async fn require_owned_thread(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    companion_user_id: Uuid,
    companion_agent_id: Uuid,
    thread_id: Uuid,
) -> Result<(), ChatHistoryError> {
    let owned = sqlx::query_scalar::<_, Uuid>(
        r#"SELECT id FROM chat_threads
            WHERE id=$1 AND company_id=$2 AND companion_user_id=$3 AND companion_key=$4
            FOR UPDATE"#,
    )
    .bind(thread_id)
    .bind(company_id)
    .bind(companion_user_id)
    .bind(companion_key(companion_agent_id))
    .fetch_optional(&mut **tx)
    .await?;
    owned.map(|_| ()).ok_or(ChatHistoryError::NotFound)
}

async fn append_pairwise_summaries_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    thread_id: Uuid,
    completed_turn_seq: i64,
) -> Result<(), ChatHistoryError> {
    for level in 1_i16..=32 {
        let span = 1_i64 << level;
        // A reply can finish after a later turn. Try the aligned range that
        // contains this newly completed turn so a previously incomplete pair
        // (for example turns 1-2) is summarized as soon as its last reply lands.
        let remainder = completed_turn_seq % span;
        let end_turn_seq = if remainder == 0 {
            completed_turn_seq
        } else {
            let Some(end) = completed_turn_seq.checked_add(span - remainder) else {
                break;
            };
            end
        };
        let start_turn_seq = end_turn_seq - span + 1;
        let (summary_text, source_digest, left_child_id, right_child_id) = if level == 1 {
            let source = sqlx::query_as::<_, RawSummaryMessage>(
                r#"SELECT id, turn_seq, role, content
                     FROM chat_thread_messages
                    WHERE thread_id=$1 AND turn_seq BETWEEN $2 AND $3
                      AND role IN ('user','assistant')
                    ORDER BY turn_seq,
                             CASE role WHEN 'user' THEN 0 ELSE 1 END,
                             created_at, id"#,
            )
            .bind(thread_id)
            .bind(start_turn_seq)
            .bind(end_turn_seq)
            .fetch_all(&mut **tx)
            .await?;
            if source.len() != 4 {
                break;
            }
            let digest = digest_raw_messages(&source);
            let summary = summarize_raw_pair(start_turn_seq, &source);
            (summary, digest, None, None)
        } else {
            let half = span / 2;
            let left_start = start_turn_seq;
            let left_end = left_start + half - 1;
            let right_start = left_end + 1;
            let left = sqlx::query_as::<_, SummaryNode>(
                r#"SELECT id, level, start_turn_seq, end_turn_seq, source_digest, summary_text
                     FROM chat_thread_summary_nodes
                    WHERE company_id=$1 AND thread_id=$2 AND level=$3
                      AND start_turn_seq=$4 AND end_turn_seq=$5
                      AND algorithm_version=$6"#,
            )
            .bind(company_id)
            .bind(thread_id)
            .bind(level - 1)
            .bind(left_start)
            .bind(left_end)
            .bind(SUMMARY_ALGORITHM)
            .fetch_optional(&mut **tx)
            .await?;
            let right = sqlx::query_as::<_, SummaryNode>(
                r#"SELECT id, level, start_turn_seq, end_turn_seq, source_digest, summary_text
                     FROM chat_thread_summary_nodes
                    WHERE company_id=$1 AND thread_id=$2 AND level=$3
                      AND start_turn_seq=$4 AND end_turn_seq=$5
                      AND algorithm_version=$6"#,
            )
            .bind(company_id)
            .bind(thread_id)
            .bind(level - 1)
            .bind(right_start)
            .bind(end_turn_seq)
            .bind(SUMMARY_ALGORITHM)
            .fetch_optional(&mut **tx)
            .await?;
            let (Some(left), Some(right)) = (left, right) else {
                break;
            };
            let digest =
                digest_children(left.id, &left.source_digest, right.id, &right.source_digest);
            let summary = summarize_child_pair(start_turn_seq, end_turn_seq, level, &left, &right);
            (summary, digest, Some(left.id), Some(right.id))
        };

        sqlx::query(
            r#"INSERT INTO chat_thread_summary_nodes(
                   company_id, thread_id, level, start_turn_seq, end_turn_seq,
                   left_child_id, right_child_id, source_digest, summary_text, algorithm_version
               ) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10)
               ON CONFLICT DO NOTHING"#,
        )
        .bind(company_id)
        .bind(thread_id)
        .bind(level)
        .bind(start_turn_seq)
        .bind(end_turn_seq)
        .bind(left_child_id)
        .bind(right_child_id)
        .bind(source_digest)
        .bind(summary_text)
        .bind(SUMMARY_ALGORITHM)
        .execute(&mut **tx)
        .await?;
    }
    Ok(())
}

async fn load_binary_summary_context(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    thread_id: Uuid,
    old_end_turn_seq: i64,
) -> Result<String, ChatHistoryError> {
    if old_end_turn_seq <= 0 {
        return Ok(String::new());
    }
    let mut selected = Vec::new();
    let mut cursor = old_end_turn_seq;
    let mut used_bytes = 0usize;
    while cursor > 0 {
        let candidate = sqlx::query_as::<_, SummaryNode>(
            r#"SELECT id, level, start_turn_seq, end_turn_seq, source_digest, summary_text
                 FROM chat_thread_summary_nodes
                WHERE company_id=$1 AND thread_id=$2 AND end_turn_seq=$3
                  AND start_turn_seq <= $3 AND algorithm_version=$4
                  AND COALESCE(created_at > public.company_retention_cutoff(company_id, 'messages'), TRUE)
                ORDER BY level DESC, start_turn_seq ASC
                LIMIT 1"#,
        )
        .bind(company_id)
        .bind(thread_id)
        .bind(cursor)
        .bind(SUMMARY_ALGORITHM)
        .fetch_optional(&mut **tx)
        .await?;
        if let Some(node) = candidate {
            let line = format!(
                "[summary turns {}-{}; level {}] {}",
                node.start_turn_seq, node.end_turn_seq, node.level, node.summary_text
            );
            if used_bytes + line.len() > SUMMARY_TREE_BYTES && !selected.is_empty() {
                break;
            }
            used_bytes += line.len();
            selected.push(line);
            cursor = node.start_turn_seq - 1;
            continue;
        }

        // Legacy/imported or still-incomplete ranges remain retrievable as raw
        // messages. Include only a tiny extractive fallback at the edge.
        let fallback = sqlx::query_as::<_, RawSummaryMessage>(
            r#"SELECT id, turn_seq, role, content FROM chat_thread_messages
                WHERE thread_id=$1 AND turn_seq=$2 AND role IN ('user','assistant')
                  AND COALESCE(created_at > public.company_retention_cutoff($3, 'messages'), TRUE)
                ORDER BY CASE role WHEN 'user' THEN 0 ELSE 1 END, created_at, id"#,
        )
        .bind(thread_id)
        .bind(cursor)
        .bind(company_id)
        .fetch_all(&mut **tx)
        .await?;
        if !fallback.is_empty() {
            let line = summarize_raw_messages(cursor, cursor, &fallback);
            let line = format!("[older turn {cursor}; raw summary fallback] {line}");
            if used_bytes + line.len() > SUMMARY_TREE_BYTES && !selected.is_empty() {
                break;
            }
            used_bytes += line.len();
            selected.push(line);
        }
        cursor -= 1;
    }
    selected.reverse();
    if selected.is_empty() {
        return Ok(String::new());
    }
    let mut context = String::from(
        "## Earlier companion history\nThese are progressively compressed, source-linked summaries. They may omit details; exact original turns remain in the Company OS transcript. Use the retrieved excerpts below when they match the current question.\n\n",
    );
    context.push_str(&selected.join("\n\n"));
    Ok(truncate_utf8(&context, SUMMARY_CONTEXT_BYTES))
}

async fn append_recalled_messages(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    thread_id: Uuid,
    recent_start: i64,
    query: &str,
    summary_context: &mut String,
) -> Result<(), ChatHistoryError> {
    let query = truncate_utf8(query.trim(), 1000);
    if query.split_whitespace().count() < 2 || recent_start <= 1 {
        return Ok(());
    }
    let recalled = sqlx::query_as::<_, RawSummaryMessage>(
        r#"SELECT message.id, message.turn_seq, message.role, message.content
             FROM chat_thread_messages AS message
            WHERE message.thread_id=$1 AND message.turn_seq < $2
              AND message.role IN ('user','assistant')
              AND COALESCE(message.created_at > public.company_retention_cutoff($5, 'messages'), TRUE)
              AND to_tsvector('simple', message.content) @@ websearch_to_tsquery('simple', $3)
            ORDER BY ts_rank_cd(
                         to_tsvector('simple', message.content),
                         websearch_to_tsquery('simple', $3)
                     ) DESC,
                     message.turn_seq DESC, message.id DESC
            LIMIT $4"#,
    )
    .bind(thread_id)
    .bind(recent_start)
    .bind(&query)
    .bind(MAX_RECALL_MESSAGES as i64)
    .bind(company_id)
    .fetch_all(&mut **tx)
    .await?;
    if recalled.is_empty() {
        return Ok(());
    }

    let mut block = String::from("\n\n### Exact older transcript matches\n");
    for message in recalled {
        let actor = if message.role == "user" {
            "operator"
        } else {
            "companion"
        };
        let line = format!(
            "\n- Turn {} ({actor}): {}",
            message.turn_seq,
            truncate_utf8(&message.content, 700)
        );
        if block.len() + line.len() > MAX_RECALL_BYTES && block.len() > 32 {
            break;
        }
        block.push_str(&line);
    }
    if summary_context.len() + block.len() <= SUMMARY_CONTEXT_BYTES {
        summary_context.push_str(&block);
    }
    Ok(())
}

fn fit_recent_messages(messages: Vec<TranscriptMessage>) -> Vec<TranscriptMessage> {
    let mut selected = Vec::new();
    let mut used = 0usize;
    for message in messages.into_iter().rev() {
        let size = message.text.len();
        if used + size > RECENT_HISTORY_BYTES {
            if selected.is_empty() && message.role == "user" {
                selected.push(message);
            }
            break;
        }
        used += size;
        selected.push(message);
    }
    selected.reverse();
    selected
}

fn fit_display_messages(messages: Vec<TranscriptMessage>) -> Vec<TranscriptMessage> {
    let mut selected = Vec::new();
    let mut used = 0usize;
    for message in messages.into_iter().rev() {
        let size = message.text.len();
        if used + size > DISPLAY_HISTORY_BYTES {
            break;
        }
        used += size;
        selected.push(message);
    }
    selected.reverse();
    selected
}

fn summarize_raw_pair(start_turn_seq: i64, messages: &[RawSummaryMessage]) -> String {
    summarize_raw_messages(start_turn_seq, start_turn_seq + 1, messages)
}

fn summarize_raw_messages(
    start_turn_seq: i64,
    end_turn_seq: i64,
    messages: &[RawSummaryMessage],
) -> String {
    let mut lines = Vec::new();
    for message in messages {
        let actor = if message.role == "user" {
            "operator"
        } else {
            "companion"
        };
        lines.push(format!(
            "turn {} {actor}: {}",
            message.turn_seq,
            first_sentence_excerpt(&message.content, 260)
        ));
    }
    truncate_utf8(
        &format!(
            "Turns {start_turn_seq}-{end_turn_seq}: {}",
            lines.join("; ")
        ),
        summary_char_limit(1),
    )
}

fn summarize_child_pair(
    start_turn_seq: i64,
    end_turn_seq: i64,
    level: i16,
    left: &SummaryNode,
    right: &SummaryNode,
) -> String {
    let budget = summary_char_limit(level);
    let child_budget = budget.saturating_sub(80) / 2;
    let left_text = truncate_utf8(&left.summary_text, child_budget);
    let right_text = truncate_utf8(&right.summary_text, child_budget);
    truncate_utf8(
        &format!(
            "Turns {start_turn_seq}-{end_turn_seq}: earlier [{}-{}] {}; later [{}-{}] {}",
            left.start_turn_seq,
            left.end_turn_seq,
            left_text,
            right.start_turn_seq,
            right.end_turn_seq,
            right_text
        ),
        budget,
    )
}

fn digest_raw_messages(messages: &[RawSummaryMessage]) -> String {
    let mut digest = Sha256::new();
    digest.update(SUMMARY_ALGORITHM.as_bytes());
    for message in messages {
        digest.update(message.id.as_bytes());
        digest.update(message.turn_seq.to_be_bytes());
        digest.update((message.role.len() as u64).to_be_bytes());
        digest.update(message.role.as_bytes());
        digest.update((message.content.len() as u64).to_be_bytes());
        digest.update(message.content.as_bytes());
    }
    format!("{:x}", digest.finalize())
}

fn companion_key(companion_agent_id: Uuid) -> String {
    format!("agent:{companion_agent_id}")
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn seed(pool: &PgPool) -> (Uuid, Uuid, Uuid, Uuid) {
        let company_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO companies (slug, display_name, hsmii_home, metadata)
               VALUES ($1, 'Zoom Co', '/tmp/chat-history', '{}')
               RETURNING id"#,
        )
        .bind(format!("zoom-{}", Uuid::new_v4()))
        .fetch_one(pool)
        .await
        .expect("company");

        let agent_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id, name, role, status) \
             VALUES($1, 'companion', 'worker', 'active') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .expect("agent");

        let (identity_id, companion_user_id): (Uuid, Uuid) = sqlx::query_as(
            r#"INSERT INTO user_identities(company_id, provider, provider_user_id)
               VALUES($1, 'test', $2) RETURNING id, internal_user_id"#,
        )
        .bind(company_id)
        .bind(format!("user-{}", Uuid::new_v4()))
        .fetch_one(pool)
        .await
        .expect("identity");

        let thread_id = open_companion_thread(
            pool,
            company_id,
            identity_id,
            companion_user_id,
            "tester",
            agent_id,
        )
        .await
        .expect("thread");

        (company_id, agent_id, companion_user_id, thread_id)
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn zoom_recovers_exact_messages_from_a_leaf_summary(pool: PgPool) {
        let (company_id, agent_id, companion_user_id, thread_id) = seed(&pool).await;

        let turn_a = Uuid::new_v4();
        let turn_b = Uuid::new_v4();
        append_message(
            &pool,
            company_id,
            companion_user_id,
            agent_id,
            thread_id,
            turn_a,
            "user",
            "what is due Friday?",
            "seed-1",
        )
        .await
        .unwrap();
        append_message(
            &pool,
            company_id,
            companion_user_id,
            agent_id,
            thread_id,
            turn_a,
            "assistant",
            "the Dupont invoice",
            "seed-2",
        )
        .await
        .unwrap();
        append_message(
            &pool,
            company_id,
            companion_user_id,
            agent_id,
            thread_id,
            turn_b,
            "user",
            "who owns it?",
            "seed-3",
        )
        .await
        .unwrap();
        append_message(
            &pool,
            company_id,
            companion_user_id,
            agent_id,
            thread_id,
            turn_b,
            "assistant",
            "finance",
            "seed-4",
        )
        .await
        .unwrap();

        let zoom = zoom_summary(
            &pool,
            company_id,
            companion_user_id,
            agent_id,
            thread_id,
            1,
            2,
        )
        .await
        .unwrap();
        assert_eq!(zoom.level, Some(1));
        assert!(zoom.children.is_empty());
        assert_eq!(zoom.messages.len(), 4);
        assert!(zoom
            .messages
            .iter()
            .any(|m| m.role == "user" && m.content == "what is due Friday?"));
        assert!(zoom
            .messages
            .iter()
            .any(|m| m.role == "assistant" && m.content == "finance"));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn zoom_returns_children_for_a_higher_level_node(pool: PgPool) {
        let (company_id, agent_id, companion_user_id, thread_id) = seed(&pool).await;

        for turn in 1..=4_i64 {
            let turn_id = Uuid::new_v4();
            append_message(
                &pool,
                company_id,
                companion_user_id,
                agent_id,
                thread_id,
                turn_id,
                "user",
                &format!("question {turn}"),
                &format!("u-{turn}"),
            )
            .await
            .unwrap();
            append_message(
                &pool,
                company_id,
                companion_user_id,
                agent_id,
                thread_id,
                turn_id,
                "assistant",
                &format!("answer {turn}"),
                &format!("a-{turn}"),
            )
            .await
            .unwrap();
        }

        let zoom = zoom_summary(
            &pool,
            company_id,
            companion_user_id,
            agent_id,
            thread_id,
            1,
            4,
        )
        .await
        .unwrap();
        assert_eq!(zoom.level, Some(2));
        assert_eq!(zoom.children.len(), 2);
        assert!(zoom
            .children
            .iter()
            .any(|c| c.start_turn_seq == 1 && c.end_turn_seq == 2));
        assert!(zoom
            .children
            .iter()
            .any(|c| c.start_turn_seq == 3 && c.end_turn_seq == 4));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn zoom_falls_back_to_raw_transcript_when_no_node_exists(pool: PgPool) {
        let (company_id, agent_id, companion_user_id, thread_id) = seed(&pool).await;

        // A lone user turn has no completed pair, so no summary node exists;
        // the range must still resolve to the exact raw message.
        let turn_id = Uuid::new_v4();
        append_message(
            &pool,
            company_id,
            companion_user_id,
            agent_id,
            thread_id,
            turn_id,
            "user",
            "solo question",
            "solo-1",
        )
        .await
        .unwrap();

        let zoom = zoom_summary(
            &pool,
            company_id,
            companion_user_id,
            agent_id,
            thread_id,
            1,
            1,
        )
        .await
        .unwrap();
        assert_eq!(zoom.level, None);
        assert_eq!(zoom.messages.len(), 1);
        assert_eq!(zoom.messages[0].content, "solo question");
    }
}
