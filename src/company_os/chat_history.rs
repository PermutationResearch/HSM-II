//! Company-scoped companion transcripts and bounded binary history composition.
//!
//! Raw turns live in the append-only `chat_thread_messages` transcript. Summary
//! nodes are derived artifacts over aligned binary ranges (see
//! [`super::summary_tree`]); they do not replace or mutate their source
//! messages. Context assembly keeps recent turns verbatim and covers every
//! older turn with progressively coarser nodes inside a fixed byte budget, and
//! an agent can zoom back into any covered range through
//! `company_chat_history_zoom`.

use serde::Serialize;
use sha2::{Digest, Sha256};
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use super::summary_tree::{
    compress_summary, cover_len, digest_children, fit_cover, leaf_summary, merge_summaries,
    summarize_units, summary_byte_limit, truncate_utf8, CoverLine, SUMMARY_ALGORITHM,
};
const MAX_USER_MESSAGE_BYTES: usize = 16 * 1024;
const MAX_ASSISTANT_MESSAGE_BYTES: usize = 128 * 1024;
const RECENT_TURN_COUNT: i64 = 8;
const RECENT_HISTORY_BYTES: usize = 8 * 1024;
const DISPLAY_HISTORY_BYTES: usize = 256 * 1024;
const SUMMARY_CONTEXT_BYTES: usize = 6 * 1024;
const MAX_RECALL_BYTES: usize = 2 * 1024;
const SUMMARY_TREE_BYTES: usize = 3 * 1024;
/// Default number of exact older messages recalled into the context.
pub const DEFAULT_RECALL_LIMIT: usize = 3;
/// Upper bound for a caller-chosen recall limit in the assembled context.
pub const MAX_CONTEXT_RECALL_LIMIT: usize = 10;
/// Upper bound for an explicit history search through the zoom surface.
pub const MAX_SEARCH_LIMIT: usize = 20;
/// Coarse cover pieces walked before the remaining oldest range is named by a
/// single header-only line (legacy, never-summarized transcripts).
const MAX_COVER_PIECES: usize = 48;
/// Recent-first node splits attempted while the cover still fits its budget.
const MAX_COVER_SPLITS: usize = 32;
/// Turns read per raw (unsummarized) gap line.
const RAW_GAP_TURNS: i64 = 64;
/// Raw turns a zoom returns for a range that no summary node covers.
const MAX_RAW_ZOOM_TURNS: i64 = 8;
/// Per-message cap on a raw (non-leaf) zoom; leaf zooms return exact text.
const MAX_RAW_ZOOM_MESSAGE_BYTES: usize = 16 * 1024;
const MAX_THREAD_LIST: i64 = 50;
const OVERVIEW_NODE_BYTES: usize = 800;
const RECALL_EXCERPT_BYTES: usize = 700;

/// Visibility of a summary node aliased `node`: its oldest SOURCE turn must
/// still be inside the company's message retention window, and no reclaim
/// may have passed it. A node's own `created_at` is irrelevant.
macro_rules! visible_node {
    () => {
        r#" COALESCE(node.source_oldest_at > public.company_retention_cutoff(node.company_id, 'messages'), TRUE)
            AND NOT EXISTS (
                SELECT 1 FROM public.governance_events_stored retention
                 WHERE retention.company_id = node.company_id
                   AND retention.action = 'retention_reclaimed'
                   AND retention.payload->>'subject_type' = 'messages'
                   AND node.source_oldest_at <= (retention.payload->>'cutoff')::timestamptz
            ) "#
    };
}

macro_rules! node_columns {
    () => {
        r#" node.id, node.level, node.start_turn_seq, node.end_turn_seq, node.source_digest,
            node.summary_text, node.left_child_id, node.right_child_id "#
    };
}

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
            Self::NotFound => write!(f, "companion thread not found for this principal"),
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

/// Who is reading a companion thread. Every read path resolves the thread
/// through this boundary; a thread outside it is indistinguishable from a
/// missing one.
#[derive(Clone, Copy, Debug)]
pub enum HistoryReader {
    /// The human owner talking to one companion (the Console route).
    Owner {
        companion_user_id: Uuid,
        companion_agent_id: Uuid,
    },
    /// A company agent reading the conversations it is the companion in.
    Companion { agent_id: Uuid },
    /// A human principal reading their own conversations with any companion.
    Human { companion_user_id: Uuid },
}

