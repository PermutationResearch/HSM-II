use hyper_stigmergy::database::{RewardLogRow, SkillEvidenceRow};
use hyper_stigmergy::skill::SkillCreditRecord;
use hyper_stigmergy::KuramotoSnapshot;
use reqwest::Client;
use std::sync::Arc;
use tokio::sync::{broadcast, mpsc, RwLock};

use crate::bg_event::BgEvent;

#[derive(serde::Serialize, Clone, Debug)]
pub(crate) struct AgentSnapshot {
    pub(crate) id: u64,
    pub(crate) role: String,
    pub(crate) curiosity: f64,
    pub(crate) harmony: f64,
    pub(crate) growth: f64,
    pub(crate) transcendence: f64,
    pub(crate) learning_rate: f64,
    pub(crate) description: String,
    pub(crate) jw: f64,
}

#[derive(serde::Serialize, Clone, Debug)]
pub(crate) struct EdgeSnapshot {
    pub(crate) participants: Vec<u64>,
    pub(crate) weight: f64,
    pub(crate) emergent: bool,
    pub(crate) age: u64,
}

#[derive(serde::Serialize, Clone, Debug)]
pub(crate) struct BeliefSnapshot {
    pub(crate) content: String,
    pub(crate) confidence: f64,
    pub(crate) source: String,
}

#[derive(serde::Serialize, Clone, Debug)]
pub(crate) struct ImprovementSnapshot {
    pub(crate) intent: String,
    pub(crate) mutation_type: String,
    pub(crate) coherence_before: f64,
    pub(crate) coherence_after: f64,
    pub(crate) applied: bool,
}

#[derive(serde::Serialize, Clone, Debug, Default)]
pub(crate) struct CouncilSnapshot {
    pub(crate) active: bool,
    pub(crate) mode: String,
    pub(crate) member_count: usize,
    pub(crate) recent_decisions: Vec<String>,
    pub(crate) current_proposal: Option<String>,
}

#[derive(serde::Serialize, Clone, Debug, Default)]
pub(crate) struct DKSSnapshot {
    pub(crate) generation: u64,
    pub(crate) population_size: usize,
    pub(crate) avg_persistence: f64,
    pub(crate) replicator_count: usize,
    pub(crate) flux_intensity: f64,
    pub(crate) multifractal_spectrum: Vec<(f64, f64)>,
}

#[derive(serde::Serialize, Clone, Debug, Default)]
pub(crate) struct CASSSnapshot {
    pub(crate) skill_count: usize,
    pub(crate) context_depth: usize,
    pub(crate) recent_matches: Vec<String>,
    pub(crate) embedding_dimension: usize,
}

#[derive(serde::Serialize, Clone, Debug, Default)]
pub(crate) struct NavigationSnapshot {
    pub(crate) indexed_files: usize,
    pub(crate) topics: Vec<String>,
    pub(crate) recent_searches: Vec<String>,
}

#[derive(serde::Serialize, Clone, Debug, Default)]
pub(crate) struct CommunicationSnapshot {
    pub(crate) active_gossip_rounds: usize,
    pub(crate) swarm_agents: usize,
    pub(crate) stigmergic_fields: usize,
    pub(crate) message_throughput: u64,
}

#[derive(serde::Serialize, Clone, Debug, Default)]
pub(crate) struct LLMSnapshot {
    pub(crate) model_loaded: bool,
    pub(crate) model_name: Option<String>,
    pub(crate) cache_hit_rate: Option<f64>,
    pub(crate) tokens_generated: u64,
    pub(crate) avg_latency_ms: f64,
}

#[derive(serde::Serialize, Clone, Debug, Default)]
pub(crate) struct EmailSnapshot {
    pub(crate) inbox_unread: Option<usize>,
    pub(crate) classified_today: Option<usize>,
    pub(crate) auto_responses_sent: Option<usize>,
    pub(crate) memory_entries: usize,
}

#[derive(serde::Serialize, Clone, Debug, Default)]
pub(crate) struct FederationSnapshot {
    pub(crate) status: String,
    pub(crate) addr: Option<String>,
    pub(crate) system_id: String,
    pub(crate) peers: Vec<String>,
    pub(crate) imported: usize,
    pub(crate) exported: usize,
    pub(crate) conflicts: usize,
}

