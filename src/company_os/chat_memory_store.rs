//! Postgres side of the AgentChat summary-tree memory ([`chat_memory`]).
//!
//! `chat_thread_messages` stays the conversation's authority. Before a turn,
//! [`ThreadMemory::open`] projects every user/assistant message not yet in
//! `chat_thread_memory_log` onto the next dense sequence numbers (under the
//! thread lock, in one transaction), then loads the log and the stored
//! summaries into a [`Tree`]. The turn renders its view from summaries already
//! stored, so it never waits on the compressor; [`compress`] builds the
//! missing ones alongside the turn, through the run's own governed model
//! gateway, for the turns that follow.
//!
//! [`chat_memory`]: super::chat_memory

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Instant;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use hsm_agent_transport::tower::Service;
use sqlx::PgPool;
use uuid::Uuid;

use super::chat_memory::{
    cap_text, cut_bytes, over_limit, CompressorRequest, Limits, LogEntry, MessageKind, Node,
    NodeSource, Part, ResolvedNode, Tree, Zoom, ALGORITHM, MESSAGE_CAP_CHARS,
};

/// Newest messages whose text is always loaded, for [`ThreadMemory::recent_messages`].
const RECENT_TEXT: usize = 6;

/// One AgentChat thread's memory, loaded for a turn.
pub struct ThreadMemory {
    pub company_id: Uuid,
    pub thread_id: Uuid,
    pub tree: Tree,
    /// Messages older than this are past the company's retention window.
    pub retention_cutoff: Option<DateTime<Utc>>,
}

#[derive(sqlx::FromRow)]
struct LogRow {
    seq: i64,
    kind: String,
    content_bytes: i32,
    at: DateTime<Utc>,
}

#[derive(sqlx::FromRow)]
struct NodeRow {
    level: i16,
    idx: i64,
    summary_text: String,
    source_oldest_at: DateTime<Utc>,
}

impl ThreadMemory {
    /// Project new messages into the log and load the tree. `NotFound` when
    /// the thread is not this company's.
    pub async fn open(pool: &PgPool, company_id: Uuid, thread_id: Uuid) -> Result<Self, sqlx::Error> {
        Self::load(pool, company_id, thread_id, true).await
    }

    /// Load the tree without projecting (for read-only tools).
    pub async fn read(pool: &PgPool, company_id: Uuid, thread_id: Uuid) -> Result<Self, sqlx::Error> {
        Self::load(pool, company_id, thread_id, false).await
    }