impl HistoryReader {
    /// SQL predicate over `thread` with `$1` = company id and `$2`/`$3` bound
    /// from [`Self::bind_args`]. Each arm references both parameters so the
    /// placeholder numbering stays fixed.
    fn predicate(self) -> &'static str {
        match self {
            Self::Owner { .. } => {
                "thread.company_id=$1 AND thread.companion_user_id=$2 AND thread.companion_key=$3"
            }
            Self::Companion { .. } => {
                "thread.company_id=$1 AND thread.companion_key=$3 AND thread.companion_user_id IS NOT NULL AND $2::uuid IS NULL"
            }
            Self::Human { .. } => {
                "thread.company_id=$1 AND thread.companion_user_id=$2 AND thread.companion_key IS NOT NULL AND $3::text IS NULL"
            }
        }
    }

    fn bind_args(self) -> (Option<Uuid>, Option<String>) {
        match self {
            Self::Owner {
                companion_user_id,
                companion_agent_id,
            } => (
                Some(companion_user_id),
                Some(companion_key(companion_agent_id)),
            ),
            Self::Companion { agent_id } => (None, Some(companion_key(agent_id))),
            Self::Human { companion_user_id } => (Some(companion_user_id), None),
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

/// What to expand.
#[derive(Clone, Copy, Debug)]
pub enum ZoomTarget {
    Node(Uuid),
    Range {
        start_turn_seq: i64,
        end_turn_seq: i64,
    },
}

#[derive(Debug, Serialize)]
pub struct SummaryZoom {
    pub thread_id: Uuid,
    pub start_turn_seq: i64,
    pub end_turn_seq: i64,
    /// The node that exactly covers the range, when one is visible.
    pub node_id: Option<Uuid>,
    /// `Some(level)` when a summary node covers the range; `None` when the
    /// range is answered from finer nodes or the raw transcript.
    pub level: Option<i16>,
    pub summary_text: Option<String>,
    /// Finer nodes to zoom into next: the two children of a higher node, or a
    /// contiguous cover of a range that no single node spans.
    pub children: Vec<SummaryChildView>,
    /// Ranges inside the request that no visible node covers (unsummarized
    /// or past retention). Zoom into them to read whatever raw turns remain.
    pub uncovered: Vec<TurnRange>,
    /// Exact source messages: a leaf's turns, or a short raw range.
    pub messages: Vec<ZoomMessage>,
    /// True when a raw message was cut to the per-message byte cap.
    pub truncated: bool,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
pub struct TurnRange {
    pub start_turn_seq: i64,
    pub end_turn_seq: i64,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct SummaryChildView {
    pub node_id: Uuid,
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

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct ReadableThread {
    pub thread_id: Uuid,
    pub companion_agent_id: Option<String>,
    pub max_turn_seq: i64,
    pub updated_at: String,
}

#[derive(Debug, Serialize)]
pub struct RecallHit {
    pub turn_seq: i64,
    pub role: String,
    pub excerpt: String,
}

#[derive(Debug, sqlx::FromRow)]
struct ExistingMessage {
    id: Uuid,
    turn_id: Option<Uuid>,
    turn_seq: Option<i64>,
    role: String,
    content: String,
}

#[derive(Debug, Clone, sqlx::FromRow)]
struct SummaryNode {
    id: Uuid,
    level: i16,
    start_turn_seq: i64,
    end_turn_seq: i64,
    source_digest: String,
    summary_text: String,
    left_child_id: Option<Uuid>,
    right_child_id: Option<Uuid>,
}

#[derive(Debug, sqlx::FromRow)]
struct RawSummaryMessage {
    id: Uuid,
    turn_seq: i64,
    role: String,
    content: String,
}

/// Resolve an existing actor identity within its company, without creating
/// identity or companion authority during an ownership check.
pub(crate) async fn companion_owner(
    pool: &PgPool,
    company_id: Uuid,
    actor: &str,
) -> Result<(Uuid, Uuid), ChatHistoryError> {
    let (provider, provider_user_id) = super::identity::parse_actor(actor);
    let mut tx =
        company_os_core::database::begin_read_only_tenant_transaction(pool, company_id).await?;
    let owner = sqlx::query_as::<_, (Uuid, Uuid)>(
        "SELECT id, internal_user_id FROM user_identities \
         WHERE company_id=$1 AND provider=$2 AND provider_user_id=$3",
    )
    .bind(company_id)
    .bind(provider)
    .bind(provider_user_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(ChatHistoryError::NotFound)?;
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
    append_companion_message_tx(
        tx,
        company_id,
        companion_user_id,
        ThreadCompanion::Agent(companion_agent_id),
        thread_id,
        turn_id,
        role,
        content,
        idempotency_key,
    )
    .await
}

/// Who a companion thread is with.
#[derive(Clone, Copy, Debug)]
pub(crate) enum ThreadCompanion<'a> {
    /// A roster agent in `company_agents`.
    Agent(Uuid),
    /// A provider chat session (Claude Code, Codex, OMP, PI over ACP) that the
    /// desktop runs through the provider broker, keyed by the session id the
    /// desktop sees. `label` names the speaker in rendered history.
    ProviderSession { session_id: &'a str, label: &'a str },
}

impl ThreadCompanion<'_> {
    fn key(&self) -> String {
        match self {
            Self::Agent(agent_id) => companion_key(*agent_id),
            Self::ProviderSession { session_id, .. } => provider_session_key(session_id),
        }
    }
}

/// `acp-session:<id>`; never collides with the `agent:<uuid>` roster form.
pub(crate) fn provider_session_key(session_id: &str) -> String {
    format!("acp-session:{session_id}")
}

/// Create or resolve the thread for one user's provider chat session.
pub(crate) async fn open_provider_session_thread_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    canonical_identity_id: Uuid,
    companion_user_id: Uuid,
    actor: &str,
    session_id: &str,
) -> Result<Uuid, ChatHistoryError> {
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
    .bind(provider_session_key(session_id))
    .fetch_one(&mut **tx)
    .await?;
    Ok(thread_id)
}

/// Resolve an existing provider-session thread without creating one.
pub(crate) async fn find_provider_session_thread_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    companion_user_id: Uuid,
    session_id: &str,
) -> Result<Option<Uuid>, ChatHistoryError> {
    Ok(sqlx::query_scalar::<_, Uuid>(
        r#"SELECT id FROM chat_threads
            WHERE company_id=$1 AND companion_user_id=$2 AND companion_key=$3"#,
    )
    .bind(company_id)
    .bind(companion_user_id)
    .bind(provider_session_key(session_id))
    .fetch_optional(&mut **tx)
    .await?)
}

pub(crate) async fn append_companion_message_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    companion_user_id: Uuid,
    companion: ThreadCompanion<'_>,
    thread_id: Uuid,
    turn_id: Uuid,
    role: &str,
    content: &str,
    idempotency_key: &str,
) -> Result<AppendedMessage, ChatHistoryError> {
    let companion_key = companion.key();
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

    // The row lock serializes every append on this thread, so the idempotency
    // lookup below always observes a concurrent twin's committed insert.
    lock_owned_thread(tx, company_id, companion_user_id, &companion_key, thread_id).await?;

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
        .bind(&companion_key)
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
    recall_limit: usize,
) -> Result<TranscriptContext, ChatHistoryError> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id).await?;
    let context = load_context_tx(
        &mut tx,
        company_id,
        companion_user_id,
        companion_agent_id,
        thread_id,
        query,
        recall_limit,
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
    recall_limit: usize,
) -> Result<TranscriptContext, ChatHistoryError> {
    load_companion_context_tx(
        tx,
        company_id,
        companion_user_id,
        ThreadCompanion::Agent(companion_agent_id),
        thread_id,
        query,
        recall_limit,
    )
    .await
}