#[derive(serde::Serialize, Clone, Debug, Default)]
pub(crate) struct WorldSnapshot {
    pub(crate) tick: u64,
    pub(crate) coherence: f64,
    pub(crate) coherence_trend: String,
    pub(crate) global_jw: f64,
    pub(crate) agents: Vec<AgentSnapshot>,
    pub(crate) edges: Vec<EdgeSnapshot>,
    pub(crate) beliefs: Vec<BeliefSnapshot>,
    pub(crate) improvements: Vec<ImprovementSnapshot>,
    pub(crate) ontology: Vec<(String, String)>,
    pub(crate) event_log: Vec<String>,
    pub(crate) council: CouncilSnapshot,
    pub(crate) dks: DKSSnapshot,
    pub(crate) cass: CASSSnapshot,
    pub(crate) navigation: NavigationSnapshot,
    pub(crate) communication: CommunicationSnapshot,
    pub(crate) kuramoto: Option<KuramotoSnapshot>,
    pub(crate) llm: LLMSnapshot,
    pub(crate) email: EmailSnapshot,
    pub(crate) federation: FederationSnapshot,
    pub(crate) skills: SkillSnapshot,
    pub(crate) chat_context: ChatContextSnapshot,
}

#[derive(serde::Serialize, Clone, Debug, Default)]
pub(crate) struct ChatContextSnapshot {
    pub(crate) message_count: usize,
    pub(crate) estimated_tokens: usize,
    pub(crate) percent_used: f32,
    pub(crate) limit_tokens: usize,
    pub(crate) regular_tokens: usize,
    pub(crate) cache_read_tokens: usize,
    pub(crate) cache_write_tokens: usize,
    pub(crate) has_summary: bool,
    pub(crate) dag_info: DagInfoSnapshot,
}

#[derive(serde::Serialize, Clone, Debug, Default)]
pub(crate) struct DagInfoSnapshot {
    pub(crate) total_nodes: usize,
    pub(crate) summary_nodes: usize,
    pub(crate) large_file_nodes: usize,
    pub(crate) max_depth: u32,
}

#[derive(serde::Serialize, Clone, Debug, Default)]
pub(crate) struct SkillSnapshot {
    pub(crate) total_skills: usize,
    pub(crate) general_count: usize,
    pub(crate) role_count: usize,
    pub(crate) task_count: usize,
    pub(crate) evolution_epoch: u64,
    pub(crate) top_skills: Vec<SkillInfo>,
    pub(crate) recent_distillations: Vec<String>,
    pub(crate) credit_history: Vec<SkillCreditRecord>,
}

#[derive(serde::Serialize, Clone, Debug, Default)]
pub(crate) struct SkillInfo {
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) principle: String,
    pub(crate) level: String,
    pub(crate) confidence: f64,
    pub(crate) credit_ema: f64,
    pub(crate) status: String,
    pub(crate) usage_count: u64,
    pub(crate) success_rate: f64,
}

pub(crate) type ChatBroadcast = broadcast::Sender<String>;
pub(crate) type GraphActivityBroadcast = broadcast::Sender<String>;

pub(crate) struct WebApiState<PlanStep> {
    pub(crate) snapshot: Arc<RwLock<WorldSnapshot>>,
    pub(crate) chat_broadcast: ChatBroadcast,
    pub(crate) web_cmd_tx: mpsc::UnboundedSender<BgEvent>,
    pub(crate) last_context: Arc<RwLock<String>>,
    pub(crate) council_broadcast: ChatBroadcast,
    pub(crate) graph_activity_broadcast: GraphActivityBroadcast,
    pub(crate) council_mode: Arc<RwLock<String>>,
    pub(crate) optimize_broadcast: ChatBroadcast,
    pub(crate) code_broadcast: ChatBroadcast,
    pub(crate) visual_broadcast: ChatBroadcast,
    pub(crate) roodb: Arc<RwLock<Option<Arc<hyper_stigmergy::RooDb>>>>,
    pub(crate) roodb_url: String,
    pub(crate) embed_model: String,
    pub(crate) embed_client: Client,
    pub(crate) vault_dir: String,
    pub(crate) plan_steps: Arc<RwLock<Vec<PlanStep>>>,
    pub(crate) recent_rewards: Arc<RwLock<Vec<RewardLogRow>>>,
    pub(crate) recent_skill_evidence: Arc<RwLock<Vec<SkillEvidenceRow>>>,
}
