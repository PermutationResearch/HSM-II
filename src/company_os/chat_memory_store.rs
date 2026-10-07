//! Postgres side of the Company OS conversation memory ([`chat_memory`]).
//!
//! One memory per conversation [`MemoryScope`]: an AgentChat or bot thread
//! (`chat_thread_messages`) or a bot-team room (`agent_channel_messages`).
//! The source table stays the conversation's authority. Before a turn,
//! [`ConversationMemory::open`] projects every message not yet in
//! `conversation_memory_log` onto the next dense sequence numbers (under the
//! scope's row lock, in one transaction), then loads the log and the stored
//! summaries into a [`Tree`] with what retention and moderation hide. The turn
//! renders its view from summaries already stored, so it never waits on the
//! compressor; [`compress`] builds the missing ones alongside the turn,
//! through the run's own governed model gateway, for the turns that follow.
//!
//! [`chat_memory`]: super::chat_memory

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Instant;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use hsm_agent_transport::tower::Service;
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use super::chat_memory::{
    cap_text, cut_bytes, over_limit, CompressorRequest, Limits, LogEntry, MessageKind, Node,
    NodeSource, Part, ResolvedNode, Tree, Zoom, ALGORITHM, MESSAGE_CAP_CHARS,
};

/// Newest messages whose text is always loaded, for [`ConversationMemory::recent_messages`].
const RECENT_TEXT: usize = 6;

/// Which conversation a memory belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemoryScope {
    /// An AgentChat thread, including a person's 1:1 thread with a bot.
    Thread(Uuid),
    /// A bot-team room (`agent_channels`).
    Room(Uuid),
}

impl MemoryScope {
    const fn kind(self) -> &'static str {
        match self {
            Self::Thread(_) => "thread",
            Self::Room(_) => "room",
        }
    }

    const fn id(self) -> Uuid {
        match self {
            Self::Thread(id) | Self::Room(id) => id,
        }
    }

    /// The scope's log as `(seq, kind, text, at)` rows; `$1` is the scope id.
    /// A room message reads as `speaker: body`, so the tree knows who spoke.
    const fn source_sql(self) -> &'static str {
        match self {
            Self::Thread(_) => {
                r#"SELECT entry.seq, entry.kind, message.content AS text, message.created_at AS at
                     FROM conversation_memory_log AS entry
                     JOIN chat_thread_messages AS message ON message.id = entry.thread_message_id
                    WHERE entry.scope_kind = 'thread' AND entry.scope_id = $1"#
            }
            Self::Room(_) => {
                r#"SELECT entry.seq, entry.kind,
                          COALESCE(agent.name, message.sender) || ': ' || message.body AS text,
                          message.created_at AS at
                     FROM conversation_memory_log AS entry
                     JOIN agent_channel_messages AS message
                       ON message.company_id = entry.company_id
                      AND message.id = entry.channel_message_id
                     LEFT JOIN company_agents AS agent
                       ON agent.company_id = message.company_id
                      AND agent.id::text = message.sender
                    WHERE entry.scope_kind = 'room' AND entry.scope_id = $1"#
            }
        }
    }
}

/// One conversation's memory, loaded for a turn.
pub struct ConversationMemory {
    pub company_id: Uuid,
    pub scope: MemoryScope,
    pub tree: Tree,
}

#[derive(sqlx::FromRow)]
struct LogRow {
    seq: i64,
    kind: String,
    text_bytes: i32,
    at: DateTime<Utc>,
}

#[derive(sqlx::FromRow)]
struct NodeRow {
    level: i16,
    idx: i64,
    summary_text: String,
    source_oldest_at: DateTime<Utc>,
}

