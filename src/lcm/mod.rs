//! LCM: Lossless Context Management
//!
//! A deterministic architecture for LLM memory management based on:
//! - Hierarchical Summary DAG (Directed Acyclic Graph)
//! - Dual-state memory: Immutable Store + Active Context
//! - Lossless retrievability via provenance pointers
//! - Operator-level recursion (llm_map, agentic_map)
//! - Two-tier compaction (soft/hard thresholds)

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

pub mod agent_context_gate;
pub mod guideline_snapshot;
pub mod operators;
pub mod recall_tools;
pub mod semantic_quality;
pub mod storage;

pub use operators::{AgenticMap, LlmMap};
pub use storage::{LcmStorage, SqliteStorage};

/// Unique identifier for nodes in the DAG
pub type NodeId = String;

/// Types of nodes in the context DAG
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum NodeType {
    /// Original message (user, assistant, or tool)
    Message {
        role: String,
        content: String,
        tokens: usize,
    },
    /// Summary of message spans (leaf or condensed)
    Summary {
        kind: SummaryKind,
        summary_text: String,
        tokens: usize,
        /// IDs of source nodes this summary covers
        source_ids: Vec<NodeId>,
    },
    /// Large file reference with exploration summary
    LargeFile {
        path: String,
        file_id: String,
        mime_type: String,
        token_count: usize,
        exploration_summary: String,
    },
    /// Lossless compaction marker injected into the active window after a compaction
    /// event. Tells the agent exactly which node IDs were archived and provides a
    /// brief summary. The agent can retrieve any of them with the `lcm_recall` tool.
    CompactionPointer {
        /// IDs of the original message nodes that were compacted out of the active window.
        archived_node_ids: Vec<NodeId>,
        /// Brief text summary of the archived span.
        summary_text: String,
        /// Estimated token cost of rendering this pointer in the context.
        tokens: usize,
        /// Admission receipt from the semantic-quality gate: loss report,
        /// summary source IDs, and the rollback pointer to the pre-compaction
        /// leaf. `None` only for pointers persisted before the gate existed.
        #[serde(default)]
        admission: Option<semantic_quality::CompactionAdmission>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum SummaryKind {
    /// Direct summary of a span of messages
    Leaf,
    /// Higher-order summary of other summaries
    Condensed,
}

/// A node in the hierarchical DAG
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DagNode {
    pub id: NodeId,
    pub node_type: NodeType,
    pub created_at: DateTime<Utc>,
    /// Parent nodes (for summaries, this is what they summarize)
    pub parents: Vec<NodeId>,
    /// Child nodes (for navigation)
    pub children: Vec<NodeId>,
    /// Whether this node is in the active context window
    pub in_active_context: bool,
    /// Depth in the DAG (0 for root messages)
    pub depth: u32,
}

/// The hierarchical DAG structure
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ContextDag {
    /// All nodes indexed by ID
    pub nodes: HashMap<NodeId, DagNode>,
    /// Root nodes (original messages not covered by any summary)
    pub roots: Vec<NodeId>,
    /// Current leaf nodes (most recent)
    pub leaves: Vec<NodeId>,
    /// Total estimated tokens in the DAG
    pub total_tokens: usize,
}

/// Configuration for LCM thresholds
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LcmConfig {
    /// Soft threshold: trigger async compaction (% of context_limit)
    pub soft_threshold_percent: f32,
    /// Hard threshold: block and force compaction (% of context_limit)
    pub hard_threshold_percent: f32,
    /// Context window limit (e.g., 4096, 8192, 32768, 262144)
    pub context_limit: usize,
    /// Large file threshold in tokens (> this gets exploration summary)
    pub large_file_threshold: usize,
    /// Number of recent messages to keep uncompressed
    pub keep_recent_count: usize,
    /// Max depth for summary condensation
    pub max_summary_depth: u32,
    /// Nodes that must be observed after a deferred candidate is planned
    /// before trajectory validation runs (soft-threshold lane).
    pub validation_observation_turns: usize,
    /// Company-adopted guideline rules loaded by the host at construction
    /// (the LCM itself has no database access). Rules only add markers.
    #[serde(default)]
    pub guideline_rules: Vec<semantic_quality::GuidelineRule>,
}

impl Default for LcmConfig {
    fn default() -> Self {
        Self {
            soft_threshold_percent: 0.75,
            hard_threshold_percent: 0.85,
            context_limit: 262_144, // 262K tokens
            large_file_threshold: 25_000,
            keep_recent_count: 6,
            max_summary_depth: 3,
            validation_observation_turns: 2,
            guideline_rules: Vec::new(),
        }
    }
}

/// Statistics for context usage
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ContextStats {
    pub message_count: usize,
    pub summary_count: usize,
    pub large_file_count: usize,
    pub estimated_tokens: usize,
    pub limit_tokens: usize,
    pub percent_used: f32,
    pub regular_tokens: usize,
    pub cache_read_tokens: usize,
    pub cache_write_tokens: usize,
    pub has_summary: bool,
}

/// LCM Context Manager
pub struct LcmContext {
    /// The hierarchical DAG
    pub dag: ContextDag,
    /// Configuration
    pub config: LcmConfig,
    /// Storage backend
    pub storage: Box<dyn LcmStorage + Send + Sync>,
    /// Current active context window (node IDs in order)
    pub active_window: Vec<NodeId>,
    /// Recursion depth for sub-agents
    pub recursion_depth: u32,
    /// Maximum allowed recursion
    pub max_recursion_depth: u32,
    /// Deferred-compaction candidate planned at the soft threshold and not
    /// yet installed (trajectory-grounded validation pending).
    pending_compaction: Option<PendingLcmCompaction>,
}

/// A planned-but-not-installed compaction: summary and marker inventory are
/// frozen at plan time; the window keeps growing while the trajectory is
/// observed. Install still requires semantic-quality admission.
struct PendingLcmCompaction {
    to_summarize: Vec<NodeId>,
    summary_text: String,
    markers: Vec<semantic_quality::Marker>,
    /// `active_window.len()` at plan time; nodes past it are the observed
    /// trajectory, and the kept window at plan time is the preserved tail.
    planned_window_len: usize,
    repaired: bool,
}

/// Validation evidence attached to a deferred install, mirrored after
/// `hsm_agent_context::ValidationReport`.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct DeferredValidation {
    /// Nodes observed between planning and installation.
    pub observed_turns: usize,
    /// Misses found by the last validation pass (empty on a clean install).
    pub misses: Vec<String>,
    /// Whether a targeted repair widened the summary before installation.
    pub repaired: bool,
    /// Installed by the hard-threshold blocking path.
    pub forced: bool,
}

impl std::fmt::Debug for LcmContext {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LcmContext")
            .field("dag_nodes", &self.dag.nodes.len())
            .field("active_window", &self.active_window.len())
            .field("recursion_depth", &self.recursion_depth)
            .finish_non_exhaustive()
    }
}

impl LcmContext {
    pub async fn new(storage: Box<dyn LcmStorage + Send + Sync>) -> anyhow::Result<Self> {
        let dag = storage
            .load_dag()
            .await
            .unwrap_or_default()
            .unwrap_or_default();

        Ok(Self {
            dag,
            config: LcmConfig::default(),
            storage,
            active_window: Vec::new(),
            recursion_depth: 0,
            max_recursion_depth: 10,
            pending_compaction: None,
        })
    }

    /// Synchronous constructor that skips the stored-DAG load — for hosts
    /// whose construction is not async (e.g. tool registration at engine
    /// startup) and whose storage starts empty anyway.
    pub fn new_unloaded(storage: Box<dyn LcmStorage + Send + Sync>) -> Self {
        Self {
            dag: ContextDag::default(),
            config: LcmConfig::default(),
            storage,
            active_window: Vec::new(),
            recursion_depth: 0,
            max_recursion_depth: 10,
            pending_compaction: None,
        }
    }

