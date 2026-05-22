use super::*;

#[derive(serde::Serialize, Clone, Debug)]
pub(super) struct AgentSnapshot {
    pub(super) id: u64,
    pub(super) role: String,
    pub(super) curiosity: f64,
    pub(super) harmony: f64,
    pub(super) growth: f64,
    pub(super) transcendence: f64,
    pub(super) learning_rate: f64,
    pub(super) description: String,
    pub(super) jw: f64,
}

#[derive(serde::Serialize, Clone, Debug)]
pub(super) struct EdgeSnapshot {
    pub(super) participants: Vec<u64>,
    pub(super) weight: f64,
    pub(super) emergent: bool,
    pub(super) age: u64,
}

#[derive(serde::Serialize, Clone, Debug)]
pub(super) struct BeliefSnapshot {
    pub(super) content: String,
    pub(super) confidence: f64,
    pub(super) source: String,
}

#[derive(serde::Serialize, Clone, Debug)]
pub(super) struct ImprovementSnapshot {
    pub(super) intent: String,
    pub(super) mutation_type: String,
    pub(super) coherence_before: f64,
    pub(super) coherence_after: f64,
    pub(super) applied: bool,
}

#[derive(serde::Serialize, Clone, Debug, Default)]
pub(super) struct CouncilSnapshot {
    pub(super) active: bool,
    pub(super) mode: String,
    pub(super) member_count: usize,
    pub(super) recent_decisions: Vec<String>,
    pub(super) current_proposal: Option<String>,
}

#[derive(serde::Serialize, Clone, Debug, Default)]
pub(super) struct DKSSnapshot {
    pub(super) generation: u64,
    pub(super) population_size: usize,
    pub(super) avg_persistence: f64,
    pub(super) replicator_count: usize,
    pub(super) flux_intensity: f64,
    pub(super) multifractal_spectrum: Vec<(f64, f64)>,
}

#[derive(serde::Serialize, Clone, Debug, Default)]
pub(super) struct CASSSnapshot {
    pub(super) skill_count: usize,
    pub(super) context_depth: usize,
    pub(super) recent_matches: Vec<String>,
    pub(super) embedding_dimension: usize,
}

#[derive(serde::Serialize, Clone, Debug, Default)]
pub(super) struct NavigationSnapshot {
    pub(super) indexed_files: usize,
    pub(super) topics: Vec<String>,
    pub(super) recent_searches: Vec<String>,
}

#[derive(serde::Serialize, Clone, Debug, Default)]
pub(super) struct CommunicationSnapshot {
    pub(super) active_gossip_rounds: usize,
    pub(super) swarm_agents: usize,
    pub(super) stigmergic_fields: usize,
    pub(super) message_throughput: u64,
}

#[derive(serde::Serialize, Clone, Debug, Default)]
pub(super) struct LLMSnapshot {
    pub(super) model_loaded: bool,
    pub(super) model_name: Option<String>,
    pub(super) cache_hit_rate: Option<f64>,
    pub(super) tokens_generated: u64,
    pub(super) avg_latency_ms: f64,
}

#[derive(serde::Serialize, Clone, Debug, Default)]
pub(super) struct EmailSnapshot {
    pub(super) inbox_unread: Option<usize>,
    pub(super) classified_today: Option<usize>,
    pub(super) auto_responses_sent: Option<usize>,
    pub(super) memory_entries: usize,
}

#[derive(serde::Serialize, Clone, Debug, Default)]
pub(super) struct FederationSnapshot {
    pub(super) status: String,
    pub(super) addr: Option<String>,
    pub(super) system_id: String,
    pub(super) peers: Vec<String>,
    pub(super) imported: usize,
    pub(super) exported: usize,
    pub(super) conflicts: usize,
}

#[derive(serde::Serialize, Clone, Debug, Default)]
pub(super) struct WorldSnapshot {
    pub(super) tick: u64,
    pub(super) coherence: f64,
    pub(super) coherence_trend: String,
    pub(super) global_jw: f64,
    pub(super) agents: Vec<AgentSnapshot>,
    pub(super) edges: Vec<EdgeSnapshot>,
    pub(super) beliefs: Vec<BeliefSnapshot>,
    pub(super) improvements: Vec<ImprovementSnapshot>,
    pub(super) ontology: Vec<(String, String)>,
    pub(super) event_log: Vec<String>,
    pub(super) council: CouncilSnapshot,
    pub(super) dks: DKSSnapshot,
    pub(super) cass: CASSSnapshot,
    pub(super) navigation: NavigationSnapshot,
    pub(super) communication: CommunicationSnapshot,
    pub(super) kuramoto: Option<KuramotoSnapshot>,
    pub(super) llm: LLMSnapshot,
    pub(super) email: EmailSnapshot,
    pub(super) federation: FederationSnapshot,
    pub(super) skills: SkillSnapshot,
    pub(super) chat_context: ChatContextSnapshot,
}

#[derive(serde::Serialize, Clone, Debug, Default)]
pub(super) struct ChatContextSnapshot {
    pub(super) message_count: usize,
    pub(super) estimated_tokens: usize,
    pub(super) percent_used: f32,
    pub(super) limit_tokens: usize,
    pub(super) regular_tokens: usize,
    pub(super) cache_read_tokens: usize,
    pub(super) cache_write_tokens: usize,
    pub(super) has_summary: bool,
    pub(super) dag_info: DagInfoSnapshot,
}

#[derive(serde::Serialize, Clone, Debug, Default)]
pub(super) struct DagInfoSnapshot {
    pub(super) total_nodes: usize,
    pub(super) summary_nodes: usize,
    pub(super) large_file_nodes: usize,
    pub(super) max_depth: u32,
}

#[derive(serde::Serialize, Clone, Debug, Default)]
pub(super) struct SkillSnapshot {
    pub(super) total_skills: usize,
    pub(super) general_count: usize,
    pub(super) role_count: usize,
    pub(super) task_count: usize,
    pub(super) evolution_epoch: u64,
    pub(super) top_skills: Vec<SkillInfo>,
    pub(super) recent_distillations: Vec<String>,
    pub(super) credit_history: Vec<SkillCreditRecord>,
}

#[derive(serde::Serialize, Clone, Debug, Default)]
pub(super) struct SkillInfo {
    pub(super) id: String,
    pub(super) title: String,
    pub(super) principle: String,
    pub(super) level: String,
    pub(super) confidence: f64,
    pub(super) credit_ema: f64,
    pub(super) status: String,
    pub(super) usage_count: u64,
    pub(super) success_rate: f64,
}

#[derive(Clone, Debug)]
pub(super) struct CompatGateOutcome {
    pub(super) approved: bool,
    pub(super) summary: String,
    pub(super) policy_decision: String,
    pub(super) risk_level: String,
    pub(super) council_required: bool,
    pub(super) council_mode: Option<String>,
}