pub(crate) async fn load_companion_context_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    companion_user_id: Uuid,
    companion: ThreadCompanion<'_>,
    thread_id: Uuid,
    query: &str,
    recall_limit: usize,
) -> Result<TranscriptContext, ChatHistoryError> {
    let companion_key = companion.key();
    let thread_state: Option<(i64, String)> = match companion {
        ThreadCompanion::Agent(_) => {
            sqlx::query_as(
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
            .await?
        }
        ThreadCompanion::ProviderSession { label, .. } => sqlx::query_scalar::<_, i64>(
            r#"SELECT next_turn_seq FROM chat_threads
                WHERE id=$1 AND company_id=$2 AND companion_user_id=$3 AND companion_key=$4"#,
        )
        .bind(thread_id)
        .bind(company_id)
        .bind(companion_user_id)
        .bind(&companion_key)
        .fetch_optional(&mut **tx)
        .await?
        .map(|next_turn_seq| (next_turn_seq, label.to_string())),
    };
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
        recall_limit,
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

/// Expand one summary node (by id or by its exact turn range) back toward its
/// source. A leaf (level 1) yields the exact user/assistant messages it
/// compressed; a higher node yields its two child summaries so the caller can
/// zoom again. A range with no single covering node yields the finer nodes
/// that cover it, or — for a short range — the authoritative raw transcript.
pub async fn zoom_summary(
    pool: &PgPool,
    company_id: Uuid,
    reader: HistoryReader,
    thread_id: Uuid,
    target: ZoomTarget,
) -> Result<SummaryZoom, ChatHistoryError> {
    let mut tx =
        company_os_core::database::begin_read_only_tenant_transaction(pool, company_id).await?;
    let zoom = zoom_summary_tx(&mut tx, company_id, reader, thread_id, target).await?;
    tx.commit().await?;
    Ok(zoom)
}

/// Read-only: never locks, so it runs inside
/// `begin_read_only_tenant_transaction` as well as a mutation transaction.
pub(crate) async fn zoom_summary_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    reader: HistoryReader,
    thread_id: Uuid,
    target: ZoomTarget,
) -> Result<SummaryZoom, ChatHistoryError> {
    let max_turn_seq = require_readable_thread(tx, company_id, reader, thread_id).await?;

    let (start_turn_seq, end_turn_seq, node) = match target {
        ZoomTarget::Node(node_id) => {
            let node = load_visible_node(tx, company_id, thread_id, node_id)
                .await?
                .ok_or(ChatHistoryError::NotFound)?;
            (node.start_turn_seq, node.end_turn_seq, Some(node))
        }
        ZoomTarget::Range {
            start_turn_seq,
            end_turn_seq,
        } => {
            if start_turn_seq < 1 || end_turn_seq < start_turn_seq {
                return Err(ChatHistoryError::Invalid(
                    "zoom range must satisfy 1 <= start_turn_seq <= end_turn_seq",
                ));
            }
            let node = sqlx::query_as::<_, SummaryNode>(concat!(
                "SELECT",
                node_columns!(),
                "FROM chat_thread_summary_nodes AS node
                  WHERE node.company_id=$1 AND node.thread_id=$2
                    AND node.start_turn_seq=$3 AND node.end_turn_seq=$4
                    AND node.algorithm_version=$5 AND",
                visible_node!(),
                "ORDER BY node.created_at DESC, node.id LIMIT 1"
            ))
            .bind(company_id)
            .bind(thread_id)
            .bind(start_turn_seq)
            .bind(end_turn_seq)
            .bind(SUMMARY_ALGORITHM)
            .fetch_optional(&mut **tx)
            .await?;
            (start_turn_seq, end_turn_seq, node)
        }
    };

    let mut zoom = empty_zoom(thread_id, start_turn_seq, end_turn_seq);
    zoom.node_id = node.as_ref().map(|node| node.id);
    zoom.level = node.as_ref().map(|node| node.level);
    zoom.summary_text = node.as_ref().map(|node| node.summary_text.clone());

    match node {
        Some(node) if node.level == 1 => {
            // A leaf is the zoom floor: return its exact source turns.
            (zoom.messages, zoom.truncated) = load_raw_range(
                tx,
                company_id,
                thread_id,
                node.start_turn_seq,
                node.end_turn_seq,
                None,
            )
            .await?;
        }
        Some(node) => {
            for child_id in [node.left_child_id, node.right_child_id]
                .into_iter()
                .flatten()
            {
                if let Some(child) = load_visible_node(tx, company_id, thread_id, child_id).await? {
                    zoom.children.push(child_view(child));
                }
            }
            record_uncovered(&mut zoom, node.start_turn_seq, node.end_turn_seq);
        }
        None => {
            let end = end_turn_seq.min(max_turn_seq);
            if end < start_turn_seq {
                return Ok(zoom);
            }
            if end - start_turn_seq < MAX_RAW_ZOOM_TURNS {
                let (messages, capped) = load_raw_range(
                    tx,
                    company_id,
                    thread_id,
                    start_turn_seq,
                    end,
                    Some(MAX_RAW_ZOOM_MESSAGE_BYTES),
                )
                .await?;
                zoom.messages = messages;
                zoom.truncated = capped;
            } else {
                let pieces = coarse_cover(tx, company_id, thread_id, start_turn_seq, end).await?;
                push_cover(&mut zoom, pieces, None);
            }
        }
    }
    Ok(zoom)
}

/// Threads the reader may zoom, most recently active first.
pub(crate) async fn list_readable_threads_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    reader: HistoryReader,
) -> Result<Vec<ReadableThread>, ChatHistoryError> {
    let (user, key) = reader.bind_args();
    let sql = format!(
        r#"SELECT thread.id AS thread_id,
                  CASE WHEN thread.companion_key LIKE 'agent:%'
                       THEN substring(thread.companion_key FROM 7) END AS companion_agent_id,
                  thread.next_turn_seq AS max_turn_seq,
                  thread.updated_at::text AS updated_at
             FROM chat_threads AS thread
            WHERE {}
            ORDER BY thread.updated_at DESC, thread.id
            LIMIT $4"#,
        reader.predicate()
    );
    Ok(sqlx::query_as::<_, ReadableThread>(&sql)
        .bind(company_id)
        .bind(user)
        .bind(key)
        .bind(MAX_THREAD_LIST)
        .fetch_all(&mut **tx)
        .await?)
}