impl ConversationMemory {
    /// Project new messages into the log and load the tree. `RowNotFound`
    /// when the scope is not this company's.
    pub async fn open(pool: &PgPool, company_id: Uuid, scope: MemoryScope) -> Result<Self, sqlx::Error> {
        let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id).await?;
        let memory = Self::open_in(&mut tx, company_id, scope).await?;
        tx.commit().await?;
        Ok(memory)
    }

    /// [`Self::open`] inside a caller's tenant transaction (which may already
    /// hold the scope's row lock).
    pub async fn open_in(
        tx: &mut Transaction<'_, Postgres>,
        company_id: Uuid,
        scope: MemoryScope,
    ) -> Result<Self, sqlx::Error> {
        Self::load(tx, company_id, scope, true).await
    }

    /// Load the tree without projecting (for read-only tools).
    pub async fn read(pool: &PgPool, company_id: Uuid, scope: MemoryScope) -> Result<Self, sqlx::Error> {
        let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id).await?;
        let memory = Self::load(&mut tx, company_id, scope, false).await?;
        tx.commit().await?;
        Ok(memory)
    }

    async fn load(
        tx: &mut Transaction<'_, Postgres>,
        company_id: Uuid,
        scope: MemoryScope,
        project: bool,
    ) -> Result<Self, sqlx::Error> {
        let table = match scope {
            MemoryScope::Thread(_) => "chat_threads",
            MemoryScope::Room(_) => "agent_channels",
        };
        let lock = if project { " FOR UPDATE" } else { "" };
        sqlx::query_scalar::<_, Uuid>(&format!(
            "SELECT id FROM {table} WHERE company_id=$1 AND id=$2{lock}"
        ))
        .bind(company_id)
        .bind(scope.id())
        .fetch_optional(&mut **tx)
        .await?
        .ok_or(sqlx::Error::RowNotFound)?;

        if project {
            project_fresh(tx, company_id, scope).await?;
        }

        let source = scope.source_sql();
        let rows: Vec<LogRow> = sqlx::query_as(&format!(
            "SELECT seq, kind, octet_length(text) AS text_bytes, at FROM ({source}) AS log ORDER BY seq"
        ))
        .bind(scope.id())
        .fetch_all(&mut **tx)
        .await?;
        let nodes: Vec<NodeRow> = sqlx::query_as(
            r#"SELECT level, idx, summary_text, source_oldest_at
                 FROM conversation_memory_nodes
                WHERE scope_kind=$1 AND scope_id=$2 AND algorithm_version=$3"#,
        )
        .bind(scope.kind())
        .bind(scope.id())
        .bind(ALGORITHM)
        .fetch_all(&mut **tx)
        .await?;
        // Text is needed where no leaf summary exists yet, and for the newest
        // few messages (`recent_messages`).
        let mut text: HashMap<i64, String> = sqlx::query_as::<_, (i64, String)>(&format!(
            r#"SELECT log.seq, log.text FROM ({source}) AS log
                WHERE log.seq >= $3 OR NOT EXISTS (
                      SELECT 1 FROM conversation_memory_nodes AS node
                       WHERE node.scope_kind = $4 AND node.scope_id = $1 AND node.level = 0
                         AND node.idx = log.seq AND node.algorithm_version = $2)"#
        ))
        .bind(scope.id())
        .bind(ALGORITHM)
        .bind(rows.len() as i64 - RECENT_TEXT as i64)
        .bind(scope.kind())
        .fetch_all(&mut **tx)
        .await?
        .into_iter()
        .collect();
        // Retention: the company's policy and any reclamation already run.
        let cutoff: Option<DateTime<Utc>> = sqlx::query_scalar(
            r#"SELECT GREATEST(
                   public.company_retention_cutoff($1, 'messages'),
                   (SELECT max((retention.payload->>'cutoff')::timestamptz)
                      FROM public.governance_events_stored AS retention
                     WHERE retention.company_id = $1
                       AND retention.action = 'retention_reclaimed'
                       AND retention.payload->>'subject_type' = 'messages'))"#,
        )
        .bind(company_id)
        .fetch_one(&mut **tx)
        .await?;
        let hidden: BTreeSet<u64> = match scope {
            MemoryScope::Thread(_) => BTreeSet::new(),
            MemoryScope::Room(channel_id) => sqlx::query_scalar::<_, i64>(
                r#"SELECT entry.seq
                     FROM conversation_memory_log AS entry
                     JOIN LATERAL (
                         SELECT action FROM agent_channel_moderation_events AS event
                          WHERE event.company_id = entry.company_id
                            AND event.message_id = entry.channel_message_id
                          ORDER BY event.sequence DESC LIMIT 1
                     ) AS moderation ON true
                    WHERE entry.scope_kind = 'room' AND entry.scope_id = $1
                      AND moderation.action IN ('hide', 'expire')"#,
            )
            .bind(channel_id)
            .fetch_all(&mut **tx)
            .await?
            .into_iter()
            .filter_map(|seq| u64::try_from(seq).ok())
            .collect(),
        };

        let log = rows
            .into_iter()
            .enumerate()
            .map(|(position, row)| {
                if row.seq != position as i64 {
                    return Err(sqlx::Error::Protocol(format!(
                        "conversation memory log is missing message {position}; refusing to renumber"
                    )));
                }
                let kind = MessageKind::from_tag(&row.kind).unwrap_or(MessageKind::Talk);
                Ok(LogEntry {
                    kind,
                    bytes: kind.tag().len() + 2 + usize::try_from(row.text_bytes).unwrap_or(0),
                    at: row.at,
                    text: text.remove(&row.seq),
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        let nodes = nodes
            .into_iter()
            .filter_map(|row| {
                Some((
                    Part {
                        level: u32::try_from(row.level).ok()?,
                        index: u64::try_from(row.idx).ok()?,
                    },
                    Node {
                        text: row.summary_text,
                        oldest_at: row.source_oldest_at,
                    },
                ))
            })
            .collect();
        Ok(Self {
            company_id,
            scope,
            tree: Tree::new(log, nodes, Limits::default()).with_visibility(cutoff, hidden),
        })
    }

    /// The view as the model sees it this turn.
    #[must_use]
    pub fn render(&self) -> String {
        self.tree.render()
    }

    /// The newest `n` (at most six) visible messages, oldest first, as
    /// `(role, content)` for advisory consumers such as skill routing. Not
    /// model context: the view is.
    #[must_use]
    pub fn recent_messages(&self, n: usize) -> Vec<(String, String)> {
        let mut recent: Vec<(String, String)> = (0..self.tree.len())
            .rev()
            .filter(|seq| self.tree.message_visible(*seq))
            .filter_map(|seq| self.tree.entry(seq))
            .filter_map(|entry| {
                let role = match entry.kind {
                    MessageKind::User => "user",
                    MessageKind::Talk => "assistant",
                };
                Some((role.to_owned(), entry.text.clone()?))
            })
            .take(n)
            .collect();
        recent.reverse();
        recent
    }

    /// Store resolved nodes. A node another builder stored first wins: it is
    /// returned so the caller adopts the stored line.
    async fn persist(
        &self,
        pool: &PgPool,
        resolved: &[ResolvedNode],
    ) -> Result<Vec<(Part, Node)>, sqlx::Error> {
        let mut stored = Vec::with_capacity(resolved.len());
        if resolved.is_empty() {
            return Ok(stored);
        }
        let (thread_id, channel_id) = match self.scope {
            MemoryScope::Thread(id) => (Some(id), None),
            MemoryScope::Room(id) => (None, Some(id)),
        };
        let mut tx =
            company_os_core::database::begin_tenant_transaction(pool, self.company_id).await?;
        for item in resolved {
            let level = i16::try_from(item.part.level)
                .map_err(|_| sqlx::Error::Protocol("conversation memory level overflow".into()))?;
            let idx = i64::try_from(item.part.index)
                .map_err(|_| sqlx::Error::Protocol("conversation memory index overflow".into()))?;
            sqlx::query(
                r#"INSERT INTO conversation_memory_nodes(
                       company_id, scope_kind, scope_id, thread_id, channel_id, level, idx,
                       summary_text, source, algorithm_version, source_oldest_at
                   ) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11)
                   ON CONFLICT (scope_kind, scope_id, level, idx) DO NOTHING"#,
            )
            .bind(self.company_id)
            .bind(self.scope.kind())
            .bind(self.scope.id())
            .bind(thread_id)
            .bind(channel_id)
            .bind(level)
            .bind(idx)
            .bind(&item.node.text)
            .bind(item.source.tag())
            .bind(ALGORITHM)
            // Recomputed from the log by the insert trigger.
            .bind(item.node.oldest_at)
            .execute(&mut *tx)
            .await?;
            let (text, oldest_at): (String, DateTime<Utc>) = sqlx::query_as(
                "SELECT summary_text, source_oldest_at FROM conversation_memory_nodes
                  WHERE scope_kind=$1 AND scope_id=$2 AND level=$3 AND idx=$4",
            )
            .bind(self.scope.kind())
            .bind(self.scope.id())
            .bind(level)
            .bind(idx)
            .fetch_one(&mut *tx)
            .await?;
            stored.push((item.part, Node { text, oldest_at }));
        }
        tx.commit().await?;
        Ok(stored)
    }

    /// Answer `chat_zoom(id, n)`.
    pub async fn zoom(&self, pool: &PgPool, id: u64, n: u64) -> Result<String, sqlx::Error> {
        match self.tree.zoom(id, n) {
            Zoom::Lines(lines) => Ok(lines),
            Zoom::Refused(reason) => Ok(reason),
            Zoom::Message(seq) => {
                let mut tx =
                    company_os_core::database::begin_tenant_transaction(pool, self.company_id)
                        .await?;
                let content: String = sqlx::query_scalar(&format!(
                    "SELECT log.text FROM ({}) AS log WHERE log.seq = $2",
                    self.scope.source_sql()
                ))
                .bind(self.scope.id())
                .bind(i64::try_from(seq).unwrap_or(i64::MAX))
                .fetch_one(&mut *tx)
                .await?;
                tx.commit().await?;
                let kind = self.tree.entry(seq).map_or("talk", |entry| entry.kind.tag());
                Ok(format!(
                    "{seq}+0|{kind}: {}",
                    cap_text(&content, MESSAGE_CAP_CHARS)
                ))
            }
        }
    }

    /// Answer `chat_date(id)`.
    #[must_use]
    pub fn date(&self, id: u64) -> String {
        match self.tree.date(id) {
            Some(at) if self.tree.message_visible(id) => format!("{id}: {}", at.to_rfc2822()),
            Some(_) => format!(
                "Message {id} is not visible: past this company's retention window or removed by moderation."
            ),
            None => format!("No message {id}."),
        }
    }
}