    /// Construct the live LCM host with a verified Company OS guideline
    /// snapshot when the bridge is configured. Invalid or cross-company
    /// snapshots fail construction rather than silently disabling learned
    /// admission rules.
    pub async fn new_with_configured_guidelines(
        storage: Box<dyn LcmStorage + Send + Sync>,
    ) -> anyhow::Result<Self> {
        let mut context = Self::new(storage).await?;
        if let Some(rules) = guideline_snapshot::load_configured_rules()? {
            context.config.guideline_rules = rules;
        }
        Ok(context)
    }

    /// Add a message to the context
    pub async fn add_message(&mut self, role: &str, content: &str) -> anyhow::Result<NodeId> {
        let tokens = Self::estimate_tokens(content);
        let node_id = format!(
            "msg_{}_{}",
            Utc::now().timestamp_millis(),
            self.dag.nodes.len()
        );

        let node = DagNode {
            id: node_id.clone(),
            node_type: NodeType::Message {
                role: role.to_string(),
                content: content.to_string(),
                tokens,
            },
            created_at: Utc::now(),
            parents: Vec::new(),
            children: Vec::new(),
            in_active_context: true,
            depth: 0,
        };

        self.dag.nodes.insert(node_id.clone(), node);
        self.dag.leaves.push(node_id.clone());
        self.dag.total_tokens += tokens;
        self.active_window.push(node_id.clone());

        // Persist to storage
        self.storage
            .save_node(&node_id, &self.dag.nodes[&node_id])
            .await?;

        Ok(node_id)
    }

    /// Add a large file with exploration summary
    pub async fn add_large_file(
        &mut self,
        path: &str,
        content: &str,
        mime_type: &str,
    ) -> anyhow::Result<NodeId> {
        let tokens = Self::estimate_tokens(content);
        let file_id = format!(
            "file_{}_{}",
            Utc::now().timestamp_millis(),
            self.dag.nodes.len()
        );

        // Generate exploration summary based on file type
        let exploration_summary = self
            .generate_exploration_summary(path, content, mime_type)
            .await;

        let node = DagNode {
            id: file_id.clone(),
            node_type: NodeType::LargeFile {
                path: path.to_string(),
                file_id: file_id.clone(),
                mime_type: mime_type.to_string(),
                token_count: tokens,
                exploration_summary,
            },
            created_at: Utc::now(),
            parents: Vec::new(),
            children: Vec::new(),
            in_active_context: true,
            depth: 0,
        };

        self.dag.nodes.insert(file_id.clone(), node);
        self.dag.leaves.push(file_id.clone());
        // Large files don't count toward active context tokens (they're external)

        self.storage
            .save_node(&file_id, &self.dag.nodes[&file_id])
            .await?;

        Ok(file_id)
    }

    /// Generate type-aware exploration summary for large files
    async fn generate_exploration_summary(
        &self,
        path: &str,
        content: &str,
        mime_type: &str,
    ) -> String {
        match mime_type {
            "application/json" | "text/json" => Self::summarize_json(content),
            "text/csv" => Self::summarize_csv(content),
            "application/sql" | "text/sql" => Self::summarize_sql(content),
            "text/x-python" | "text/x-rust" | "text/javascript" => {
                Self::summarize_code(path, content)
            }
            _ => Self::summarize_text(content),
        }
    }

    fn summarize_json(content: &str) -> String {
        // Extract schema and shape
        let mut keys = std::collections::HashSet::new();
        if let Ok(value) = serde_json::from_str::<serde_json::Value>(content) {
            Self::extract_json_keys(&value, &mut keys, "");
        }
        format!(
            "[JSON] Schema keys: {}. Size: {} chars",
            keys.into_iter().take(10).collect::<Vec<_>>().join(", "),
            content.len()
        )
    }

    fn extract_json_keys(
        value: &serde_json::Value,
        keys: &mut std::collections::HashSet<String>,
        prefix: &str,
    ) {
        match value {
            serde_json::Value::Object(map) => {
                for (k, v) in map {
                    let full_key = if prefix.is_empty() {
                        k.clone()
                    } else {
                        format!("{}.{}", prefix, k)
                    };
                    keys.insert(full_key.clone());
                    Self::extract_json_keys(v, keys, &full_key);
                }
            }
            serde_json::Value::Array(arr) => {
                for (i, v) in arr.iter().take(3).enumerate() {
                    Self::extract_json_keys(v, keys, &format!("{}[{}]", prefix, i));
                }
            }
            _ => {}
        }
    }

    fn summarize_csv(content: &str) -> String {
        let lines: Vec<&str> = content.lines().take(5).collect();
        let columns = lines.first().map(|l| l.split(',').count()).unwrap_or(0);
        let rows = content.lines().count();
        format!(
            "[CSV] {} columns, ~{} rows. Headers: {}",
            columns,
            rows,
            lines
                .first()
                .unwrap_or(&"N/A")
                .chars()
                .take(100)
                .collect::<String>()
        )
    }

    fn summarize_sql(content: &str) -> String {
        let tables: Vec<&str> = content
            .lines()
            .filter(|l| l.to_uppercase().contains("CREATE TABLE"))
            .take(5)
            .collect();
        format!(
            "[SQL] {} tables defined. Preview: {}",
            tables.len(),
            tables.join("; ").chars().take(150).collect::<String>()
        )
    }

    fn summarize_code(path: &str, content: &str) -> String {
        let functions: Vec<&str> = content
            .lines()
            .filter(|l| {
                l.contains("fn ")
                    || l.contains("function ")
                    || l.contains("def ")
                    || l.contains("class ")
                    || l.contains("struct ")
                    || l.contains("impl ")
            })
            .take(10)
            .map(|l| l.trim())
            .collect();
        format!(
            "[Code: {}] {} functions/types. Signatures: {}",
            path,
            functions.len(),
            functions.join("; ").chars().take(200).collect::<String>()
        )
    }

    fn summarize_text(content: &str) -> String {
        let words: Vec<&str> = content.split_whitespace().take(50).collect();
        format!(
            "[Text] {} chars. Preview: {}...",
            content.len(),
            words.join(" ")
        )
    }

    /// Check if compaction is needed and drive the deferred lane.
    ///
    /// Soft threshold: plan a candidate (no install), observe the trajectory,
    /// validate, repair once, then install through the semantic-quality gate.
    /// Hard threshold: settle the pending candidate now (repair best-effort),
    /// or fall back to the immediate blocking path when nothing is pending.
    pub async fn maybe_compact(&mut self) -> CompactionResult {
        let soft_limit =
            (self.config.context_limit as f32 * self.config.soft_threshold_percent) as usize;
        let hard_limit =
            (self.config.context_limit as f32 * self.config.hard_threshold_percent) as usize;
        let active_tokens = self.active_window_tokens();

        if active_tokens < soft_limit {
            return CompactionResult::NotNeeded;
        }

        if active_tokens >= hard_limit {
            if self.pending_compaction.is_some() {
                self.settle_pending(true).await
            } else {
                self.perform_compaction(true).await
            }
        } else if self.pending_compaction.is_none() {
            self.plan_pending().await
        } else {
            self.settle_pending(false).await
        }
    }