/// The coarsest visible cover of a whole thread, oldest first: the zoom-out
/// view an agent starts from.
pub(crate) async fn thread_overview_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    reader: HistoryReader,
    thread_id: Uuid,
) -> Result<SummaryZoom, ChatHistoryError> {
    let max_turn_seq = require_readable_thread(tx, company_id, reader, thread_id).await?;
    let mut zoom = empty_zoom(thread_id, 1, max_turn_seq);
    if max_turn_seq < 1 {
        return Ok(zoom);
    }
    let pieces = coarse_cover(tx, company_id, thread_id, 1, max_turn_seq).await?;
    push_cover(&mut zoom, pieces, Some(OVERVIEW_NODE_BYTES));
    Ok(zoom)
}

/// Full-text search over a readable thread's exact transcript. Any query with
/// one word works; `limit` is clamped to `1..=MAX_SEARCH_LIMIT`.
pub(crate) async fn search_history_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    reader: HistoryReader,
    thread_id: Uuid,
    query: &str,
    limit: usize,
) -> Result<Vec<RecallHit>, ChatHistoryError> {
    require_readable_thread(tx, company_id, reader, thread_id).await?;
    let Some(query) = recall_query(query) else {
        return Err(ChatHistoryError::Invalid(
            "query must contain at least one word",
        ));
    };
    let hits = recall_rows(
        tx,
        company_id,
        thread_id,
        i64::MAX,
        &query,
        limit.clamp(1, MAX_SEARCH_LIMIT),
    )
    .await?;
    Ok(hits
        .into_iter()
        .map(|message| RecallHit {
            turn_seq: message.turn_seq,
            role: message.role,
            excerpt: truncate_utf8(&message.content, RECALL_EXCERPT_BYTES),
        })
        .collect())
}

