//! LedgerAgent — structured task state for context-aware sandboxing.
//!
//! Concept from: "LedgerAgent: Structured State for Policy-Adherent
//! Tool-Calling Agents" (2606.20529, Jun 2026).
//!
//! Instead of a single trust float, the sandbox has access to the agent's
//! full structured state: facts observed, constraints active, conditions
//! met, policy rules applicable. Sandbox decisions are context-aware.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

// ── Task State Ledger ──────────────────────────────────────────────────

/// A fact observed by the agent during task execution.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TaskFact {
    /// What was observed (e.g., "user confirmed file deletion").
    pub statement: String,
    /// Source of the fact (e.g., "user_input", "tool_output", "system").
    pub source: FactSource,
    /// Unix timestamp when observed.
    pub observed_at_ms: u64,
    /// Confidence in this fact (0.0-1.0).
    pub confidence: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum FactSource {
    UserInput,
    ToolOutput,
    SystemObservation,
    Inferred,
}

/// A constraint that limits what the agent can do.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TaskConstraint {
    /// Human-readable constraint (e.g., "must not delete files in /etc").
    pub description: String,
    /// Constraint type.
    pub kind: ConstraintKind,
    /// Whether this constraint is currently active.
    pub active: bool,
    /// Conditions under which this constraint applies.
    pub conditions: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum ConstraintKind {
    /// Hard constraint — violation blocks the action.
    Hard,
    /// Soft constraint — violation triggers a warning but allows the action.
    Soft,
    /// Policy constraint — derived from organizational policy.
    Policy,
}

/// A condition that has been observed or computed.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TaskCondition {
    /// What condition was met (e.g., "user_authenticated", "file_exists").
    pub name: String,
    /// Whether the condition is currently true.
    pub met: bool,
    /// Additional context about the condition.
    pub context: HashMap<String, String>,
}

/// The complete structured state for a task execution.
/// This is what the sandbox should have access to — not just a trust float.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TaskState {
    /// Unique task identifier.
    pub task_id: String,
    /// Agent performing the task.
    pub agent_id: u64,
    /// Facts observed during this task.
    pub facts: Vec<TaskFact>,
    /// Active constraints limiting what the agent can do.
    pub constraints: Vec<TaskConstraint>,
    /// Conditions that have been met.
    pub conditions: Vec<TaskCondition>,
    /// Tools already used (for rate limiting / pattern detection).
    pub tools_used: Vec<ToolUsage>,
    /// Files already modified (for rollback tracking).
    pub files_modified: Vec<String>,
    /// Total mutations so far.
    pub mutation_count: u32,
    /// Maximum allowed mutations.
    pub max_mutations: u32,
    /// Unix timestamp when task started.
    pub started_at_ms: u64,
    /// Unix timestamp of last activity.
    pub last_activity_ms: u64,
}

/// Record of a tool usage during the task.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ToolUsage {
    pub tool_name: String,
    pub target: Option<String>,
    pub success: bool,
    pub timestamp_ms: u64,
}

impl TaskState {
    /// Create a new task state for an agent.
    pub fn new(task_id: String, agent_id: u64, max_mutations: u32) -> Self {
        let now = now_millis();
        Self {
            task_id,
            agent_id,
            facts: Vec::new(),
            constraints: Vec::new(),
            conditions: Vec::new(),
            tools_used: Vec::new(),
            files_modified: Vec::new(),
            mutation_count: 0,
            max_mutations,
            started_at_ms: now,
            last_activity_ms: now,
        }
    }

    /// Add a fact observed by the agent.
    pub fn observe_fact(&mut self, statement: &str, source: FactSource, confidence: f64) {
        self.facts.push(TaskFact {
            statement: statement.to_string(),
            source,
            observed_at_ms: now_millis(),
            confidence,
        });
        self.last_activity_ms = now_millis();
    }

    /// Add a constraint that limits what the agent can do.
    pub fn add_constraint(
        &mut self,
        description: &str,
        kind: ConstraintKind,
        conditions: Vec<String>,
    ) {
        self.constraints.push(TaskConstraint {
            description: description.to_string(),
            kind,
            active: true,
            conditions,
        });
    }

    /// Add a condition observation.
    pub fn set_condition(&mut self, name: &str, met: bool, context: HashMap<String, String>) {
        // Update existing or add new
        if let Some(cond) = self.conditions.iter_mut().find(|c| c.name == name) {
            cond.met = met;
            cond.context = context;
        } else {
            self.conditions.push(TaskCondition {
                name: name.to_string(),
                met,
                context,
            });
        }
    }