    /// Operator-requested immediate compaction (e.g. a manual `/context
    /// compact`). Settles any pending deferred candidate with best-effort
    /// repair, else runs the blocking path. The semantic-quality gate still
    /// decides — a forced request is not a bypass.
    pub async fn force_compact(&mut self) -> CompactionResult {
        if self.pending_compaction.is_some() {
            self.settle_pending(true).await
        } else {
            self.perform_compaction(true).await
        }
    }

    fn active_window_tokens(&self) -> usize {
        self.active_window
            .iter()
            .filter_map(|id| self.dag.nodes.get(id))
            .map(|node| match &node.node_type {
                NodeType::Message { tokens, .. } => *tokens,
                NodeType::LargeFile { .. } => 0, // External storage
                NodeType::Summary { tokens, .. } => *tokens,
                NodeType::CompactionPointer { tokens, .. } => *tokens,
            })
            .sum()
    }

    /// Oldest window nodes beyond `keep_recent_count`, or `None` when there
    /// is nothing to summarize.
    fn plan_to_summarize(&self) -> Option<Vec<NodeId>> {
        let keep_count = self.config.keep_recent_count;
        if self.active_window.len() <= keep_count {
            return None;
        }
        let to_summarize: Vec<NodeId> = self
            .active_window
            .iter()
            .take(self.active_window.len() - keep_count)
            .cloned()
            .collect();
        (!to_summarize.is_empty()).then_some(to_summarize)
    }

    /// Evidence pinned verbatim into the new compaction pointer: the pinned
    /// lines of every earlier pointer being archived (oldest first, so sinks
    /// never rotate out) plus the critical markers of this window. Bounded
    /// by [`MAX_PINNED_EVIDENCE_LINES`]; each line is already bounded by
    /// `semantic_quality::MAX_EVIDENCE_CHARS`.
    fn pinned_evidence_for(
        &self,
        to_summarize: &[NodeId],
        markers: &[semantic_quality::Marker],
    ) -> Vec<String> {
        let mut lines: Vec<String> = Vec::new();
        for id in to_summarize {
            let Some(node) = self.dag.nodes.get(id) else {
                continue;
            };
            if let NodeType::CompactionPointer { summary_text, .. } = &node.node_type {
                for line in pointer_pinned_lines(summary_text) {
                    if !lines.contains(&line) {
                        lines.push(line);
                    }
                }
            }
        }
        for marker in markers {
            if !semantic_quality::CRITICAL_MARKERS.contains(&marker.kind) {
                continue;
            }
            let evidence = marker.evidence.trim();
            if evidence.is_empty()
                || evidence.starts_with("[LCM COMPACTION:")
                || lines.iter().any(|line| line == evidence)
            {
                continue;
            }
            lines.push(evidence.to_owned());
        }
        lines.truncate(MAX_PINNED_EVIDENCE_LINES);
        lines
    }

    /// Semantic-quality marker inventory over the nodes a compaction would
    /// summarize (evidence that must survive).
    fn inventory_for(&self, to_summarize: &[NodeId]) -> Vec<semantic_quality::Marker> {
        let source_turns: Vec<(String, String)> = to_summarize
            .iter()
            .filter_map(|id| self.dag.nodes.get(id))
            .map(|node| match &node.node_type {
                NodeType::Message { role, content, .. } => (role.clone(), content.clone()),
                NodeType::Summary { summary_text, .. } => ("summary".into(), summary_text.clone()),
                NodeType::CompactionPointer { summary_text, .. } => {
                    ("compaction_pointer".into(), summary_text.clone())
                }
                NodeType::LargeFile {
                    path,
                    exploration_summary,
                    ..
                } => ("file".into(), format!("{path}\n{exploration_summary}")),
            })
            .collect();
        semantic_quality::inventory_markers_with_rules(
            source_turns.iter().map(|(r, c)| (r.as_str(), c.as_str())),
            &self.config.guideline_rules,
        )
    }

