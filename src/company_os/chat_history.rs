//! Company-scoped companion (bot 1:1) transcripts.
//!
//! Raw turns live in the append-only `chat_thread_messages` transcript. Model
//! history comes from the thread's conversation memory (`chat_memory_store`),
//! the same OptChat summary tree AgentChat uses; this module no longer builds
//! the old extractive pairwise tree. Its stored nodes stay readable through
//! `zoom_summary` for ranges summarized before the cutover.

use serde::Serialize;
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use super::summary_tree::SUMMARY_ALGORITHM;
const MAX_USER_MESSAGE_BYTES: usize = 16 * 1024;
const MAX_ASSISTANT_MESSAGE_BYTES: usize = 128 * 1024;
const RECENT_TURN_COUNT: i64 = 8;
const RECENT_HISTORY_BYTES: usize = 8 * 1024;
const DISPLAY_HISTORY_BYTES: usize = 256 * 1024;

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
    /// `None` for a message written by an AgentChat bot turn on this thread.
    pub turn_id: Option<Uuid>,
    pub turn_seq: Option<i64>,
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
    level: i16,
    start_turn_seq: i64,
    end_turn_seq: i64,
}

/// The company identity row and stable internal user id of `actor`, as
/// companion (bot 1:1) threads key their owner. Idempotent.
pub(crate) async fn companion_owner(
    pool: &PgPool,
    company_id: Uuid,
    actor: &str,
) -> Result<(Uuid, Uuid), ChatHistoryError> {
    let (provider, provider_user_id) = crate::company_os::identity::parse_actor(actor);
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id).await?;
    let owner = sqlx::query_as::<_, (Uuid, Uuid)>(
        r#"INSERT INTO user_identities (company_id, provider, provider_user_id)
           VALUES ($1,$2,$3)
           ON CONFLICT (company_id, provider, provider_user_id) DO UPDATE
             SET updated_at=now()
           RETURNING id, internal_user_id"#,
    )
    .bind(company_id)
    .bind(provider)
    .bind(provider_user_id)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(owner)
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

    Ok(AppendedMessage {
        message_id,
        turn_id,
        turn_seq,
        role: role.to_string(),
        duplicate: false,
    })
}

/// Return the thread's recent and displayable messages. `summary_context` is
/// left empty for the caller to fill with the conversation memory view, which
/// covers the whole thread (the old keyword recall is gone; `_query` is kept
/// for wire compatibility).
pub async fn load_context(
    pool: &PgPool,
    company_id: Uuid,
    companion_user_id: Uuid,
    companion_agent_id: Uuid,
    thread_id: Uuid,
    _query: &str,
) -> Result<TranscriptContext, ChatHistoryError> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id).await?;
    let context = load_context_tx(
        &mut tx,
        company_id,
        companion_user_id,
        companion_agent_id,
        thread_id,
        _query,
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
    _query: &str,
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

    // Every user/assistant message of the thread, whichever surface wrote it
    // (Console companion turns carry turn ids; AgentChat bot turns do not).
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
                  WHERE thread_id=$1 AND role IN ('user','assistant')
                    AND COALESCE(created_at > public.company_retention_cutoff($3, 'messages'), TRUE)
                  ORDER BY created_at DESC, id DESC
                  LIMIT 160
             ) AS message
            ORDER BY message.created_at ASC, message.id ASC"#,
    )
    .bind(thread_id)
    .bind(&companion_name)
    .bind(company_id)
    .fetch_all(&mut **tx)
    .await?;
    let recent_count = usize::try_from(RECENT_TURN_COUNT * 2).unwrap_or(16);
    let recent = display_messages
        .iter()
        .skip(display_messages.len().saturating_sub(recent_count))
        .cloned()
        .collect::<Vec<_>>();
    let display_messages = fit_display_messages(display_messages);
    let messages = fit_recent_messages(recent);
    Ok(TranscriptContext {
        thread_id,
        max_turn_seq,
        // Filled by the caller from the thread's conversation memory view.
        summary_context: String::new(),
        summary_nodes_used: 0,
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
        r#"SELECT level, start_turn_seq, end_turn_seq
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

    async fn append_turns(
        pool: &PgPool,
        (company_id, agent_id, companion_user_id, thread_id): (Uuid, Uuid, Uuid, Uuid),
        turns: i64,
    ) {
        for turn in 1..=turns {
            let turn_id = Uuid::new_v4();
            for (role, text) in [("user", format!("question {turn}")), ("assistant", format!("answer {turn}"))] {
                append_message(
                    pool,
                    company_id,
                    companion_user_id,
                    agent_id,
                    thread_id,
                    turn_id,
                    role,
                    &text,
                    &format!("{role}-{turn}"),
                )
                .await
                .unwrap();
            }
        }
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn appends_no_longer_grow_the_extractive_tree_and_zoom_reads_the_transcript(pool: PgPool) {
        let seeded = seed(&pool).await;
        let (company_id, agent_id, companion_user_id, thread_id) = seeded;
        append_turns(&pool, seeded, 2).await;
        let nodes: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM chat_thread_summary_nodes WHERE thread_id=$1",
        )
        .bind(thread_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(nodes, 0, "the extractive tree is frozen");
        let zoom = zoom_summary(&pool, company_id, companion_user_id, agent_id, thread_id, 1, 2)
            .await
            .unwrap();
        assert_eq!(zoom.level, None);
        assert_eq!(zoom.messages.len(), 4);
        assert!(zoom.messages.iter().any(|m| m.role == "assistant" && m.content == "answer 2"));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn legacy_summary_nodes_still_expand_into_their_children(pool: PgPool) {
        let seeded = seed(&pool).await;
        let (company_id, agent_id, companion_user_id, thread_id) = seeded;
        append_turns(&pool, seeded, 4).await;
        // Nodes written by the retired extractive tree before the cutover.
        let mut children = Vec::new();
        for start in [1_i64, 3] {
            let id: Uuid = sqlx::query_scalar(
                r#"INSERT INTO chat_thread_summary_nodes(company_id, thread_id, level,
                       start_turn_seq, end_turn_seq, source_digest, summary_text, algorithm_version)
                   VALUES($1,$2,1,$3,$4,repeat('a',64),$5,'extractive-pairwise-v1') RETURNING id"#,
            )
            .bind(company_id)
            .bind(thread_id)
            .bind(start)
            .bind(start + 1)
            .bind(format!("turns {start}-{}", start + 1))
            .fetch_one(&pool)
            .await
            .unwrap();
            children.push(id);
        }
        sqlx::query(
            r#"INSERT INTO chat_thread_summary_nodes(company_id, thread_id, level, start_turn_seq,
                   end_turn_seq, left_child_id, right_child_id, source_digest, summary_text,
                   algorithm_version)
               VALUES($1,$2,2,1,4,$3,$4,repeat('b',64),'turns 1-4','extractive-pairwise-v1')"#,
        )
        .bind(company_id)
        .bind(thread_id)
        .bind(children[0])
        .bind(children[1])
        .execute(&pool)
        .await
        .unwrap();

        let zoom = zoom_summary(&pool, company_id, companion_user_id, agent_id, thread_id, 1, 4)
            .await
            .unwrap();
        assert_eq!(zoom.level, Some(2));
        assert_eq!(zoom.children.len(), 2);
        assert!(zoom.children.iter().any(|c| c.start_turn_seq == 3 && c.end_turn_seq == 4));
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