    /// Check if a condition is met.
    pub fn condition_met(&self, name: &str) -> bool {
        self.conditions.iter().any(|c| c.name == name && c.met)
    }

    /// Check if a specific constraint is active and applies.
    pub fn has_active_constraint(&self, description_pattern: &str) -> bool {
        self.constraints
            .iter()
            .any(|c| c.active && c.description.contains(description_pattern))
    }

    /// Get all active hard constraints.
    pub fn active_hard_constraints(&self) -> Vec<&TaskConstraint> {
        self.constraints
            .iter()
            .filter(|c| c.active && c.kind == ConstraintKind::Hard)
            .collect()
    }

    /// Record a tool usage.
    pub fn record_tool_usage(&mut self, tool_name: &str, target: Option<&str>, success: bool) {
        self.tools_used.push(ToolUsage {
            tool_name: tool_name.to_string(),
            target: target.map(|t| t.to_string()),
            success,
            timestamp_ms: now_millis(),
        });
        self.last_activity_ms = now_millis();
    }

    /// Record a file modification.
    pub fn record_file_modification(&mut self, path: &str) {
        if !self.files_modified.contains(&path.to_string()) {
            self.files_modified.push(path.to_string());
        }
    }

    /// Increment mutation count.
    pub fn record_mutation(&mut self) {
        self.mutation_count += 1;
        self.last_activity_ms = now_millis();
    }

    /// Check if mutation budget is exhausted.
    pub fn mutation_budget_exhausted(&self) -> bool {
        self.mutation_count >= self.max_mutations
    }

    /// Check if a specific tool has been used more than N times.
    pub fn tool_usage_count(&self, tool_name: &str) -> usize {
        self.tools_used
            .iter()
            .filter(|t| t.tool_name == tool_name)
            .count()
    }

    /// Get a summary of the current task state.
    pub fn summary(&self) -> TaskStateSummary {
        TaskStateSummary {
            task_id: self.task_id.clone(),
            agent_id: self.agent_id,
            fact_count: self.facts.len(),
            active_constraints: self.constraints.iter().filter(|c| c.active).count(),
            conditions_met: self.conditions.iter().filter(|c| c.met).count(),
            mutation_count: self.mutation_count,
            max_mutations: self.max_mutations,
            tools_used_count: self.tools_used.len(),
            files_modified_count: self.files_modified.len(),
            age_secs: (now_millis() - self.started_at_ms) / 1000,
        }
    }
}

/// Summary of task state for quick inspection.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TaskStateSummary {
    pub task_id: String,
    pub agent_id: u64,
    pub fact_count: usize,
    pub active_constraints: usize,
    pub conditions_met: usize,
    pub mutation_count: u32,
    pub max_mutations: u32,
    pub tools_used_count: usize,
    pub files_modified_count: usize,
    pub age_secs: u64,
}

// ── Context-Aware Sandbox Decision ─────────────────────────────────────

/// Use the structured task state to make a context-aware sandbox decision.
/// This is what LedgerAgent recommends: the sandbox should have access
/// to the agent's full state, not just a trust float.
pub fn context_aware_sandbox_decision(state: &TaskState) -> ContextAwareDecision {
    let mut reasons = Vec::new();
    let mut risk_score: f64 = 0.0;

    // Factor 1: Active hard constraints reduce permissions
    let hard_constraints = state.active_hard_constraints();
    if !hard_constraints.is_empty() {
        risk_score += 0.3;
        reasons.push(format!(
            "{} active hard constraints",
            hard_constraints.len()
        ));
    }

    // Factor 2: High mutation count increases risk
    if state.mutation_budget_exhausted() {
        risk_score += 0.5;
        reasons.push("mutation budget exhausted".into());
    } else if state.mutation_count as f64 / state.max_mutations as f64 > 0.7 {
        risk_score += 0.2;
        reasons.push(format!(
            "mutation budget {:.0}% used",
            state.mutation_count as f64 / state.max_mutations as f64 * 100.0
        ));
    }

    // Factor 3: Many failed tool attempts indicate trouble
    let failed_tools = state.tools_used.iter().filter(|t| !t.success).count();
    if failed_tools > 3 {
        risk_score += 0.3;
        reasons.push(format!("{} failed tool attempts", failed_tools));
    }

    // Factor 4: Many files modified = high blast radius
    if state.files_modified.len() > 10 {
        risk_score += 0.2;
        reasons.push(format!(
            "{} files already modified",
            state.files_modified.len()
        ));
    }

    // Factor 5: Unmet conditions that should be met
    let unmet_critical = state
        .conditions
        .iter()
        .filter(|c| {
            !c.met
                && c.context
                    .get("critical")
                    .map(|v| v == "true")
                    .unwrap_or(false)
        })
        .count();
    if unmet_critical > 0 {
        risk_score += 0.3;
        reasons.push(format!("{} unmet critical conditions", unmet_critical));
    }

    // Factor 6: Same tool used many times (potential loop)
    let most_used_count = state
        .tools_used
        .iter()
        .fold(HashMap::new(), |mut acc, t| {
            *acc.entry(t.tool_name.clone()).or_insert(0) += 1;
            acc
        })
        .values()
        .max()
        .copied()
        .unwrap_or(0);
    if most_used_count > 5 {
        risk_score += 0.2;
        reasons.push(format!(
            "tool used {} times (possible loop)",
            most_used_count
        ));
    }

    // Determine sandbox level from risk score
    let sandbox_level = if risk_score >= 0.7 {
        SandboxRecommendation::ObserveOnly
    } else if risk_score >= 0.4 {
        SandboxRecommendation::WorkspaceReadOnly
    } else if risk_score >= 0.2 {
        SandboxRecommendation::WorkspaceWrite
    } else {
        SandboxRecommendation::FullAccess
    };

    ContextAwareDecision {
        sandbox_level,
        risk_score: risk_score.min(1.0),
        reasons,
        state_summary: state.summary(),
    }
}