    async fn load(
        pool: &PgPool,
        company_id: Uuid,
        thread_id: Uuid,
        project: bool,
    ) -> Result<Self, sqlx::Error> {
        let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id).await?;
        let lock = if project { " FOR UPDATE" } else { "" };
        sqlx::query_scalar::<_, Uuid>(&format!(
            "SELECT id FROM chat_threads WHERE company_id=$1 AND id=$2{lock}"
        ))
        .bind(company_id)
        .bind(thread_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(sqlx::Error::RowNotFound)?;

        if project {
            let mut next: i64 = sqlx::query_scalar(
                "SELECT COALESCE(max(seq) + 1, 0) FROM chat_thread_memory_log WHERE thread_id=$1",
            )
            .bind(thread_id)
            .fetch_one(&mut *tx)
            .await?;
            // Projection order, not timestamps, fixes a message's sequence: a
            // row committed late with an early created_at takes the next number.
            let fresh: Vec<(Uuid, String)> = sqlx::query_as(
                r#"SELECT message.id, message.role
                     FROM chat_thread_messages AS message
                    WHERE message.thread_id=$1 AND message.role IN ('user','assistant')
                      AND NOT EXISTS (
                          SELECT 1 FROM chat_thread_memory_log AS entry
                           WHERE entry.message_id = message.id)
                    ORDER BY message.created_at, message.id"#,
            )
            .bind(thread_id)
            .fetch_all(&mut *tx)
            .await?;
            for (message_id, role) in fresh {
                let kind = MessageKind::from_role(&role).map_or("talk", MessageKind::tag);
                sqlx::query(
                    "INSERT INTO chat_thread_memory_log(company_id, thread_id, seq, message_id, kind)
                     VALUES($1,$2,$3,$4,$5)",
                )
                .bind(company_id)
                .bind(thread_id)
                .bind(next)
                .bind(message_id)
                .bind(kind)
                .execute(&mut *tx)
                .await?;
                next += 1;
            }
        }

        let rows: Vec<LogRow> = sqlx::query_as(
            r#"SELECT entry.seq, entry.kind, octet_length(message.content) AS content_bytes,
                      message.created_at AS at
                 FROM chat_thread_memory_log AS entry
                 JOIN chat_thread_messages AS message ON message.id = entry.message_id
                WHERE entry.thread_id=$1
                ORDER BY entry.seq"#,
        )
        .bind(thread_id)
        .fetch_all(&mut *tx)
        .await?;
        let nodes: Vec<NodeRow> = sqlx::query_as(
            r#"SELECT level, idx, summary_text, source_oldest_at
                 FROM chat_thread_memory_nodes
                WHERE thread_id=$1 AND algorithm_version=$2"#,
        )
        .bind(thread_id)
        .bind(ALGORITHM)
        .fetch_all(&mut *tx)
        .await?;
        // Text is needed where no leaf summary exists yet, and for the newest
        // few messages (`recent_messages`).
        let unsummarized: HashMap<i64, String> = sqlx::query_as::<_, (i64, String)>(
            r#"SELECT entry.seq, message.content
                 FROM chat_thread_memory_log AS entry
                 JOIN chat_thread_messages AS message ON message.id = entry.message_id
                WHERE entry.thread_id=$1
                  AND (entry.seq >= $3 OR NOT EXISTS (
                      SELECT 1 FROM chat_thread_memory_nodes AS node
                       WHERE node.thread_id = entry.thread_id AND node.level = 0
                         AND node.idx = entry.seq AND node.algorithm_version = $2))"#,
        )
        .bind(thread_id)
        .bind(ALGORITHM)
        .bind(rows.len() as i64 - RECENT_TEXT as i64)
        .fetch_all(&mut *tx)
        .await?
        .into_iter()
        .collect();
        let retention_cutoff: Option<DateTime<Utc>> =
            sqlx::query_scalar("SELECT public.company_retention_cutoff($1, 'messages')")
                .bind(company_id)
                .fetch_one(&mut *tx)
                .await?;
        tx.commit().await?;

        let mut text = unsummarized;
        let log = rows
            .into_iter()
            .enumerate()
            .map(|(position, row)| {
                if row.seq != position as i64 {
                    return Err(sqlx::Error::Protocol(format!(
                        "chat memory log is missing message {position}; refusing to renumber"
                    )));
                }
                let kind = MessageKind::from_tag(&row.kind).unwrap_or(MessageKind::Talk);
                Ok(LogEntry {
                    kind,
                    bytes: kind.tag().len() + 2 + usize::try_from(row.content_bytes).unwrap_or(0),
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
            thread_id,
            tree: Tree::new(log, nodes, Limits::default()),
            retention_cutoff,
        })
    }

    /// The view as the model sees it this turn.
    #[must_use]
    pub fn render(&self) -> String {
        self.tree.render(self.retention_cutoff)
    }

    /// The newest `n` (at most six) messages, oldest first, as
    /// `(role, content)` for advisory consumers such as skill routing. Not
    /// model context: the view is.
    #[must_use]
    pub fn recent_messages(&self, n: usize) -> Vec<(String, String)> {
        let mut recent: Vec<(String, String)> = (0..self.tree.len())
            .rev()
            .filter_map(|seq| self.tree.entry(seq))
            .filter(|entry| self.retention_cutoff.is_none_or(|cutoff| entry.at > cutoff))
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
        let mut tx =
            company_os_core::database::begin_tenant_transaction(pool, self.company_id).await?;
        for item in resolved {
            let level = i16::try_from(item.part.level)
                .map_err(|_| sqlx::Error::Protocol("chat memory level overflow".into()))?;
            let idx = i64::try_from(item.part.index)
                .map_err(|_| sqlx::Error::Protocol("chat memory index overflow".into()))?;
            sqlx::query(
                r#"INSERT INTO chat_thread_memory_nodes(
                       company_id, thread_id, level, idx, summary_text, source,
                       algorithm_version, source_oldest_at
                   ) VALUES($1,$2,$3,$4,$5,$6,$7,$8)
                   ON CONFLICT (thread_id, level, idx) DO NOTHING"#,
            )
            .bind(self.company_id)
            .bind(self.thread_id)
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
                "SELECT summary_text, source_oldest_at FROM chat_thread_memory_nodes
                  WHERE thread_id=$1 AND level=$2 AND idx=$3",
            )
            .bind(self.thread_id)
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
        match self.tree.zoom(id, n, self.retention_cutoff) {
            Zoom::Lines(lines) => Ok(lines),
            Zoom::Refused(reason) => Ok(reason),
            Zoom::Message(seq) => {
                let mut tx =
                    company_os_core::database::begin_tenant_transaction(pool, self.company_id)
                        .await?;
                let content: String = sqlx::query_scalar(
                    r#"SELECT message.content
                         FROM chat_thread_memory_log AS entry
                         JOIN chat_thread_messages AS message ON message.id = entry.message_id
                        WHERE entry.thread_id=$1 AND entry.seq=$2"#,
                )
                .bind(self.thread_id)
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
            Some(at) if self.retention_cutoff.is_none_or(|cutoff| at > cutoff) => {
                format!("{id}: {}", at.to_rfc2822())
            }
            Some(_) => format!("Message {id} is past this company's retention window."),
            None => format!("No message {id}."),
        }
    }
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
    memory: &mut ThreadMemory,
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
                        thread_id = %memory.thread_id,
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
    memory: &mut ThreadMemory,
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

        let memory = ThreadMemory::open(&pool, company_id, thread_id).await.unwrap();
        assert_eq!(memory.tree.len(), 62, "system rows are not conversation");
        let view = memory.render();
        assert!(view.contains("0+1|user: the launch codename is BLUE HERON"), "{view}");
        assert!(view.contains("61+1|talk: all green 29"), "{view}");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn projection_keeps_sequences_stable_across_turns(pool: PgPool) {
        let (company_id, thread_id) = seed(&pool).await;
        say(&pool, thread_id, "user", "first").await;
        ThreadMemory::open(&pool, company_id, thread_id).await.unwrap();
        say(&pool, thread_id, "assistant", "second").await;
        let memory = ThreadMemory::open(&pool, company_id, thread_id).await.unwrap();
        assert_eq!(memory.tree.len(), 2);
        assert_eq!(memory.zoom(&pool, 0, 1).await.unwrap(), "0+0|user: first");
        assert_eq!(memory.zoom(&pool, 1, 1).await.unwrap(), "1+0|talk: second");
        let again = ThreadMemory::open(&pool, company_id, thread_id).await.unwrap();
        assert_eq!(again.tree.len(), 2, "reopening must not project twice");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn compressed_summaries_are_stored_and_serve_the_next_turn(pool: PgPool) {
        let (company_id, thread_id) = seed(&pool).await;
        for turn in 0..4 {
            say(&pool, thread_id, "user", &format!("long question {turn} {}", "q".repeat(700))).await;
            say(&pool, thread_id, "assistant", &format!("long answer {turn} {}", "a".repeat(700))).await;
        }
        let mut memory = ThreadMemory::open(&pool, company_id, thread_id).await.unwrap();
        let compressor = Scripted { asked: Mutex::new(Vec::new()), fail: false };
        let report = compress(&mut memory, &pool, &compressor, budget(), &AtomicBool::new(false)).await;
        assert_eq!(report.error, None);
        assert!(report.compressed >= 8, "{report:?}");
        assert_eq!(report.pending_after, 0, "{report:?}");
        let asked = compressor.asked.lock().unwrap().clone();
        assert!(asked[0].starts_with("<chat>\n\n</chat>"), "the first leaf has no context: {}", asked[0]);
        assert!(asked[1].starts_with("<chat>\nsummary 1:"), "the next leaf sees the view so far: {}", asked[1]);

        let next = ThreadMemory::open(&pool, company_id, thread_id).await.unwrap();
        let view = next.render();
        assert!(view.contains("summary 1:"), "{view}");
        assert!(!view.contains("not summarized yet"), "{view}");
        let recent = next.recent_messages(2);
        assert_eq!(recent.len(), 2, "summarized messages still feed skill routing");
        assert!(recent[1].0 == "assistant" && recent[1].1.starts_with("long answer 3"), "{recent:?}");
        let stored: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM chat_thread_memory_nodes WHERE thread_id=$1",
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
        let mut memory = ThreadMemory::open(&pool, company_id, thread_id).await.unwrap();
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
            "INSERT INTO chat_thread_memory_log(company_id, thread_id, seq, message_id, kind)
             VALUES($1,$2,5,$3,'user')",
        )
        .bind(company_id)
        .bind(thread_id)
        .bind(message_id)
        .execute(&pool)
        .await;
        assert!(gap.is_err(), "a sequence gap must be refused");
        let orphan = sqlx::query(
            "INSERT INTO chat_thread_memory_nodes(company_id, thread_id, level, idx, summary_text,
                 source, algorithm_version, source_oldest_at)
             VALUES($1,$2,1,0,'x','compressor','optchat-v1',now())",
        )
        .bind(company_id)
        .bind(thread_id)
        .execute(&pool)
        .await;
        assert!(orphan.is_err(), "a merge without children must be refused");
    }
}