fn empty_zoom(thread_id: Uuid, start_turn_seq: i64, end_turn_seq: i64) -> SummaryZoom {
    SummaryZoom {
        thread_id,
        start_turn_seq,
        end_turn_seq,
        node_id: None,
        level: None,
        summary_text: None,
        children: Vec::new(),
        uncovered: Vec::new(),
        messages: Vec::new(),
        truncated: false,
    }
}

/// Append a newest-first cover to `zoom` in oldest-first order.
fn push_cover(zoom: &mut SummaryZoom, pieces: Vec<CoverPiece>, compress_to: Option<usize>) {
    for piece in pieces.into_iter().rev() {
        match piece {
            CoverPiece::Node(node) => {
                let mut view = child_view(node);
                if let Some(bytes) = compress_to {
                    view.summary_text = compress_summary(
                        &view.summary_text,
                        view.start_turn_seq,
                        view.end_turn_seq,
                        bytes,
                    );
                }
                zoom.children.push(view);
            }
            CoverPiece::Raw { start, end } => zoom.uncovered.push(TurnRange {
                start_turn_seq: start,
                end_turn_seq: end,
            }),
        }
    }
}

fn child_view(node: SummaryNode) -> SummaryChildView {
    SummaryChildView {
        node_id: node.id,
        level: node.level,
        start_turn_seq: node.start_turn_seq,
        end_turn_seq: node.end_turn_seq,
        summary_text: node.summary_text,
    }
}

/// Name every part of `start..=end` the children do not cover.
fn record_uncovered(zoom: &mut SummaryZoom, start: i64, end: i64) {
    let mut cursor = start;
    for child in &zoom.children {
        if child.start_turn_seq > cursor {
            zoom.uncovered.push(TurnRange {
                start_turn_seq: cursor,
                end_turn_seq: child.start_turn_seq - 1,
            });
        }
        cursor = cursor.max(child.end_turn_seq + 1);
    }
    if cursor <= end {
        zoom.uncovered.push(TurnRange {
            start_turn_seq: cursor,
            end_turn_seq: end,
        });
    }
}

async fn load_visible_node(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    thread_id: Uuid,
    node_id: Uuid,
) -> Result<Option<SummaryNode>, ChatHistoryError> {
    Ok(sqlx::query_as::<_, SummaryNode>(concat!(
        "SELECT",
        node_columns!(),
        "FROM chat_thread_summary_nodes AS node
          WHERE node.company_id=$1 AND node.thread_id=$2 AND node.id=$3 AND",
        visible_node!()
    ))
    .bind(company_id)
    .bind(thread_id)
    .bind(node_id)
    .fetch_optional(&mut **tx)
    .await?)
}