/// Give every new source message of `scope` the next log number.
async fn project_fresh(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    scope: MemoryScope,
) -> Result<(), sqlx::Error> {
    let mut next: i64 = sqlx::query_scalar(
        "SELECT COALESCE(max(seq) + 1, 0) FROM conversation_memory_log WHERE scope_kind=$1 AND scope_id=$2",
    )
    .bind(scope.kind())
    .bind(scope.id())
    .fetch_one(&mut **tx)
    .await?;
    // Projection order, not timestamps, fixes a message's sequence: a row
    // committed late with an early created_at (or a delayed room delivery)
    // takes the next number.
    let fresh: Vec<(Uuid, String)> = match scope {
        MemoryScope::Thread(thread_id) => {
            sqlx::query_as(
                r#"SELECT message.id, CASE message.role WHEN 'user' THEN 'user' ELSE 'talk' END
                     FROM chat_thread_messages AS message
                    WHERE message.thread_id=$1 AND message.role IN ('user','assistant')
                      AND NOT EXISTS (
                          SELECT 1 FROM conversation_memory_log AS entry
                           WHERE entry.thread_message_id = message.id)
                    ORDER BY message.created_at, message.id"#,
            )
            .bind(thread_id)
            .fetch_all(&mut **tx)
            .await?
        }
        MemoryScope::Room(channel_id) => {
            // A bot member speaks as `talk`; people, as `user`. Undelivered
            // (delayed) messages wait until they are visible to the room.
            sqlx::query_as(
                r#"SELECT message.id, CASE WHEN agent.id IS NULL THEN 'user' ELSE 'talk' END
                     FROM agent_channel_messages AS message
                     LEFT JOIN company_agents AS agent
                       ON agent.company_id = message.company_id
                      AND agent.id::text = message.sender
                    WHERE message.company_id=$1 AND message.channel_id=$2
                      AND message.deliver_at <= clock_timestamp()
                      AND NOT EXISTS (
                          SELECT 1 FROM conversation_memory_log AS entry
                           WHERE entry.channel_message_id = message.id)
                    ORDER BY message.sequence"#,
            )
            .bind(company_id)
            .bind(channel_id)
            .fetch_all(&mut **tx)
            .await?
        }
    };
    let (thread_id, channel_id) = match scope {
        MemoryScope::Thread(id) => (Some(id), None),
        MemoryScope::Room(id) => (None, Some(id)),
    };
    for (message_id, kind) in fresh {
        let (thread_message_id, channel_message_id) = match scope {
            MemoryScope::Thread(_) => (Some(message_id), None),
            MemoryScope::Room(_) => (None, Some(message_id)),
        };
        sqlx::query(
            r#"INSERT INTO conversation_memory_log(
                   company_id, scope_kind, scope_id, thread_id, channel_id, seq,
                   thread_message_id, channel_message_id, kind
               ) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9)"#,
        )
        .bind(company_id)
        .bind(scope.kind())
        .bind(scope.id())
        .bind(thread_id)
        .bind(channel_id)
        .bind(next)
        .bind(thread_message_id)
        .bind(channel_message_id)
        .bind(kind)
        .execute(&mut **tx)
        .await?;
        next += 1;
    }
    Ok(())
}