    /// Concatenated text view of nodes, for the trajectory validator.
    fn nodes_text(&self, ids: &[NodeId]) -> String {
        ids.iter()
            .filter_map(|id| self.dag.nodes.get(id))
            .map(|node| match &node.node_type {
                NodeType::Message { role, content, .. } => format!("{role}: {content}"),
                NodeType::Summary { summary_text, .. }
                | NodeType::CompactionPointer { summary_text, .. } => summary_text.clone(),
                NodeType::LargeFile {
                    path,
                    exploration_summary,
                    ..
                } => format!("{path}\n{exploration_summary}"),
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Soft-threshold planning: freeze the candidate (summary + markers),
    /// install nothing. The window keeps growing while we observe.
    async fn plan_pending(&mut self) -> CompactionResult {
        let Some(to_summarize) = self.plan_to_summarize() else {
            return CompactionResult::NotEnoughMessages;
        };
        let markers = self.inventory_for(&to_summarize);
        let summary_text = self.create_summary(&to_summarize, &markers).await;
        self.pending_compaction = Some(PendingLcmCompaction {
            to_summarize,
            summary_text,
            markers,
            planned_window_len: self.active_window.len(),
            repaired: false,
        });
        CompactionResult::AsyncTriggered
    }

    /// Validate the pending candidate against the observed trajectory and
    /// settle it: install, repair once, or drop. `forced` (hard threshold)
    /// skips the observation minimum and installs after best-effort repair.
    async fn settle_pending(&mut self, forced: bool) -> CompactionResult {
        let Some(pending) = self.pending_compaction.as_ref() else {
            return CompactionResult::NotNeeded;
        };
        // Drift: the planned window must still prefix the live window;
        // otherwise drop the candidate and re-plan next tick.
        let cut = pending.to_summarize.len();
        if self.active_window.len() < pending.planned_window_len
            || self.active_window[..cut] != pending.to_summarize[..]
        {
            self.pending_compaction = None;
            return CompactionResult::AsyncTriggered;
        }
        let planned_window_len = pending.planned_window_len;
        let observed_ids: Vec<NodeId> = self.active_window[planned_window_len..].to_vec();
        if !forced && observed_ids.len() < self.config.validation_observation_turns {
            return CompactionResult::AsyncTriggered;
        }

        let window_text = self.nodes_text(&pending.to_summarize);
        // Preserved corpus: the candidate summary plus the window kept at
        // plan time. Observed nodes are excluded on purpose — they had the
        // full window available; the question is whether the summary alone
        // would have supported them.
        let kept_at_plan: Vec<NodeId> = self.active_window[cut..planned_window_len].to_vec();
        let corpus = format!(
            "{}\n{}",
            pending.summary_text,
            self.nodes_text(&kept_at_plan)
        );
        let observed_text = self.nodes_text(&observed_ids);
        let misses =
            hsm_agent_context::text_trajectory_misses(&window_text, &corpus, &observed_text);

        if !misses.is_empty() {
            let pending = self
                .pending_compaction
                .as_mut()
                .expect("pending checked above");
            if pending.repaired && !forced {
                self.pending_compaction = None;
                return CompactionResult::DeferredDropped { misses };
            }
            pending.summary_text.push_str("\n[Recovered evidence]");
            for miss in &misses {
                pending.summary_text.push_str("\n- ");
                pending.summary_text.push_str(miss);
            }
            pending.repaired = true;
            if !forced {
                return CompactionResult::AsyncTriggered;
            }
        }

        let pending = self
            .pending_compaction
            .take()
            .expect("pending checked above");
        let pre_compaction_leaf = self.active_window.last().cloned().unwrap_or_default();
        let proposal = semantic_quality::CompactionProposal {
            summary: pending.summary_text.clone(),
            source_ids: pending.to_summarize.clone(),
            preserved_recent_turns: self.active_window.len() - pending.to_summarize.len(),
            pre_compaction_leaf,
        };
        let admission = semantic_quality::admit_compaction(&pending.markers, &proposal);
        if !admission.admitted {
            // Fail closed: nothing was created or mutated.
            return CompactionResult::Refused { admission };
        }
        let validation = DeferredValidation {
            observed_turns: observed_ids.len(),
            misses,
            repaired: pending.repaired,
            forced,
        };
        let pinned = self.pinned_evidence_for(&pending.to_summarize, &pending.markers);
        self.install_summary(
            pending.to_summarize,
            pending.summary_text,
            pinned,
            admission,
            Some(validation),
        )
        .await
    }

    /// Immediate blocking path: plan, admit, and install in one call. The
    /// deferred lane (`plan_pending`/`settle_pending`) is preferred; this
    /// remains for the hard threshold with nothing pending.
    async fn perform_compaction(&mut self, _blocking: bool) -> CompactionResult {
        let Some(to_summarize) = self.plan_to_summarize() else {
            return CompactionResult::NotEnoughMessages;
        };
        let markers = self.inventory_for(&to_summarize);
        let summary_text = self.create_summary(&to_summarize, &markers).await;
        let pre_compaction_leaf = self.active_window.last().cloned().unwrap_or_default();
        let proposal = semantic_quality::CompactionProposal {
            summary: summary_text.clone(),
            source_ids: to_summarize.clone(),
            preserved_recent_turns: self.active_window.len() - to_summarize.len(),
            pre_compaction_leaf,
        };
        let admission = semantic_quality::admit_compaction(&markers, &proposal);
        if !admission.admitted {
            // Fail closed: nothing was created or mutated.
            return CompactionResult::Refused { admission };
        }
        let pinned = self.pinned_evidence_for(&to_summarize, &markers);
        self.install_summary(to_summarize, summary_text, pinned, admission, None)
            .await
    }

    /// Install a gate-admitted summary: archive the nodes into the DAG,
    /// inject the compaction pointer, persist fail-closed, and condense.
    async fn install_summary(
        &mut self,
        to_summarize: Vec<NodeId>,
        summary_text: String,
        pinned_evidence: Vec<String>,
        admission: semantic_quality::CompactionAdmission,
        validation: Option<DeferredValidation>,
    ) -> CompactionResult {
        let summary_tokens = Self::estimate_tokens(&summary_text);
        let ts = Utc::now().timestamp_millis();
        let dag_len = self.dag.nodes.len();

        // ── Summary node (stays in DAG for traversal, not in active window) ──
        let summary_id = format!("sum_{}_{}", ts, dag_len);
        let summary_node = DagNode {
            id: summary_id.clone(),
            node_type: NodeType::Summary {
                kind: SummaryKind::Leaf,
                summary_text: summary_text.clone(),
                tokens: summary_tokens,
                source_ids: to_summarize.clone(),
            },
            created_at: Utc::now(),
            parents: to_summarize.clone(),
            children: Vec::new(),
            in_active_context: false, // NOT in active window — pointer node is
            depth: 1,
        };

        // ── Compaction pointer (injected into active window) ──────────────────
        // Tells the agent exactly what was archived and how to retrieve it.
        // This is the key LCM lossless property: nothing is truly lost, just
        // addressed by node_id and retrievable on demand via lcm_recall.
        let node_id_list = to_summarize
            .iter()
            .map(|id| format!("\"{id}\""))
            .collect::<Vec<_>>()
            .join(", ");
        // Pinned evidence rides in the pointer — the one node that stays in
        // the active window — so critical markers survive verbatim as sinks
        // instead of living only in the archived summary node.
        let pinned_block = if pinned_evidence.is_empty() {
            String::new()
        } else {
            let mut block = String::from(PINNED_EVIDENCE_HEADER);
            for line in &pinned_evidence {
                block.push_str("\n- ");
                block.push_str(line);
            }
            block.push('\n');
            block
        };
        let pointer_text = format!(
            "[LCM COMPACTION: {} turn(s) archived (node IDs: [{}]).\n\
             Summary: {}\n\
             {}To retrieve: lcm_recall({{\"node_ids\": [{}]}})\n\
             To search:   lcm_search({{\"query\": \"<keyword>\"}})]",
            to_summarize.len(),
            node_id_list,
            summary_text.lines().take(3).collect::<Vec<_>>().join(" "),
            pinned_block,
            node_id_list,
        );
        let pointer_tokens = Self::estimate_tokens(&pointer_text);

        let pointer_id = format!("ptr_{}_{}", ts, dag_len + 1);
        let pointer_node = DagNode {
            id: pointer_id.clone(),
            node_type: NodeType::CompactionPointer {
                archived_node_ids: to_summarize.clone(),
                summary_text: pointer_text,
                tokens: pointer_tokens,
                admission: Some(admission.clone()),
            },
            created_at: Utc::now(),
            parents: vec![summary_id.clone()],
            children: Vec::new(),
            in_active_context: true,
            depth: 1,
        };

        // ── Persist before mutating: storage failure must leave the window
        // intact (fail closed). Orphaned saved nodes are harmless — they are
        // not referenced by the DAG manifest until save_dag succeeds.
        if let Err(e) = self.storage.save_node(&summary_id, &summary_node).await {
            return CompactionResult::Failed {
                error: e.to_string(),
            };
        }
        if let Err(e) = self.storage.save_node(&pointer_id, &pointer_node).await {
            return CompactionResult::Failed {
                error: e.to_string(),
            };
        }

        let dag_snapshot = self.dag.clone();
        let window_snapshot = self.active_window.clone();

        // Update parent nodes to point to this summary
        for parent_id in &to_summarize {
            if let Some(parent) = self.dag.nodes.get_mut(parent_id) {
                parent.children.push(summary_id.clone());
                parent.in_active_context = false;
            }
        }
        self.dag.nodes.insert(summary_id.clone(), summary_node);
        self.dag.nodes.insert(pointer_id.clone(), pointer_node);

        // Adjust total token count. Cover every NodeType (matching
        // active_window_tokens()'s accounting) since `to_summarize` can
        // contain an earlier CompactionPointer or Summary node once
        // compaction has run more than once and an old pointer ages out of
        // keep_recent_count — not just original Message nodes.
        let archived_tokens: usize = to_summarize
            .iter()
            .filter_map(|id| self.dag.nodes.get(id))
            .map(|n| match &n.node_type {
                NodeType::Message { tokens, .. } => *tokens,
                NodeType::Summary { tokens, .. } => *tokens,
                NodeType::CompactionPointer { tokens, .. } => *tokens,
                NodeType::LargeFile { .. } => 0, // External storage
            })
            .sum();
        self.dag.total_tokens =
            self.dag.total_tokens.saturating_sub(archived_tokens) + summary_tokens + pointer_tokens;

        // Update active window: drop archived messages, prepend pointer
        self.active_window = self
            .active_window
            .iter()
            .skip(to_summarize.len())
            .cloned()
            .collect();
        self.active_window.insert(0, pointer_id.clone());

        if let Err(e) = self.storage.save_dag(&self.dag).await {
            // Restore the pre-compaction view; the failed manifest write must
            // not expose a compacted window that storage cannot reload.
            self.dag = dag_snapshot;
            self.active_window = window_snapshot;
            return CompactionResult::Failed {
                error: e.to_string(),
            };
        }

        // Condense if we have multiple summaries at the same depth
        self.condense_summaries().await;

        CompactionResult::Compacted {
            summarized_count: to_summarize.len(),
            summary_id: pointer_id, // caller gets the pointer id (what's in the window)
            // Net active-window reduction: tokens removed from the window by
            // archiving `to_summarize` minus the tokens the replacement
            // pointer adds back. The untouched kept-recent tail cancels out
            // on both sides, so this is the real savings — not the whole
            // pre-compaction window size.
            saved_tokens: archived_tokens.saturating_sub(pointer_tokens),
            admission,
            validation,
        }
    }

    /// Create a summary text from a collection of nodes.
    ///
    /// Inventoried marker evidence is appended verbatim so the semantic-quality
    /// gate can verify preservation; the gate remains the authority — a summary
    /// that still loses critical evidence is refused.
    async fn create_summary(
        &self,
        node_ids: &[NodeId],
        markers: &[semantic_quality::Marker],
    ) -> String {
        let mut text = String::new();
        text.push_str("[Summary of previous conversation]\n");

        for node_id in node_ids {
            if let Some(node) = self.dag.nodes.get(node_id) {
                match &node.node_type {
                    NodeType::Message { role, content, .. } => {
                        text.push_str(&format!(
                            "{}: {}\n",
                            role,
                            content.chars().take(200).collect::<String>()
                        ));
                    }
                    NodeType::Summary { summary_text, .. } => {
                        text.push_str(summary_text);
                        text.push('\n');
                    }
                    // An earlier compaction pointer is a receipt (node ids,
                    // recall handle, pinned evidence): carried verbatim so
                    // the chain of handles never breaks and its critical
                    // TruncationReceipt marker stays preserved.
                    NodeType::CompactionPointer { summary_text, .. } => {
                        text.push_str(summary_text);
                        text.push('\n');
                    }
                    NodeType::LargeFile { .. } => {}
                }
            }
        }

        if !markers.is_empty() {
            text.push_str("[Preserved evidence]\n");
            for marker in markers {
                text.push_str(&format!("- {}\n", marker.evidence));
            }
        }

        text.push_str("[End summary]");
        text
    }

    /// Condense multiple summaries into higher-order summaries.
    ///
    /// Condensation is an optimization, so it fails closed by skipping: a
    /// refused admission or storage error leaves the source summaries in place.
    async fn condense_summaries(&mut self) {
        // Find summaries at the same depth that can be condensed
        let summaries_at_depth: Vec<(u32, Vec<NodeId>)> = self.find_summaries_by_depth();

        for (depth, summary_ids) in summaries_at_depth {
            if depth >= self.config.max_summary_depth {
                continue;
            }

            if summary_ids.len() >= 3 {
                // Inventory the source summaries and build an
                // evidence-preserving condensed summary.
                let source_texts: Vec<String> = summary_ids
                    .iter()
                    .filter_map(|id| self.dag.nodes.get(id))
                    .filter_map(|node| match &node.node_type {
                        NodeType::Summary { summary_text, .. } => Some(summary_text.clone()),
                        _ => None,
                    })
                    .collect();
                let markers = semantic_quality::inventory_markers(
                    source_texts.iter().map(|text| ("summary", text.as_str())),
                );

                let mut condensed_text = format!(
                    "[Condensed summary of {} prior summaries]\n",
                    summary_ids.len()
                );
                for marker in &markers {
                    condensed_text.push_str(&format!("- {}\n", marker.evidence));
                }
                let condensed_tokens = Self::estimate_tokens(&condensed_text);

                // Gate the condensation like any other compaction.
                let message_turns_in_window = self
                    .active_window
                    .iter()
                    .filter_map(|id| self.dag.nodes.get(id))
                    .filter(|n| matches!(n.node_type, NodeType::Message { .. }))
                    .count();
                let proposal = semantic_quality::CompactionProposal {
                    summary: condensed_text.clone(),
                    source_ids: summary_ids.clone(),
                    preserved_recent_turns: message_turns_in_window,
                    pre_compaction_leaf: self.active_window.last().cloned().unwrap_or_default(),
                };
                if !semantic_quality::admit_compaction(&markers, &proposal).admitted {
                    continue;
                }

                let condensed_id = format!("cond_{}_{}", Utc::now().timestamp_millis(), depth);
                let condensed_node = DagNode {
                    id: condensed_id.clone(),
                    node_type: NodeType::Summary {
                        kind: SummaryKind::Condensed,
                        summary_text: condensed_text,
                        tokens: condensed_tokens,
                        source_ids: summary_ids.clone(),
                    },
                    created_at: Utc::now(),
                    parents: summary_ids.clone(),
                    children: Vec::new(),
                    in_active_context: true,
                    depth: depth + 1,
                };

                // Persist before mutating; a failed save skips this condensation.
                if self
                    .storage
                    .save_node(&condensed_id, &condensed_node)
                    .await
                    .is_err()
                {
                    continue;
                }

                let dag_snapshot = self.dag.clone();
                let window_snapshot = self.active_window.clone();

                for sid in &summary_ids {
                    if let Some(node) = self.dag.nodes.get_mut(sid) {
                        node.children.push(condensed_id.clone());
                        node.in_active_context = false;
                    }
                }

                self.dag.nodes.insert(condensed_id.clone(), condensed_node);

                // Update active window
                self.active_window.retain(|id| !summary_ids.contains(id));
                self.active_window.insert(0, condensed_id.clone());

                if self.storage.save_dag(&self.dag).await.is_err() {
                    self.dag = dag_snapshot;
                    self.active_window = window_snapshot;
                }
            }
        }
    }

    fn find_summaries_by_depth(&self) -> Vec<(u32, Vec<NodeId>)> {
        let mut by_depth: HashMap<u32, Vec<NodeId>> = HashMap::new();

        for (id, node) in &self.dag.nodes {
            if let NodeType::Summary { .. } = &node.node_type {
                if node.in_active_context {
                    by_depth.entry(node.depth).or_default().push(id.clone());
                }
            }
        }

        by_depth.into_iter().collect()
    }

    /// Expand a summary back into its constituent messages
    pub fn expand_summary(&self, summary_id: &NodeId) -> Option<Vec<(String, String)>> {
        let node = self.dag.nodes.get(summary_id)?;

        match &node.node_type {
            NodeType::Summary { source_ids, .. } => {
                let mut messages = Vec::new();
                for source_id in source_ids {
                    if let Some(source_node) = self.dag.nodes.get(source_id) {
                        match &source_node.node_type {
                            NodeType::Message { role, content, .. } => {
                                messages.push((role.clone(), content.clone()));
                            }
                            NodeType::Summary { .. } => {
                                // Recursively expand
                                if let Some(sub_messages) = self.expand_summary(source_id) {
                                    messages.extend(sub_messages);
                                }
                            }
                            _ => {}
                        }
                    }
                }
                Some(messages)
            }
            _ => None,
        }
    }

    /// Search the immutable store with regex
    pub fn grep(&self, pattern: &str) -> Option<Vec<(NodeId, String)>> {
        let regex = regex::Regex::new(pattern).ok()?;
        let mut results = Vec::new();

        for (id, node) in &self.dag.nodes {
            match &node.node_type {
                NodeType::Message { content, .. } => {
                    if regex.is_match(content) {
                        results.push((id.clone(), content.clone()));
                    }
                }
                NodeType::Summary { summary_text, .. } => {
                    if regex.is_match(summary_text) {
                        results.push((id.clone(), summary_text.clone()));
                    }
                }
                NodeType::LargeFile {
                    exploration_summary,
                    ..
                } => {
                    if regex.is_match(exploration_summary) {
                        results.push((id.clone(), exploration_summary.clone()));
                    }
                }
                NodeType::CompactionPointer { summary_text, .. } => {
                    if regex.is_match(summary_text) {
                        results.push((id.clone(), summary_text.clone()));
                    }
                }
            }
        }

        Some(results)
    }

    /// Build the active context for LLM consumption
    pub fn build_active_context(&self) -> String {
        let mut context = String::new();

        for node_id in &self.active_window {
            if let Some(node) = self.dag.nodes.get(node_id) {
                match &node.node_type {
                    NodeType::Message { role, content, .. } => {
                        context.push_str(&format!("{}: {}\n", role, content));
                    }
                    NodeType::Summary { summary_text, .. } => {
                        context.push_str(summary_text);
                        context.push('\n');
                    }
                    NodeType::LargeFile {
                        path,
                        exploration_summary,
                        ..
                    } => {
                        context.push_str(&format!("[File: {}] {}\n", path, exploration_summary));
                    }
                    NodeType::CompactionPointer { summary_text, .. } => {
                        context.push_str(summary_text);
                        context.push('\n');
                    }
                }
            }
        }

        context
    }

    /// Get statistics about context usage
    pub fn get_stats(&self) -> ContextStats {
        let mut message_count = 0;
        let mut summary_count = 0;
        let mut large_file_count = 0;
        let mut regular_tokens = 0;
        let mut cache_read_tokens = 0;
        let mut cache_write_tokens = 0;

        for node_id in &self.active_window {
            if let Some(node) = self.dag.nodes.get(node_id) {
                match &node.node_type {
                    NodeType::Message { tokens, .. } => {
                        message_count += 1;
                        regular_tokens += tokens;
                    }
                    NodeType::Summary { .. } => {
                        summary_count += 1;
                    }
                    NodeType::LargeFile { .. } => {
                        large_file_count += 1;
                    }
                    NodeType::CompactionPointer { .. } => {
                        summary_count += 1; // counts as a summary slot in stats
                    }
                }
            }
        }

        let estimated_tokens = self
            .active_window
            .iter()
            .filter_map(|id| self.dag.nodes.get(id))
            .map(|node| match &node.node_type {
                NodeType::Message { tokens, .. } => *tokens,
                NodeType::Summary { tokens, .. } => *tokens,
                NodeType::CompactionPointer { tokens, .. } => *tokens,
                _ => 0,
            })
            .sum();

        // Cache read/write approximation grounded in the real DAG:
        // - cache_read_tokens: summary + pointer tokens currently in active context window.
        // - cache_write_tokens: summary + pointer tokens materialised in DAG storage.
        for node_id in &self.active_window {
            if let Some(node) = self.dag.nodes.get(node_id) {
                match &node.node_type {
                    NodeType::Summary { tokens, .. }
                    | NodeType::CompactionPointer { tokens, .. } => {
                        cache_read_tokens += *tokens;
                    }
                    _ => {}
                }
            }
        }
        for node in self.dag.nodes.values() {
            match &node.node_type {
                NodeType::Summary { tokens, .. } | NodeType::CompactionPointer { tokens, .. } => {
                    cache_write_tokens += *tokens;
                }
                _ => {}
            }
        }

        ContextStats {
            message_count,
            summary_count,
            large_file_count,
            estimated_tokens,
            limit_tokens: self.config.context_limit,
            percent_used: (estimated_tokens as f32 / self.config.context_limit as f32 * 100.0)
                .min(100.0),
            regular_tokens,
            cache_read_tokens,
            cache_write_tokens,
            has_summary: summary_count > 0,
        }
    }

    /// Estimate token count: the shared bytes ÷ 4 ceiling.
    pub fn estimate_tokens(text: &str) -> usize {
        hsm_agent_context::approx_text_tokens(text)
    }

    /// Check if we can spawn a sub-agent (recursion guard)
    pub fn can_delegate(&self) -> bool {
        self.recursion_depth < self.max_recursion_depth
    }

    /// Increment recursion depth when spawning sub-agent
    pub fn enter_sub_agent(&mut self) {
        self.recursion_depth += 1;
    }

    /// Decrement recursion depth when sub-agent completes
    pub fn exit_sub_agent(&mut self) {
        self.recursion_depth = self.recursion_depth.saturating_sub(1);
    }
}

/// Header of the pinned-evidence block inside a compaction pointer.
pub const PINNED_EVIDENCE_HEADER: &str = "Pinned evidence (verbatim; survives compaction):";
/// Ceiling on pinned lines carried by one pointer (oldest evidence wins).
pub const MAX_PINNED_EVIDENCE_LINES: usize = 64;

/// The pinned evidence lines of a compaction pointer's text, in order.
pub fn pointer_pinned_lines(pointer_text: &str) -> Vec<String> {
    let mut lines = Vec::new();
    let mut in_block = false;
    for line in pointer_text.lines() {
        let trimmed = line.trim();
        if trimmed == PINNED_EVIDENCE_HEADER {
            in_block = true;
            continue;
        }
        if !in_block {
            continue;
        }
        match trimmed.strip_prefix("- ") {
            Some(evidence) if !evidence.is_empty() => lines.push(evidence.to_owned()),
            _ => break,
        }
    }
    lines
}

/// Result of compaction attempt
#[derive(Debug)]
pub enum CompactionResult {
    NotNeeded,
    AsyncTriggered,
    Compacted {
        summarized_count: usize,
        summary_id: NodeId,
        saved_tokens: usize,
        /// Admission receipt: verdict, loss report, source IDs, rollback leaf.
        admission: semantic_quality::CompactionAdmission,
        /// Trajectory-validation evidence when the deferred lane installed
        /// this summary; `None` on the immediate blocking path.
        validation: Option<DeferredValidation>,
    },
    /// The semantic-quality gate refused the summary; the window is untouched.
    Refused {
        admission: semantic_quality::CompactionAdmission,
    },
    /// The deferred candidate failed trajectory validation again after its
    /// one repair; it was dropped without installing (window untouched, a
    /// fresh candidate is planned on the next tick).
    DeferredDropped {
        misses: Vec<String>,
    },
    /// Persistence failed; the pre-compaction window and DAG were kept (fail closed).
    Failed {
        error: String,
    },
    NotEnoughMessages,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lcm::storage::MemoryStorage;

    #[test]
    fn test_token_estimation() {
        assert_eq!(LcmContext::estimate_tokens("hello world"), 3); // ceil(11 bytes / 4)
        assert_eq!(LcmContext::estimate_tokens(""), 0);
    }

    async fn ctx_with_keep(keep: usize) -> LcmContext {
        let mut ctx = LcmContext::new(Box::new(MemoryStorage::new()))
            .await
            .unwrap();
        ctx.config.keep_recent_count = keep;
        ctx
    }

    /// Fails every save; loads succeed (empty).
    struct FailingStorage;

    #[async_trait::async_trait]
    impl LcmStorage for FailingStorage {
        async fn save_node(&self, _: &NodeId, _: &DagNode) -> anyhow::Result<()> {
            anyhow::bail!("save_node unavailable")
        }
        async fn load_node(&self, _: &NodeId) -> anyhow::Result<Option<DagNode>> {
            Ok(None)
        }
        async fn save_dag(&self, _: &ContextDag) -> anyhow::Result<()> {
            anyhow::bail!("save_dag unavailable")
        }
        async fn load_dag(&self) -> anyhow::Result<Option<ContextDag>> {
            Ok(None)
        }
        async fn search(&self, _: &str) -> anyhow::Result<Vec<(NodeId, DagNode)>> {
            Ok(Vec::new())
        }
        async fn delete_older_than(&self, _: u32) -> anyhow::Result<usize> {
            Ok(0)
        }
    }

    /// Node saves succeed, but the DAG manifest save fails — exercises the
    /// post-mutation rollback path.
    struct DagSaveFailsStorage {
        inner: MemoryStorage,
    }

    #[async_trait::async_trait]
    impl LcmStorage for DagSaveFailsStorage {
        async fn save_node(&self, id: &NodeId, node: &DagNode) -> anyhow::Result<()> {
            self.inner.save_node(id, node).await
        }
        async fn load_node(&self, id: &NodeId) -> anyhow::Result<Option<DagNode>> {
            self.inner.load_node(id).await
        }
        async fn save_dag(&self, _: &ContextDag) -> anyhow::Result<()> {
            anyhow::bail!("save_dag unavailable")
        }
        async fn load_dag(&self) -> anyhow::Result<Option<ContextDag>> {
            self.inner.load_dag().await
        }
        async fn search(&self, pattern: &str) -> anyhow::Result<Vec<(NodeId, DagNode)>> {
            self.inner.search(pattern).await
        }
        async fn delete_older_than(&self, days: u32) -> anyhow::Result<usize> {
            self.inner.delete_older_than(days).await
        }
    }

    async fn seed_marked_conversation(ctx: &mut LcmContext) {
        ctx.add_message("user", "Objective: ship the validation broker")
            .await
            .unwrap();
        ctx.add_message(
            "assistant",
            "Decision: chose claim generations. Touched src/company_os/validation_broker.rs",
        )
        .await
        .unwrap();
        ctx.add_message("user", "keep going").await.unwrap();
        ctx.add_message("assistant", "done for now").await.unwrap();
    }

    #[tokio::test]
    async fn compaction_admits_with_receipt_sources_and_rollback() {
        let mut ctx = ctx_with_keep(2).await;
        seed_marked_conversation(&mut ctx).await;
        let expected_rollback = ctx.active_window.last().cloned().unwrap();
        let archived: Vec<NodeId> = ctx.active_window.iter().take(2).cloned().collect();

        match ctx.perform_compaction(true).await {
            CompactionResult::Compacted {
                admission,
                summary_id,
                ..
            } => {
                assert!(admission.admitted);
                assert_eq!(admission.source_ids, archived);
                assert_eq!(admission.rollback_leaf, expected_rollback);
                // The pointer node carries the receipt durably.
                match &ctx.dag.nodes[&summary_id].node_type {
                    NodeType::CompactionPointer {
                        admission: Some(receipt),
                        ..
                    } => {
                        assert!(receipt.admitted);
                        assert_eq!(receipt.rollback_leaf, expected_rollback);
                    }
                    other => panic!("expected pointer with admission receipt, got {other:?}"),
                }
                // Archived originals stay recallable (lossless property).
                for id in &archived {
                    assert!(ctx.dag.nodes.contains_key(id));
                }
            }
            other => panic!("expected Compacted, got {other:?}"),
        }
    }

    /// Soft threshold always on, hard threshold unreachable: every
    /// `maybe_compact` call drives the deferred lane.
    async fn deferred_ctx() -> LcmContext {
        let mut ctx = ctx_with_keep(2).await;
        ctx.config.soft_threshold_percent = 0.0;
        ctx.config.hard_threshold_percent = 1000.0;
        ctx
    }

    #[tokio::test]
    async fn deferred_lane_plans_observes_then_installs() {
        let mut ctx = deferred_ctx().await;
        // The summarized window needs inventoriable evidence: an unscoreable
        // (markerless) window is refused by the gate by design.
        ctx.add_message("user", "Objective: ship the deferred lane")
            .await
            .unwrap();
        for i in 1..5 {
            ctx.add_message("user", &format!("question {i}"))
                .await
                .unwrap();
        }
        // Plan: candidate frozen, nothing installed.
        assert!(matches!(
            ctx.maybe_compact().await,
            CompactionResult::AsyncTriggered
        ));
        // Nothing observed yet: still pending.
        assert!(matches!(
            ctx.maybe_compact().await,
            CompactionResult::AsyncTriggered
        ));
        assert_eq!(ctx.active_window.len(), 5);
        ctx.add_message("assistant", "working").await.unwrap();
        ctx.add_message("assistant", "done").await.unwrap();
        match ctx.maybe_compact().await {
            CompactionResult::Compacted {
                validation: Some(validation),
                ..
            } => {
                assert_eq!(validation.observed_turns, 2);
                assert!(validation.misses.is_empty());
                assert!(!validation.repaired);
                assert!(!validation.forced);
            }
            other => panic!("expected deferred install, got {other:?}"),
        }
        // Pointer + kept-at-plan pair + both observed nodes survive.
        assert_eq!(ctx.active_window.len(), 5);
    }

    #[tokio::test]
    async fn deferred_lane_repairs_directory_reference_then_installs() {
        let mut ctx = deferred_ctx().await;
        // The directory reference sits past the 200-char summary excerpt and
        // has no dot-extension, so neither the excerpt nor the FileReference
        // marker inventory preserves it — only the trajectory validator can.
        let padding = "x".repeat(250);
        ctx.add_message(
            "assistant",
            &format!("{padding} the broker lives in crates/vcs-broker"),
        )
        .await
        .unwrap();
        ctx.add_message("user", "Decision: keep the broker split")
            .await
            .unwrap();
        ctx.add_message("user", "more").await.unwrap();
        ctx.add_message("user", "recent one").await.unwrap();
        ctx.add_message("assistant", "recent two").await.unwrap();
        assert!(matches!(
            ctx.maybe_compact().await,
            CompactionResult::AsyncTriggered
        ));
        ctx.add_message("assistant", "editing crates/vcs-broker now")
            .await
            .unwrap();
        ctx.add_message("assistant", "step").await.unwrap();
        // Miss found -> repaired once, still pending.
        assert!(matches!(
            ctx.maybe_compact().await,
            CompactionResult::AsyncTriggered
        ));
        match ctx.maybe_compact().await {
            CompactionResult::Compacted {
                validation: Some(validation),
                ..
            } => {
                assert!(validation.repaired);
                assert!(validation.misses.is_empty());
            }
            other => panic!("expected repaired install, got {other:?}"),
        }
        // The recovered reference is durably in the installed summary node.
        let has_recovered = ctx.dag.nodes.values().any(|node| {
            matches!(
                &node.node_type,
                NodeType::Summary { summary_text, .. }
                    if summary_text.contains("crates/vcs-broker")
            )
        });
        assert!(has_recovered, "repaired summary must carry the reference");
    }

    #[tokio::test]
    async fn deferred_lane_drops_after_second_validation_failure() {
        let mut ctx = deferred_ctx().await;
        let padding = "x".repeat(250);
        ctx.add_message(
            "assistant",
            &format!("{padding} components: crates/vcs-broker and crates/hsm-hashline"),
        )
        .await
        .unwrap();
        ctx.add_message("user", "ok").await.unwrap();
        ctx.add_message("user", "more").await.unwrap();
        ctx.add_message("user", "recent one").await.unwrap();
        ctx.add_message("assistant", "recent two").await.unwrap();
        assert!(matches!(
            ctx.maybe_compact().await,
            CompactionResult::AsyncTriggered
        ));
        ctx.add_message("assistant", "editing crates/vcs-broker")
            .await
            .unwrap();
        ctx.add_message("assistant", "step").await.unwrap();
        // First failure: repaired, still pending.
        assert!(matches!(
            ctx.maybe_compact().await,
            CompactionResult::AsyncTriggered
        ));
        // A new observed step needs evidence the repaired summary still lacks.
        ctx.add_message("assistant", "now crates/hsm-hashline")
            .await
            .unwrap();
        match ctx.maybe_compact().await {
            CompactionResult::DeferredDropped { misses } => {
                assert_eq!(misses, vec!["crates/hsm-hashline".to_string()]);
            }
            other => panic!("expected drop, got {other:?}"),
        }
        // Window untouched; the lane re-plans on the next tick.
        assert_eq!(ctx.active_window.len(), 8);
        assert!(matches!(
            ctx.maybe_compact().await,
            CompactionResult::AsyncTriggered
        ));
    }

    #[tokio::test]
    async fn deferred_pending_settles_forced_at_hard_threshold() {
        let mut ctx = deferred_ctx().await;
        ctx.add_message("user", "Objective: settle under pressure")
            .await
            .unwrap();
        for i in 1..5 {
            ctx.add_message("user", &format!("question {i}"))
                .await
                .unwrap();
        }
        assert!(matches!(
            ctx.maybe_compact().await,
            CompactionResult::AsyncTriggered
        ));
        // Hard threshold now trips: the pending candidate settles at once.
        ctx.config.hard_threshold_percent = 0.0;
        match ctx.maybe_compact().await {
            CompactionResult::Compacted {
                validation: Some(validation),
                ..
            } => {
                assert!(validation.forced);
                assert_eq!(validation.observed_turns, 0);
            }
            other => panic!("expected forced install, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn summary_preserves_critical_evidence_beyond_naive_truncation() {
        let mut ctx = ctx_with_keep(2).await;
        let padding = "x".repeat(300);
        ctx.add_message(
            "assistant",
            &format!("{padding}\nDecision: chose postgres claim fencing"),
        )
        .await
        .unwrap();
        ctx.add_message("user", "see src/lcm/mod.rs:420")
            .await
            .unwrap();
        ctx.add_message("user", "recent one").await.unwrap();
        ctx.add_message("assistant", "recent two").await.unwrap();

        match ctx.perform_compaction(true).await {
            CompactionResult::Compacted { admission, .. } => {
                assert_eq!(admission.report.verdict, semantic_quality::Verdict::Pass);
                assert!(admission.report.losses.is_empty());
            }
            other => panic!("expected Compacted, got {other:?}"),
        }
    }

    fn window_pointer_text(ctx: &LcmContext) -> String {
        ctx.active_window
            .iter()
            .filter_map(|id| ctx.dag.nodes.get(id))
            .find_map(|node| match &node.node_type {
                NodeType::CompactionPointer { summary_text, .. } => Some(summary_text.clone()),
                _ => None,
            })
            .expect("a compaction pointer in the active window")
    }

    #[tokio::test]
    async fn pointer_pins_critical_evidence_and_it_survives_a_second_compaction() {
        let mut ctx = ctx_with_keep(2).await;
        seed_marked_conversation(&mut ctx).await;
        match ctx.perform_compaction(true).await {
            CompactionResult::Compacted { admission, .. } => assert!(admission.admitted),
            other => panic!("expected Compacted, got {other:?}"),
        }
        let first_pointer = window_pointer_text(&ctx);
        assert_eq!(
            pointer_pinned_lines(&first_pointer),
            vec![
                "Objective: ship the validation broker".to_owned(),
                "Decision: chose claim generations. Touched src/company_os/validation_broker.rs"
                    .to_owned(),
            ],
            "critical markers are pinned into the active-window pointer:\n{first_pointer}"
        );
        // Non-critical evidence (the file reference) is not pinned.
        assert!(!first_pointer.contains("- src/company_os/validation_broker.rs"));

        // Keep working; the first pointer is now the oldest window node and
        // gets archived by the second compaction.
        ctx.add_message("assistant", "Constraint: one transaction per operation")
            .await
            .unwrap();
        ctx.add_message("user", "recent a").await.unwrap();
        ctx.add_message("assistant", "recent b").await.unwrap();
        match ctx.perform_compaction(true).await {
            CompactionResult::Compacted { admission, .. } => {
                assert!(admission.admitted, "{:?}", admission.refusal_reason);
            }
            other => panic!("expected second Compacted, got {other:?}"),
        }
        let second_pointer = window_pointer_text(&ctx);
        assert_ne!(first_pointer, second_pointer);
        assert_eq!(
            pointer_pinned_lines(&second_pointer),
            vec![
                "Objective: ship the validation broker".to_owned(),
                "Decision: chose claim generations. Touched src/company_os/validation_broker.rs"
                    .to_owned(),
                "Constraint: one transaction per operation".to_owned(),
            ],
            "sinks merge oldest-first across compactions:\n{second_pointer}"
        );
        let pointers = ctx
            .active_window
            .iter()
            .filter_map(|id| ctx.dag.nodes.get(id))
            .filter(|node| matches!(node.node_type, NodeType::CompactionPointer { .. }))
            .count();
        assert_eq!(pointers, 1, "exactly one pointer stays in the window");
        // The archived first pointer is still recallable and its text is
        // carried inside the second summary node (receipt chain).
        let carried = ctx.dag.nodes.values().any(|node| {
            matches!(&node.node_type, NodeType::Summary { summary_text, .. }
                if summary_text.contains(&first_pointer))
        });
        assert!(
            carried,
            "the second summary must carry the first pointer verbatim"
        );
    }

    #[tokio::test]
    async fn compaction_refuses_window_with_no_markers() {
        let mut ctx = ctx_with_keep(2).await;
        for _ in 0..4 {
            ctx.add_message("user", "hello there").await.unwrap();
        }
        let window_before = ctx.active_window.clone();

        match ctx.perform_compaction(true).await {
            CompactionResult::Refused { admission } => {
                assert!(!admission.admitted);
                assert_eq!(
                    admission.report.verdict,
                    semantic_quality::Verdict::NotApplicable
                );
            }
            other => panic!("expected Refused, got {other:?}"),
        }
        assert_eq!(
            ctx.active_window, window_before,
            "refusal must not mutate the window"
        );
    }

    #[tokio::test]
    async fn compaction_refuses_thin_recent_preservation() {
        let mut ctx = ctx_with_keep(1).await;
        ctx.add_message("user", "Decision: keep the claims path")
            .await
            .unwrap();
        ctx.add_message("user", "see src/a.rs").await.unwrap();
        ctx.add_message("user", "tail").await.unwrap();

        match ctx.perform_compaction(true).await {
            CompactionResult::Refused { admission } => {
                let reason = admission.refusal_reason.expect("refusal reason");
                assert!(reason.contains("recent"), "unexpected reason: {reason}");
            }
            other => panic!("expected Refused, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn node_save_failure_fails_closed_without_mutation() {
        let mut ctx = ctx_with_keep(2).await;
        seed_marked_conversation(&mut ctx).await;
        ctx.storage = Box::new(FailingStorage);
        let window_before = ctx.active_window.clone();
        let node_count_before = ctx.dag.nodes.len();

        match ctx.perform_compaction(true).await {
            CompactionResult::Failed { error } => {
                assert!(error.contains("save_node"), "unexpected error: {error}");
            }
            other => panic!("expected Failed, got {other:?}"),
        }
        assert_eq!(ctx.active_window, window_before);
        assert_eq!(ctx.dag.nodes.len(), node_count_before);
    }

    #[tokio::test]
    async fn dag_save_failure_restores_window_and_dag() {
        let mut ctx = ctx_with_keep(2).await;
        seed_marked_conversation(&mut ctx).await;
        ctx.storage = Box::new(DagSaveFailsStorage {
            inner: MemoryStorage::new(),
        });
        let window_before = ctx.active_window.clone();
        let node_count_before = ctx.dag.nodes.len();

        match ctx.perform_compaction(true).await {
            CompactionResult::Failed { error } => {
                assert!(error.contains("save_dag"), "unexpected error: {error}");
            }
            other => panic!("expected Failed, got {other:?}"),
        }
        assert_eq!(ctx.active_window, window_before);
        assert_eq!(ctx.dag.nodes.len(), node_count_before);
    }
}