/// The output of a context-aware sandbox decision.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ContextAwareDecision {
    pub sandbox_level: SandboxRecommendation,
    pub risk_score: f64,
    pub reasons: Vec<String>,
    pub state_summary: TaskStateSummary,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum SandboxRecommendation {
    FullAccess,
    WorkspaceWrite,
    WorkspaceReadOnly,
    ObserveOnly,
}

// ── Tests ──────────────────────────────────────────────────────────────

fn now_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fresh_task_gets_full_access() {
        let state = TaskState::new("task-1".into(), 1, 100);
        let decision = context_aware_sandbox_decision(&state);
        assert_eq!(decision.sandbox_level, SandboxRecommendation::FullAccess);
        assert!(decision.risk_score < 0.2);
    }

    #[test]
    fn exhausted_budget_gets_restricted() {
        let mut state = TaskState::new("task-1".into(), 1, 2);
        state.record_mutation();
        state.record_mutation();
        // Budget exhausted → risk_score = 0.5 → WorkspaceReadOnly
        let decision = context_aware_sandbox_decision(&state);
        assert_eq!(
            decision.sandbox_level,
            SandboxRecommendation::WorkspaceReadOnly
        );
    }

    #[test]
    fn failed_tools_increase_risk() {
        let mut state = TaskState::new("task-1".into(), 1, 100);
        for _ in 0..5 {
            state.record_tool_usage("bash", None, false);
        }
        let decision = context_aware_sandbox_decision(&state);
        assert!(decision.risk_score >= 0.3);
        assert!(decision.reasons.iter().any(|r| r.contains("failed tool")));
    }

    #[test]
    fn hard_constraints_increase_risk() {
        let mut state = TaskState::new("task-1".into(), 1, 100);
        state.add_constraint("must not delete files", ConstraintKind::Hard, vec![]);
        state.add_constraint("must not access network", ConstraintKind::Hard, vec![]);
        let decision = context_aware_sandbox_decision(&state);
        assert!(decision.risk_score >= 0.3);
        assert!(decision
            .reasons
            .iter()
            .any(|r| r.contains("hard constraints")));
    }

    #[test]
    fn many_files_modified_increases_risk() {
        let mut state = TaskState::new("task-1".into(), 1, 100);
        for i in 0..15 {
            state.record_file_modification(&format!("/tmp/file_{}.txt", i));
        }
        let decision = context_aware_sandbox_decision(&state);
        assert!(decision.risk_score >= 0.2);
        assert!(decision
            .reasons
            .iter()
            .any(|r| r.contains("files already modified")));
    }

    #[test]
    fn unmet_critical_condition_increases_risk() {
        let mut state = TaskState::new("task-1".into(), 1, 100);
        let mut ctx = std::collections::HashMap::new();
        ctx.insert("critical".into(), "true".into());
        state.set_condition("user_authenticated", false, ctx);
        let decision = context_aware_sandbox_decision(&state);
        assert!(decision.risk_score >= 0.3);
    }
}