/// One message of a compressor conversation.
#[derive(Clone, Debug)]
pub enum CompressorTurn {
    User(String),
    Assistant(String),
}

/// A model that answers one compressor request.
#[async_trait]
pub trait Compressor: Send + Sync {
    async fn complete(&self, system: &str, turns: &[CompressorTurn]) -> Result<String, String>;
}

#[derive(Clone, Copy, Debug)]
pub struct CompressBudget {
    /// Compressor calls this pass may start (a node that overshoots the line
    /// size may take up to `tries` calls, so the total can exceed this by
    /// `tries - 1` per node in flight).
    pub max_calls: usize,
    /// No new call starts after this.
    pub deadline: Instant,
    /// Nodes built at once.
    pub jobs: usize,
    /// Calls per node to get under the line size.
    pub tries: usize,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct CompressReport {
    pub calls: usize,
    pub compressed: usize,
    pub verbatim: usize,
    pub fallbacks: usize,
    pub failures: usize,
    pub stored_by_others: usize,
    pub pending_after: usize,
    pub error: Option<String>,
}

/// Build missing summaries until nothing is buildable, the budget runs out,
/// or `stop` is set. A failed call leaves its node unbuilt for a later turn.
pub async fn compress(
    memory: &mut ConversationMemory,
    pool: &PgPool,
    compressor: &dyn Compressor,
    budget: CompressBudget,
    stop: &AtomicBool,
) -> CompressReport {
    let mut report = CompressReport::default();
    let mut skip = HashSet::new();
    loop {
        let plan = memory.tree.plan(budget.jobs.max(1), &skip);
        report.verbatim += plan.verbatim.len();
        if let Err(error) = adopt_stored(memory, pool, &plan.verbatim, &mut report).await {
            report.error = Some(error.to_string());
            break;
        }
        let remaining = budget.max_calls.saturating_sub(report.calls);
        if plan.build.is_empty()
            || remaining == 0
            || Instant::now() >= budget.deadline
            || stop.load(Ordering::SeqCst)
        {
            break;
        }
        let jobs: Vec<(Part, CompressorRequest)> = plan
            .build
            .into_iter()
            .take(remaining)
            .filter_map(|part| memory.tree.request(part).map(|request| (part, request)))
            .collect();
        if jobs.is_empty() {
            break;
        }
        let results = futures::future::join_all(jobs.iter().map(|(_, request)| {
            build_line(compressor, request, budget.tries.max(1))
        }))
        .await;
        let mut resolved = Vec::new();
        for ((part, _), (result, calls)) in jobs.into_iter().zip(results) {
            report.calls += calls;
            match result {
                Ok(reply) => {
                    let (line, source) = memory.tree.line_from_reply(part, &reply);
                    if source == NodeSource::Fallback {
                        report.fallbacks += 1;
                    } else {
                        report.compressed += 1;
                    }
                    resolved.push(memory.tree.resolve(part, line, source));
                }
                Err(error) => {
                    report.failures += 1;
                    skip.insert(part);
                    tracing::warn!(
                        target: "hsm_chat_memory",
                        scope = ?memory.scope,
                        level = part.level,
                        index = part.index,
                        %error,
                        "chat memory compressor call failed; the node stays unbuilt until a later turn"
                    );
                }
            }
        }
        if let Err(error) = adopt_stored(memory, pool, &resolved, &mut report).await {
            report.error = Some(error.to_string());
            break;
        }
    }
    report.pending_after = memory.tree.pending();
    report
}

async fn adopt_stored(
    memory: &mut ConversationMemory,
    pool: &PgPool,
    resolved: &[ResolvedNode],
    report: &mut CompressReport,
) -> Result<(), sqlx::Error> {
    for (part, node) in memory.persist(pool, resolved).await? {
        if memory.tree.node(part) != Some(&node) {
            if memory
                .tree
                .node(part)
                .is_some_and(|mine| mine.text != node.text)
            {
                report.stored_by_others += 1;
            }
            memory.tree.adopt(part, node);
        }
    }
    Ok(())
}

/// One node: ask, and while the line is over the size, show the model where
/// it must end. Returns the shortest answer and the calls made.
async fn build_line(
    compressor: &dyn Compressor,
    request: &CompressorRequest,
    tries: usize,
) -> (Result<String, String>, usize) {
    let limit = super::chat_memory::NODE_BYTES;
    let mut turns = vec![CompressorTurn::User(request.user.clone())];
    let mut answers: Vec<String> = Vec::new();
    let mut calls = 0;
    loop {
        calls += 1;
        let reply = match compressor.complete(request.system, &turns).await {
            Ok(reply) => reply,
            Err(error) if answers.is_empty() => return (Err(error), calls),
            Err(_) => break,
        };
        let line = reply.trim().to_owned();
        let size = line.len();
        answers.push(line.clone());
        if size <= limit || line.is_empty() || answers.len() >= tries {
            break;
        }
        turns.push(CompressorTurn::Assistant(reply));
        turns.push(CompressorTurn::User(over_limit(
            size,
            limit,
            cut_bytes(&line, limit),
        )));
    }
    let shortest = answers
        .into_iter()
        .filter(|answer| !answer.is_empty())
        .min_by_key(String::len)
        .unwrap_or_default();
    (Ok(shortest), calls)
}

/// The compressor of an AgentChat run: plain provider attempts through the
/// run's company gateway (spend, budget and tenant scope as the turn), each
/// journaled under the run's own `company-chat-memory-…` session so its turn
/// numbers never collide with the executor's.
pub struct GatewayCompressor {
    service: super::agent_transport_adapter::HttpChatService,
    session_id: String,
    trace: hsm_agent_transport::TraceContext,
    turn: AtomicU64,
}

impl GatewayCompressor {
    pub fn new(
        pool: PgPool,
        company_id: Uuid,
        run_id: Uuid,
        transport_config: super::agent_transport_adapter::ChatTransportConfig,
        gateway: super::model_gateway::ActiveLlmGateway,
    ) -> Result<Self, String> {
        let session_id = memory_session_id(company_id, run_id);
        let scope = super::tool_cycle_journal::ToolCycleJournalRunScope::new(
            pool,
            company_id,
            None,
            run_id,
            session_id.clone(),
        )
        .map_err(|error| error.to_string())?;
        let journal = Arc::new(super::agent_transport_adapter::RunScopeDispatchJournal::new(scope));
        Ok(Self {
            service: super::agent_transport_adapter::HttpChatService::with_company_gateway(
                transport_config,
                journal,
                gateway,
            ),
            session_id,
            trace: hsm_agent_transport::TraceContext::for_run(
                company_id.to_string(),
                run_id.to_string(),
            ),
            turn: AtomicU64::new(0),
        })
    }
}

/// The journal session of a run's memory compressor.
#[must_use]
pub fn memory_session_id(company_id: Uuid, run_id: Uuid) -> String {
    format!("company-chat-memory-{company_id}-{run_id}")
}

#[async_trait]
impl Compressor for GatewayCompressor {
    async fn complete(&self, system: &str, turns: &[CompressorTurn]) -> Result<String, String> {
        use hsm_agent_transport::{ChatMessage, ChatRole};
        let turn = self.turn.fetch_add(1, Ordering::SeqCst) + 1;
        let mut messages = Vec::with_capacity(turns.len() + 1);
        messages.push(ChatMessage::text(ChatRole::System, system));
        for item in turns {
            messages.push(match item {
                CompressorTurn::User(text) => ChatMessage::text(ChatRole::User, text.clone()),
                CompressorTurn::Assistant(text) => {
                    ChatMessage::text(ChatRole::Assistant, text.clone())
                }
            });
        }
        let (events, _stream) = hsm_agent_core::EventSink::noop(self.session_id.clone());
        let attempt = hsm_agent_transport::ProviderAttempt {
            messages,
            detached_call_ids: Vec::new(),
            tools: Vec::new(),
            tool_choice: hsm_agent_transport::ToolChoice::Auto,
            recovery_capability: hsm_agent_transport::RecoveryCapability::ReconcileOnly,
            idempotency_key: format!("{}:{turn}", self.session_id),
            attempt: 1,
            max_attempts: 1,
            events,
            trace: self.trace.clone(),
        };
        let mut service = self.service.clone();
        let response = service
            .call(attempt)
            .await
            .map_err(|error| error.to_string())?;
        Ok(response.message)
    }
}

/// The compressor of a task-worker run (bot-team members): the worker's own
/// `LlmClient`, which inside the run's gateway scope uses the run's host
/// model binding, provider capacity and budget like the worker's turn.
pub struct LlmClientCompressor {
    client: crate::llm::client::LlmClient,
}

impl LlmClientCompressor {
    pub fn from_environment() -> Result<Self, String> {
        crate::llm::client::LlmClient::new()
            .map(|client| Self { client })
            .map_err(|error| error.to_string())
    }
}

#[async_trait]
impl Compressor for LlmClientCompressor {
    async fn complete(&self, system: &str, turns: &[CompressorTurn]) -> Result<String, String> {
        use crate::llm::client::{LlmRequest, Message};
        let mut messages = Vec::with_capacity(turns.len() + 1);
        messages.push(Message::system(system));
        for item in turns {
            messages.push(match item {
                CompressorTurn::User(text) => Message::user(text.clone()),
                CompressorTurn::Assistant(text) => Message::assistant(text.clone()),
            });
        }
        let request = LlmRequest {
            messages,
            temperature: 0.2,
            max_tokens: Some(400),
            ..Default::default()
        };
        self.client
            .chat(request)
            .await
            .map(|response| response.content)
            .map_err(|error| error.to_string())
    }
}

/// Per-turn compressor limits; deployment overrides are bounded.
#[must_use]
pub fn turn_budget(turn_timeout: std::time::Duration) -> CompressBudget {
    let max_calls = std::env::var("HSM_CHAT_MEMORY_COMPRESSOR_CALLS")
        .ok()
        .and_then(|value| value.trim().parse::<usize>().ok())
        .unwrap_or(8)
        .min(32);
    let seconds = std::env::var("HSM_CHAT_MEMORY_COMPRESSOR_SECS")
        .ok()
        .and_then(|value| value.trim().parse::<u64>().ok())
        .unwrap_or(120)
        .clamp(1, 3_600);
    let window = std::time::Duration::from_secs(seconds).min(turn_timeout);
    CompressBudget {
        max_calls,
        deadline: Instant::now() + window,
        jobs: 4,
        tries: 3,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    async fn seed(pool: &PgPool) -> (Uuid, Uuid) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug, display_name) VALUES($1, 'Memory Co') RETURNING id",
        )
        .bind(format!("memory-{}", Uuid::new_v4()))
        .fetch_one(pool)
        .await
        .expect("company");
        let thread_id: Uuid = sqlx::query_scalar(
            "INSERT INTO chat_threads(company_id, actor) VALUES($1, 'owner') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .expect("thread");
        (company_id, thread_id)
    }