async fn load_raw_range(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    thread_id: Uuid,
    start_turn_seq: i64,
    end_turn_seq: i64,
    max_message_bytes: Option<usize>,
) -> Result<(Vec<ZoomMessage>, bool), ChatHistoryError> {
    let mut messages = sqlx::query_as::<_, ZoomMessage>(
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
    .await?;
    let mut truncated = false;
    if let Some(limit) = max_message_bytes {
        for message in &mut messages {
            if message.content.len() > limit {
                message.content = truncate_utf8(&message.content, limit);
                truncated = true;
            }
        }
    }
    Ok((messages, truncated))
}

/// Mutation-path ownership check: locks the thread row so appends on one
/// thread serialize.
async fn lock_owned_thread(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    companion_user_id: Uuid,
    companion_key: &str,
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
    .bind(companion_key)
    .fetch_optional(&mut **tx)
    .await?;
    owned.map(|_| ()).ok_or(ChatHistoryError::NotFound)
}

/// Read-path ownership check: no row lock (a read-only transaction refuses
/// `FOR UPDATE`). Returns the thread's highest allocated turn.
async fn require_readable_thread(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    reader: HistoryReader,
    thread_id: Uuid,
) -> Result<i64, ChatHistoryError> {
    let (user, key) = reader.bind_args();
    let sql = format!(
        "SELECT thread.next_turn_seq FROM chat_threads AS thread WHERE {} AND thread.id=$4",
        reader.predicate()
    );
    sqlx::query_scalar::<_, i64>(&sql)
        .bind(company_id)
        .bind(user)
        .bind(key)
        .bind(thread_id)
        .fetch_optional(&mut **tx)
        .await?
        .ok_or(ChatHistoryError::NotFound)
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
            let summary = leaf_summary(&turn_units(&source));
            (summary, digest, None, None)
        } else {
            let half = span / 2;
            let left_start = start_turn_seq;
            let left_end = left_start + half - 1;
            let right_start = left_end + 1;
            let left =
                load_exact_node(tx, company_id, thread_id, level - 1, left_start, left_end).await?;
            let right = load_exact_node(
                tx,
                company_id,
                thread_id,
                level - 1,
                right_start,
                end_turn_seq,
            )
            .await?;
            let (Some(left), Some(right)) = (left, right) else {
                break;
            };
            let digest =
                digest_children(left.id, &left.source_digest, right.id, &right.source_digest);
            let summary = merge_summaries(
                level,
                (&left.summary_text, left.start_turn_seq, left.end_turn_seq),
                (
                    &right.summary_text,
                    right.start_turn_seq,
                    right.end_turn_seq,
                ),
            );
            (summary, digest, Some(left.id), Some(right.id))
        };

        // source_oldest_at is derived by the insert trigger.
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

/// The current-algorithm node over exactly one aligned range. Ordered, so a
/// second node for the same range (a different source digest) cannot make the
/// choice nondeterministic.
async fn load_exact_node(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    thread_id: Uuid,
    level: i16,
    start_turn_seq: i64,
    end_turn_seq: i64,
) -> Result<Option<SummaryNode>, ChatHistoryError> {
    Ok(sqlx::query_as::<_, SummaryNode>(concat!(
        "SELECT",
        node_columns!(),
        "FROM chat_thread_summary_nodes AS node
          WHERE node.company_id=$1 AND node.thread_id=$2 AND node.level=$3
            AND node.start_turn_seq=$4 AND node.end_turn_seq=$5
            AND node.algorithm_version=$6
          ORDER BY node.created_at DESC, node.id LIMIT 1"
    ))
    .bind(company_id)
    .bind(thread_id)
    .bind(level)
    .bind(start_turn_seq)
    .bind(end_turn_seq)
    .bind(SUMMARY_ALGORITHM)
    .fetch_optional(&mut **tx)
    .await?)
}

/// One unit per turn: `operator: …; companion: …`.
fn turn_units(messages: &[RawSummaryMessage]) -> Vec<(i64, String)> {
    let mut units: Vec<(i64, String)> = Vec::new();
    for message in messages {
        let actor = if message.role == "user" {
            "operator"
        } else {
            "companion"
        };
        let piece = format!("{actor}: {}", message.content);
        match units.last_mut() {
            Some((turn, text)) if *turn == message.turn_seq => {
                text.push_str("; ");
                text.push_str(&piece);
            }
            _ => units.push((message.turn_seq, piece)),
        }
    }
    units
}

#[derive(Debug)]
enum CoverPiece {
    Node(SummaryNode),
    /// Turns no visible node covers (unsummarized, legacy, or past retention).
    Raw {
        start: i64,
        end: i64,
    },
}

/// Walk `low..=high` newest-first, taking at each cursor the coarsest visible
/// node that ends there and starts no earlier than `low`; uncovered stretches
/// become raw pieces. The pieces always cover the whole range contiguously.
/// Newest piece first.
async fn coarse_cover(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    thread_id: Uuid,
    low: i64,
    high: i64,
) -> Result<Vec<CoverPiece>, ChatHistoryError> {
    let mut pieces = Vec::new();
    let mut cursor = high;
    while cursor >= low {
        if pieces.len() + 1 >= MAX_COVER_PIECES {
            pieces.push(CoverPiece::Raw {
                start: low,
                end: cursor,
            });
            break;
        }
        let node = sqlx::query_as::<_, SummaryNode>(concat!(
            "SELECT",
            node_columns!(),
            "FROM chat_thread_summary_nodes AS node
              WHERE node.company_id=$1 AND node.thread_id=$2 AND node.end_turn_seq=$3
                AND node.start_turn_seq >= $4 AND node.algorithm_version=$5 AND",
            visible_node!(),
            "ORDER BY node.level DESC, node.created_at DESC, node.id LIMIT 1"
        ))
        .bind(company_id)
        .bind(thread_id)
        .bind(cursor)
        .bind(low)
        .bind(SUMMARY_ALGORITHM)
        .fetch_optional(&mut **tx)
        .await?;
        if let Some(node) = node {
            cursor = node.start_turn_seq - 1;
            pieces.push(CoverPiece::Node(node));
            continue;
        }
        let previous_end: Option<i64> = sqlx::query_scalar(concat!(
            "SELECT max(node.end_turn_seq) FROM chat_thread_summary_nodes AS node
              WHERE node.company_id=$1 AND node.thread_id=$2
                AND node.end_turn_seq < $3 AND node.start_turn_seq >= $4
                AND node.algorithm_version=$5 AND",
            visible_node!()
        ))
        .bind(company_id)
        .bind(thread_id)
        .bind(cursor)
        .bind(low)
        .bind(SUMMARY_ALGORITHM)
        .fetch_one(&mut **tx)
        .await?;
        let start = previous_end
            .map_or(low, |end| end + 1)
            .max(cursor - RAW_GAP_TURNS + 1)
            .max(low);
        pieces.push(CoverPiece::Raw { start, end: cursor });
        cursor = start - 1;
    }
    Ok(pieces)
}

fn node_line(node: &SummaryNode) -> CoverLine {
    CoverLine {
        start: node.start_turn_seq,
        end: node.end_turn_seq,
        header: format!(
            "[summary turns {}-{}; level {}]",
            node.start_turn_seq, node.end_turn_seq, node.level
        ),
        body: node.summary_text.clone(),
    }
}

async fn raw_line(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    thread_id: Uuid,
    start: i64,
    end: i64,
) -> Result<CoverLine, ChatHistoryError> {
    let range = if start == end {
        format!("turn {start}")
    } else {
        format!("turns {start}-{end}")
    };
    if end - start + 1 > RAW_GAP_TURNS {
        // The walk ran out of pieces; name the range so it is never silent.
        return Ok(CoverLine {
            start,
            end,
            header: format!("[older {range}; not summarized, zoom to read]"),
            body: String::new(),
        });
    }
    let messages = sqlx::query_as::<_, RawSummaryMessage>(
        r#"SELECT id, turn_seq, role, left(content, 600) AS content
             FROM chat_thread_messages
            WHERE thread_id=$1 AND turn_seq BETWEEN $2 AND $3
              AND role IN ('user','assistant')
              AND COALESCE(created_at > public.company_retention_cutoff($4, 'messages'), TRUE)
            ORDER BY turn_seq, CASE role WHEN 'user' THEN 0 ELSE 1 END, created_at, id"#,
    )
    .bind(thread_id)
    .bind(start)
    .bind(end)
    .bind(company_id)
    .fetch_all(&mut **tx)
    .await?;
    if messages.is_empty() {
        return Ok(CoverLine {
            start,
            end,
            header: format!("[older {range}; past the retention window]"),
            body: String::new(),
        });
    }
    Ok(CoverLine {
        start,
        end,
        header: format!("[older {range}; raw transcript excerpt]"),
        body: summarize_units(&turn_units(&messages), summary_byte_limit(1)),
    })
}

/// Assemble the older-history block for turns `1..=old_end_turn_seq`.
///
/// 1. Coarse cover: the fewest visible nodes (plus raw gaps) spanning the
///    whole range.
/// 2. Refine newest-first: split a node into its two children while the
///    uncompressed cover still fits, so recent spans get finer detail.
/// 3. Fit: if the cover exceeds the budget, bodies shrink segment-aware and,
///    only if headers alone overflow, the oldest lines merge. Every turn in the
///    range stays named by some line.
async fn load_binary_summary_context(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    thread_id: Uuid,
    old_end_turn_seq: i64,
) -> Result<String, ChatHistoryError> {
    if old_end_turn_seq <= 0 {
        return Ok(String::new());
    }
    // Newest first.
    let pieces = coarse_cover(tx, company_id, thread_id, 1, old_end_turn_seq).await?;
    let mut nodes: Vec<Option<SummaryNode>> = Vec::with_capacity(pieces.len());
    let mut lines: Vec<CoverLine> = Vec::with_capacity(pieces.len());
    for piece in pieces {
        match piece {
            CoverPiece::Node(node) => {
                lines.push(node_line(&node));
                nodes.push(Some(node));
            }
            CoverPiece::Raw { start, end } => {
                lines.push(raw_line(tx, company_id, thread_id, start, end).await?);
                nodes.push(None);
            }
        }
    }

    let mut index = 0usize;
    let mut splits = 0usize;
    while index < lines.len() && splits < MAX_COVER_SPLITS {
        let Some(node) = nodes[index].clone().filter(|node| node.level > 1) else {
            index += 1;
            continue;
        };
        let (Some(left_id), Some(right_id)) = (node.left_child_id, node.right_child_id) else {
            index += 1;
            continue;
        };
        let left = load_visible_node(tx, company_id, thread_id, left_id).await?;
        let right = load_visible_node(tx, company_id, thread_id, right_id).await?;
        let (Some(left), Some(right)) = (left, right) else {
            index += 1;
            continue;
        };
        splits += 1;
        let mut candidate = lines.clone();
        candidate[index] = node_line(&left);
        candidate.insert(index, node_line(&right));
        if cover_len(&candidate) > SUMMARY_TREE_BYTES {
            // Older spans are at least as coarse; stop refining here.
            break;
        }
        lines = candidate;
        nodes[index] = Some(left);
        nodes.insert(index, Some(right));
    }

    lines.reverse();
    let tree = fit_cover(lines, SUMMARY_TREE_BYTES, |start, end| {
        format!("[summary turns {start}-{end}; merged]")
    });
    if tree.is_empty() {
        return Ok(String::new());
    }
    let mut context = format!(
        "## Earlier companion history (thread {thread_id})\nThese are progressively compressed, source-linked summaries covering every earlier turn; coarser lines span more turns and may omit details. Exact original turns remain in the Company OS transcript: expand any range with company_chat_history_zoom (thread_id, start_turn_seq, end_turn_seq) or search it with a query.\n\n"
    );
    context.push_str(&tree);
    Ok(truncate_utf8(&context, SUMMARY_CONTEXT_BYTES))
}

/// A usable full-text query: at least one word with a letter or digit.
fn recall_query(query: &str) -> Option<String> {
    let query = truncate_utf8(query.trim(), 1000);
    query
        .split_whitespace()
        .any(|word| word.chars().any(char::is_alphanumeric))
        .then_some(query)
}

async fn recall_rows(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    thread_id: Uuid,
    before_turn_seq: i64,
    query: &str,
    limit: usize,
) -> Result<Vec<RawSummaryMessage>, ChatHistoryError> {
    Ok(sqlx::query_as::<_, RawSummaryMessage>(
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
    .bind(before_turn_seq)
    .bind(query)
    .bind(i64::try_from(limit).unwrap_or(i64::MAX))
    .bind(company_id)
    .fetch_all(&mut **tx)
    .await?)
}

async fn append_recalled_messages(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    thread_id: Uuid,
    recent_start: i64,
    query: &str,
    recall_limit: usize,
    summary_context: &mut String,
) -> Result<(), ChatHistoryError> {
    let recall_limit = recall_limit.min(MAX_CONTEXT_RECALL_LIMIT);
    if recall_limit == 0 || recent_start <= 1 {
        return Ok(());
    }
    let Some(query) = recall_query(query) else {
        return Ok(());
    };
    let recalled = recall_rows(
        tx,
        company_id,
        thread_id,
        recent_start,
        &query,
        recall_limit,
    )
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
            truncate_utf8(&message.content, RECALL_EXCERPT_BYTES)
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
mod tests;