    async fn say(pool: &PgPool, thread_id: Uuid, role: &str, content: &str) {
        sqlx::query(
            "INSERT INTO chat_thread_messages(thread_id, role, content, created_at)
             VALUES($1, $2, $3, clock_timestamp())",
        )
        .bind(thread_id)
        .bind(role)
        .bind(content)
        .execute(pool)
        .await
        .expect("message");
    }

    /// Answers every request with a short line naming the step, and records
    /// what it was asked.
    struct Scripted {
        asked: Mutex<Vec<String>>,
        fail: bool,
    }

    #[async_trait]
    impl Compressor for Scripted {
        async fn complete(&self, _system: &str, turns: &[CompressorTurn]) -> Result<String, String> {
            let CompressorTurn::User(text) = &turns[0] else {
                unreachable!()
            };
            self.asked.lock().unwrap().push(text.clone());
            if self.fail {
                return Err("provider down".into());
            }
            let n = self.asked.lock().unwrap().len();
            Ok(format!("summary {n}: {}", "z".repeat(300)))
        }
    }

    fn budget() -> CompressBudget {
        CompressBudget {
            max_calls: 100,
            deadline: Instant::now() + std::time::Duration::from_secs(60),
            jobs: 4,
            tries: 3,
        }
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn the_whole_thread_reaches_the_view_not_only_the_last_twenty_turns(pool: PgPool) {
        let (company_id, thread_id) = seed(&pool).await;
        say(&pool, thread_id, "user", "the launch codename is BLUE HERON; remember it").await;
        say(&pool, thread_id, "assistant", "noted: BLUE HERON").await;
        for turn in 0..30 {
            say(&pool, thread_id, "user", &format!("status check {turn}")).await;
            say(&pool, thread_id, "assistant", &format!("all green {turn}")).await;
        }
        say(&pool, thread_id, "system", "[typed-controller] diagnostic").await;

        let memory = ConversationMemory::open(&pool, company_id, MemoryScope::Thread(thread_id)).await.unwrap();
        assert_eq!(memory.tree.len(), 62, "system rows are not conversation");
        let view = memory.render();
        assert!(view.contains("0+1|user: the launch codename is BLUE HERON"), "{view}");
        assert!(view.contains("61+1|talk: all green 29"), "{view}");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn projection_keeps_sequences_stable_across_turns(pool: PgPool) {
        let (company_id, thread_id) = seed(&pool).await;
        say(&pool, thread_id, "user", "first").await;
        ConversationMemory::open(&pool, company_id, MemoryScope::Thread(thread_id)).await.unwrap();
        say(&pool, thread_id, "assistant", "second").await;
        let memory = ConversationMemory::open(&pool, company_id, MemoryScope::Thread(thread_id)).await.unwrap();
        assert_eq!(memory.tree.len(), 2);
        assert_eq!(memory.zoom(&pool, 0, 1).await.unwrap(), "0+0|user: first");
        assert_eq!(memory.zoom(&pool, 1, 1).await.unwrap(), "1+0|talk: second");
        let again = ConversationMemory::open(&pool, company_id, MemoryScope::Thread(thread_id)).await.unwrap();
        assert_eq!(again.tree.len(), 2, "reopening must not project twice");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn compressed_summaries_are_stored_and_serve_the_next_turn(pool: PgPool) {
        let (company_id, thread_id) = seed(&pool).await;
        for turn in 0..4 {
            say(&pool, thread_id, "user", &format!("long question {turn} {}", "q".repeat(700))).await;
            say(&pool, thread_id, "assistant", &format!("long answer {turn} {}", "a".repeat(700))).await;
        }
        let mut memory = ConversationMemory::open(&pool, company_id, MemoryScope::Thread(thread_id)).await.unwrap();
        let compressor = Scripted { asked: Mutex::new(Vec::new()), fail: false };
        let report = compress(&mut memory, &pool, &compressor, budget(), &AtomicBool::new(false)).await;
        assert_eq!(report.error, None);
        assert!(report.compressed >= 8, "{report:?}");
        assert_eq!(report.pending_after, 0, "{report:?}");
        let asked = compressor.asked.lock().unwrap().clone();
        assert!(asked[0].starts_with("<chat>\n\n</chat>"), "the first leaf has no context: {}", asked[0]);
        assert!(asked[1].starts_with("<chat>\nsummary 1:"), "the next leaf sees the view so far: {}", asked[1]);

        let next = ConversationMemory::open(&pool, company_id, MemoryScope::Thread(thread_id)).await.unwrap();
        let view = next.render();
        assert!(view.contains("summary 1:"), "{view}");
        assert!(!view.contains("not summarized yet"), "{view}");
        let recent = next.recent_messages(2);
        assert_eq!(recent.len(), 2, "summarized messages still feed skill routing");
        assert!(recent[1].0 == "assistant" && recent[1].1.starts_with("long answer 3"), "{recent:?}");
        let stored: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM conversation_memory_nodes WHERE thread_id=$1",
        )
        .bind(thread_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(stored >= 8 + 4, "leaves and merges are stored: {stored}");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_failing_compressor_leaves_nodes_unbuilt_without_failing_the_turn(pool: PgPool) {
        let (company_id, thread_id) = seed(&pool).await;
        say(&pool, thread_id, "user", &"long ".repeat(200)).await;
        let mut memory = ConversationMemory::open(&pool, company_id, MemoryScope::Thread(thread_id)).await.unwrap();
        let compressor = Scripted { asked: Mutex::new(Vec::new()), fail: true };
        let report = compress(&mut memory, &pool, &compressor, budget(), &AtomicBool::new(false)).await;
        assert_eq!(report.failures, 1, "{report:?}");
        assert_eq!(report.calls, 1, "a failed node is not retried in the same pass");
        assert!(memory.render().contains("not summarized yet"));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn the_log_and_tree_refuse_gaps_and_unknown_children(pool: PgPool) {
        let (company_id, thread_id) = seed(&pool).await;
        say(&pool, thread_id, "user", "hello").await;
        let message_id: Uuid =
            sqlx::query_scalar("SELECT id FROM chat_thread_messages WHERE thread_id=$1")
                .bind(thread_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        let gap = sqlx::query(
            "INSERT INTO conversation_memory_log(company_id, scope_kind, scope_id, thread_id, seq,
                 thread_message_id, kind)
             VALUES($1,'thread',$2,$2,5,$3,'user')",
        )
        .bind(company_id)
        .bind(thread_id)
        .bind(message_id)
        .execute(&pool)
        .await;
        assert!(gap.is_err(), "a sequence gap must be refused");
        let orphan = sqlx::query(
            "INSERT INTO conversation_memory_nodes(company_id, scope_kind, scope_id, thread_id, level,
                 idx, summary_text, source, algorithm_version, source_oldest_at)
             VALUES($1,'thread',$2,$2,1,0,'x','compressor','optchat-v1',now())",
        )
        .bind(company_id)
        .bind(thread_id)
        .execute(&pool)
        .await;
        assert!(orphan.is_err(), "a merge without children must be refused");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_room_memory_names_speakers_and_honours_moderation(pool: PgPool) {
        let (company_id, _) = seed(&pool).await;
        let channel_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_channels(company_id, kind, name, created_by)
             VALUES($1, 'named', 'zeron-group:launch', 'owner') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("room");
        let agent_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id, name, role, status)
             VALUES($1, 'Ana', 'worker', 'active') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("agent");
        let mut ids = Vec::new();
        for (sequence, (sender, body)) in [
            ("owner".to_owned(), "ship it Friday"),
            (agent_id.to_string(), "on it"),
            ("owner".to_owned(), "my card number is 4111"),
        ]
        .into_iter()
        .enumerate()
        {
            let id: Uuid = sqlx::query_scalar(
                "INSERT INTO agent_channel_messages(company_id, channel_id, sequence, sender,
                     idempotency_key, body, attachment_refs)
                 VALUES($1,$2,$3,$4,$5,$6,'[]'::jsonb) RETURNING id",
            )
            .bind(company_id)
            .bind(channel_id)
            .bind(sequence as i64)
            .bind(&sender)
            .bind(format!("room-{sequence}"))
            .bind(body)
            .fetch_one(&pool)
            .await
            .expect("room message");
            ids.push(id);
        }
        sqlx::query(
            "INSERT INTO agent_channel_moderation_events(company_id, message_id, sequence, action, actor, reason)
             VALUES($1,$2,0,'hide','owner','pasted a secret')",
        )
        .bind(company_id)
        .bind(ids[2])
        .execute(&pool)
        .await
        .expect("moderation");

        let memory = ConversationMemory::open(&pool, company_id, MemoryScope::Room(channel_id))
            .await
            .unwrap();
        let view = memory.render();
        assert!(view.contains("0+1|user: owner: ship it Friday"), "{view}");
        assert!(view.contains("1+1|talk: Ana: on it"), "the bot speaks as talk, by name: {view}");
        assert!(!view.contains("4111"), "a hidden message never reaches the view: {view}");
        assert!(memory.zoom(&pool, 2, 1).await.unwrap().contains("not visible"));
        assert_eq!(memory.zoom(&pool, 1, 1).await.unwrap(), "1+0|talk: Ana: on it");
    }
}
