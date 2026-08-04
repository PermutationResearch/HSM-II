//! Bounded, evidence-oriented research workflow execution.
//!
//! This module is deliberately an orchestration seam, not an agent loop. Callers provide an
//! async worker callback and retain ownership of model/tool execution. The executor validates a
//! small typed DAG, releases only dependency-ready retrieval work concurrently, and requires a
//! distinct citation verifier before a synthesis artifact can be finalized.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt;
use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::future::join_all;
use tokio::sync::Notify;
use tokio::time::{timeout_at, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ResearchStepKind {
    Planner,
    Retrieval,
    Synthesis,
    CitationVerifier,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StepBudget {
    pub tool_calls: u32,
    pub tokens: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResearchBudget {
    pub max_workers: usize,
    pub max_steps: usize,
    pub max_tool_calls: u32,
    pub max_tokens: u64,
    pub deadline: Duration,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResearchStep {
    pub id: String,
    pub kind: ResearchStepKind,
    pub dependencies: Vec<String>,
    /// Stable identity of the worker assigned to this step. The callback must echo it in its
    /// artifact, so verifier separation is checked at execution time as well as plan time.
    pub worker_identity: String,
    pub budget: StepBudget,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResearchPlan {
    pub steps: Vec<ResearchStep>,
    pub budget: ResearchBudget,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct EvidenceRef {
    /// Durable artifact/source reference. Inline source text and transcripts do not belong here.
    pub artifact_ref: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Citation {
    pub id: String,
    /// Bounded claim text judged against the cited durable evidence.
    pub claim: String,
    pub evidence: Vec<EvidenceRef>,
}

pub const MAX_CITATION_CLAIM_BYTES: usize = 1_024;

/// Absolute policy ceilings for plan-declared budgets. Plans are authored by
/// the same caller they constrain, so the library enforces a hard upper bound
/// no plan can talk itself past.
pub const MAX_PLAN_STEPS: usize = 32;
pub const MAX_PLAN_WORKERS: usize = 8;
pub const MAX_PLAN_TOOL_CALLS: u32 = 256;
pub const MAX_PLAN_TOKENS: u64 = 2_000_000;
pub const MAX_PLAN_DEADLINE: Duration = Duration::from_secs(600);

/// Fail-closed extractive support: the claim must occur verbatim modulo
/// whitespace in the durable body or one of its JSON string values.
pub fn claim_is_extractively_supported(claim: &str, evidence_body: &str) -> bool {
    let claim = normalize_claim_surface(claim);
    if claim.is_empty() || claim.len() > MAX_CITATION_CLAIM_BYTES {
        return false;
    }
    if normalize_claim_surface(evidence_body).contains(&claim) {
        return true;
    }
    serde_json::from_str::<serde_json::Value>(evidence_body)
        .ok()
        .is_some_and(|value| json_value_extractively_supports(&value, &claim))
}

fn normalize_claim_surface(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn json_value_extractively_supports(value: &serde_json::Value, claim: &str) -> bool {
    match value {
        serde_json::Value::String(value) => normalize_claim_surface(value).contains(claim),
        serde_json::Value::Array(values) => values
            .iter()
            .any(|value| json_value_extractively_supports(value, claim)),
        serde_json::Value::Object(values) => values
            .values()
            .any(|value| json_value_extractively_supports(value, claim)),
        _ => false,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CitationVerdict {
    pub citation_id: String,
    pub supported: bool,
    pub evidence: Vec<EvidenceRef>,
    pub reason_code: String,
}

/// A durable-output envelope. It intentionally contains references and structured citation
/// decisions only; callbacks should persist large outputs elsewhere and return `artifact_ref`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EvidenceArtifact {
    pub artifact_ref: String,
    pub produced_by: String,
    pub evidence: Vec<EvidenceRef>,
    pub citations: Vec<Citation>,
    pub citation_verdicts: Vec<CitationVerdict>,
}

#[derive(Debug, Clone)]
pub struct WorkerRequest {
    pub step: ResearchStep,
    pub dependency_artifacts: Vec<EvidenceArtifact>,
    pub context: WorkerContext,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkerFailure {
    pub code: String,
    pub message: String,
}

impl WorkerFailure {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ResourceUsage {
    pub tool_calls: u32,
    pub tokens: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BudgetChargeError {
    Cancelled,
    DeadlineExceeded,
    ToolCallsExceeded { limit: u32 },
    TokensExceeded { limit: u64 },
}

#[derive(Debug, Clone)]
pub struct CancellationToken {
    inner: Arc<CancellationInner>,
}

#[derive(Debug)]
struct CancellationInner {
    cancelled: AtomicBool,
    notify: Notify,
}

impl Default for CancellationToken {
    fn default() -> Self {
        Self::new()
    }
}

impl CancellationToken {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(CancellationInner {
                cancelled: AtomicBool::new(false),
                notify: Notify::new(),
            }),
        }
    }

    pub fn cancel(&self) {
        if !self.inner.cancelled.swap(true, Ordering::SeqCst) {
            self.inner.notify.notify_waiters();
        }
    }

    pub fn is_cancelled(&self) -> bool {
        self.inner.cancelled.load(Ordering::SeqCst)
    }

    pub async fn cancelled(&self) {
        loop {
            if self.is_cancelled() {
                return;
            }
            let notified = self.inner.notify.notified();
            if self.is_cancelled() {
                return;
            }
            notified.await;
        }
    }
}

#[derive(Debug, Clone)]
pub struct WorkerContext {
    allocation: StepBudget,
    usage: Arc<Mutex<ResourceUsage>>,
    deadline: Instant,
    cancellation: CancellationToken,
}

impl WorkerContext {
    fn new(allocation: StepBudget, deadline: Instant, cancellation: CancellationToken) -> Self {
        Self {
            allocation,
            usage: Arc::new(Mutex::new(ResourceUsage::default())),
            deadline,
            cancellation,
        }
    }

    pub fn allocation(&self) -> StepBudget {
        self.allocation
    }

    pub fn usage(&self) -> ResourceUsage {
        *self.usage.lock().expect("worker usage lock poisoned")
    }

    pub fn cancellation(&self) -> &CancellationToken {
        &self.cancellation
    }

    pub fn remaining_time(&self) -> Duration {
        self.deadline.saturating_duration_since(Instant::now())
    }

    pub fn charge_tool_calls(&self, count: u32) -> Result<(), BudgetChargeError> {
        self.ensure_live()?;
        let mut usage = self.usage.lock().expect("worker usage lock poisoned");
        let next = usage.tool_calls.saturating_add(count);
        if next > self.allocation.tool_calls {
            return Err(BudgetChargeError::ToolCallsExceeded {
                limit: self.allocation.tool_calls,
            });
        }
        usage.tool_calls = next;
        Ok(())
    }

    pub fn charge_tokens(&self, count: u64) -> Result<(), BudgetChargeError> {
        self.ensure_live()?;
        let mut usage = self.usage.lock().expect("worker usage lock poisoned");
        let next = usage.tokens.saturating_add(count);
        if next > self.allocation.tokens {
            return Err(BudgetChargeError::TokensExceeded {
                limit: self.allocation.tokens,
            });
        }
        usage.tokens = next;
        Ok(())
    }

    fn ensure_live(&self) -> Result<(), BudgetChargeError> {
        if self.cancellation.is_cancelled() {
            Err(BudgetChargeError::Cancelled)
        } else if Instant::now() >= self.deadline {
            Err(BudgetChargeError::DeadlineExceeded)
        } else {
            Ok(())
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StepExecutionStatus {
    Pending,
    Running,
    Succeeded,
    Failed(WorkerFailure),
    Blocked { failed_dependencies: Vec<String> },
    Cancelled,
    TimedOut,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepExecution {
    pub step_id: String,
    pub status: StepExecutionStatus,
    pub usage: ResourceUsage,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TerminalOutcome {
    Completed,
    PartialFailure,
    Failed,
    Cancelled,
    TimedOut,
    FinalizationFailed { unsupported_citations: Vec<String> },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResearchExecutionReport {
    pub outcome: TerminalOutcome,
    pub steps: Vec<StepExecution>,
    pub artifacts: Vec<(String, EvidenceArtifact)>,
    pub usage: ResourceUsage,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlanValidationError {
    EmptyPlan,
    InvalidBudget(String),
    TooManySteps { actual: usize, limit: usize },
    DuplicateStep(String),
    MissingDependency { step: String, dependency: String },
    DuplicateDependency { step: String, dependency: String },
    Cycle,
    InvalidShape(String),
    BudgetAllocationExceeded(String),
}

impl fmt::Display for PlanValidationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}

impl std::error::Error for PlanValidationError {}

pub struct ResearchWorkflowExecutor;

impl ResearchWorkflowExecutor {
    pub fn validate(plan: &ResearchPlan) -> Result<(), PlanValidationError> {
        if plan.steps.is_empty() {
            return Err(PlanValidationError::EmptyPlan);
        }
        if plan.budget.max_workers == 0 {
            return Err(PlanValidationError::InvalidBudget(
                "max_workers must be positive".to_string(),
            ));
        }
        if plan.budget.max_steps == 0 || plan.budget.deadline.is_zero() {
            return Err(PlanValidationError::InvalidBudget(
                "max_steps and deadline must be positive".to_string(),
            ));
        }
        // Absolute policy ceilings: budgets are plan-declared, so without a
        // ceiling a caller could self-authorize an arbitrarily large swarm.
        if plan.budget.max_steps > MAX_PLAN_STEPS
            || plan.budget.max_workers > MAX_PLAN_WORKERS
            || plan.budget.max_tool_calls > MAX_PLAN_TOOL_CALLS
            || plan.budget.max_tokens > MAX_PLAN_TOKENS
            || plan.budget.deadline > MAX_PLAN_DEADLINE
        {
            return Err(PlanValidationError::InvalidBudget(format!(
                "budget exceeds policy ceiling (steps<={MAX_PLAN_STEPS}, workers<={MAX_PLAN_WORKERS}, tool_calls<={MAX_PLAN_TOOL_CALLS}, tokens<={MAX_PLAN_TOKENS}, deadline<={}s)",
                MAX_PLAN_DEADLINE.as_secs()
            )));
        }
        if plan.steps.len() > plan.budget.max_steps {
            return Err(PlanValidationError::TooManySteps {
                actual: plan.steps.len(),
                limit: plan.budget.max_steps,
            });
        }

        let mut by_id = BTreeMap::new();
        let mut tool_calls = 0_u32;
        let mut tokens = 0_u64;
        for step in &plan.steps {
            if step.id.trim().is_empty() || step.worker_identity.trim().is_empty() {
                return Err(PlanValidationError::InvalidShape(
                    "step id and worker identity must be non-empty".to_string(),
                ));
            }
            if by_id.insert(step.id.as_str(), step).is_some() {
                return Err(PlanValidationError::DuplicateStep(step.id.clone()));
            }
            tool_calls = tool_calls
                .checked_add(step.budget.tool_calls)
                .ok_or_else(|| {
                    PlanValidationError::BudgetAllocationExceeded(
                        "tool-call allocation overflow".to_string(),
                    )
                })?;
            tokens = tokens.checked_add(step.budget.tokens).ok_or_else(|| {
                PlanValidationError::BudgetAllocationExceeded(
                    "token allocation overflow".to_string(),
                )
            })?;
        }
        if tool_calls > plan.budget.max_tool_calls {
            return Err(PlanValidationError::BudgetAllocationExceeded(format!(
                "allocated {tool_calls} tool calls, limit {}",
                plan.budget.max_tool_calls
            )));
        }
        if tokens > plan.budget.max_tokens {
            return Err(PlanValidationError::BudgetAllocationExceeded(format!(
                "allocated {tokens} tokens, limit {}",
                plan.budget.max_tokens
            )));
        }

        for step in &plan.steps {
            let mut dependencies = BTreeSet::new();
            for dependency in &step.dependencies {
                if !by_id.contains_key(dependency.as_str()) {
                    return Err(PlanValidationError::MissingDependency {
                        step: step.id.clone(),
                        dependency: dependency.clone(),
                    });
                }
                if !dependencies.insert(dependency) {
                    return Err(PlanValidationError::DuplicateDependency {
                        step: step.id.clone(),
                        dependency: dependency.clone(),
                    });
                }
            }
        }

        let order = topological_order(plan)?;
        if order.len() != plan.steps.len() {
            return Err(PlanValidationError::Cycle);
        }

        let planners = steps_of_kind(plan, ResearchStepKind::Planner);
        let retrievals = steps_of_kind(plan, ResearchStepKind::Retrieval);
        let syntheses = steps_of_kind(plan, ResearchStepKind::Synthesis);
        let verifiers = steps_of_kind(plan, ResearchStepKind::CitationVerifier);
        if planners.len() != 1
            || retrievals.is_empty()
            || syntheses.len() != 1
            || verifiers.len() != 1
        {
            return Err(PlanValidationError::InvalidShape(
                "research DAG requires exactly one planner, one synthesis, one citation verifier, and at least one retrieval step"
                    .to_string(),
            ));
        }
        let planner = planners[0];
        let synthesis = syntheses[0];
        let verifier = verifiers[0];
        if !planner.dependencies.is_empty() {
            return Err(PlanValidationError::InvalidShape(
                "planner must be a root step".to_string(),
            ));
        }
        for retrieval in &retrievals {
            if !is_ancestor(plan, &planner.id, &retrieval.id) {
                return Err(PlanValidationError::InvalidShape(format!(
                    "retrieval step {} must descend from planner",
                    retrieval.id
                )));
            }
            if !is_ancestor(plan, &retrieval.id, &synthesis.id) {
                return Err(PlanValidationError::InvalidShape(format!(
                    "synthesis must descend from retrieval step {}",
                    retrieval.id
                )));
            }
        }
        if !is_ancestor(plan, &synthesis.id, &verifier.id) {
            return Err(PlanValidationError::InvalidShape(
                "citation verifier must descend from synthesis".to_string(),
            ));
        }
        if std::iter::once(planner)
            .chain(retrievals.iter().copied())
            .chain(std::iter::once(synthesis))
            .any(|step| step.worker_identity == verifier.worker_identity)
        {
            return Err(PlanValidationError::InvalidShape(
                "citation verifier identity must differ from planner, retrieval workers, and synthesizer identities"
                    .to_string(),
            ));
        }
        if plan.steps.iter().any(|step| {
            step.dependencies
                .iter()
                .any(|dependency| dependency == &verifier.id)
        }) {
            return Err(PlanValidationError::InvalidShape(
                "citation verifier must be terminal".to_string(),
            ));
        }
        Ok(())
    }

    pub async fn execute<F, Fut>(
        plan: ResearchPlan,
        cancellation: CancellationToken,
        worker: F,
    ) -> Result<ResearchExecutionReport, PlanValidationError>
    where
        F: Fn(WorkerRequest) -> Fut + Sync,
        Fut: Future<Output = Result<EvidenceArtifact, WorkerFailure>>,
    {
        Self::validate(&plan)?;
        let deadline = Instant::now() + plan.budget.deadline;
        let by_id: BTreeMap<String, ResearchStep> = plan
            .steps
            .iter()
            .cloned()
            .map(|step| (step.id.clone(), step))
            .collect();
        let mut records: BTreeMap<String, StepExecution> = by_id
            .keys()
            .map(|id| {
                (
                    id.clone(),
                    StepExecution {
                        step_id: id.clone(),
                        status: StepExecutionStatus::Pending,
                        usage: ResourceUsage::default(),
                    },
                )
            })
            .collect();
        let mut artifacts = BTreeMap::new();
        let mut forced_outcome = None;

        loop {
            if records.values().all(|record| is_terminal(&record.status)) {
                break;
            }
            if cancellation.is_cancelled() {
                mark_unfinished(&mut records, StepExecutionStatus::Cancelled);
                forced_outcome = Some(TerminalOutcome::Cancelled);
                break;
            }
            if Instant::now() >= deadline {
                mark_unfinished(&mut records, StepExecutionStatus::TimedOut);
                forced_outcome = Some(TerminalOutcome::TimedOut);
                break;
            }

            let mut changed = false;
            for step in by_id.values() {
                if !matches!(records[&step.id].status, StepExecutionStatus::Pending) {
                    continue;
                }
                let failed_dependencies: Vec<String> = step
                    .dependencies
                    .iter()
                    .filter(|dependency| {
                        matches!(
                            records[*dependency].status,
                            StepExecutionStatus::Failed(_)
                                | StepExecutionStatus::Blocked { .. }
                                | StepExecutionStatus::Cancelled
                                | StepExecutionStatus::TimedOut
                        )
                    })
                    .cloned()
                    .collect();
                if !failed_dependencies.is_empty() {
                    records.get_mut(&step.id).expect("known step").status =
                        StepExecutionStatus::Blocked {
                            failed_dependencies,
                        };
                    changed = true;
                }
            }

            let mut ready: Vec<&ResearchStep> = by_id
                .values()
                .filter(|step| {
                    matches!(records[&step.id].status, StepExecutionStatus::Pending)
                        && step.dependencies.iter().all(|dependency| {
                            matches!(records[dependency].status, StepExecutionStatus::Succeeded)
                        })
                })
                .collect();
            ready.sort_by(|left, right| left.id.cmp(&right.id));
            if ready.is_empty() {
                if changed {
                    continue;
                }
                break;
            }

            // Only independent dependency-ready retrieval steps may share a wave. Planner,
            // synthesis, and verification are deliberately serialized.
            let selected: Vec<ResearchStep> = if ready[0].kind == ResearchStepKind::Retrieval {
                ready
                    .into_iter()
                    .filter(|step| step.kind == ResearchStepKind::Retrieval)
                    .take(plan.budget.max_workers)
                    .cloned()
                    .collect()
            } else {
                vec![ready[0].clone()]
            };

            let mut calls = Vec::with_capacity(selected.len());
            let mut wave_contexts = Vec::with_capacity(selected.len());
            for step in selected {
                records.get_mut(&step.id).expect("known step").status =
                    StepExecutionStatus::Running;
                let dependency_artifacts = step
                    .dependencies
                    .iter()
                    .filter_map(|dependency| artifacts.get(dependency).cloned())
                    .collect();
                let context = WorkerContext::new(step.budget, deadline, cancellation.clone());
                wave_contexts.push((step.id.clone(), context.clone()));
                let request = WorkerRequest {
                    step: step.clone(),
                    dependency_artifacts,
                    context: context.clone(),
                };
                let future = worker(request);
                calls.push(async move { (step, context.clone(), future.await) });
            }

            let wave = tokio::select! {
                biased;
                _ = cancellation.cancelled() => None,
                result = timeout_at(deadline, join_all(calls)) => result.ok(),
            };
            let Some(results) = wave else {
                for (step_id, context) in wave_contexts {
                    records.get_mut(&step_id).expect("known step").usage = context.usage();
                }
                let outcome = if cancellation.is_cancelled() {
                    mark_unfinished(&mut records, StepExecutionStatus::Cancelled);
                    TerminalOutcome::Cancelled
                } else {
                    mark_unfinished(&mut records, StepExecutionStatus::TimedOut);
                    TerminalOutcome::TimedOut
                };
                forced_outcome = Some(outcome);
                break;
            };

            // `join_all` preserves the sorted input order, so commits and dependent scheduling are
            // deterministic even if retrieval futures complete in a different order.
            for (step, context, result) in results {
                let record = records.get_mut(&step.id).expect("known step");
                record.usage = context.usage();
                match result.and_then(|artifact| validate_artifact(&step, &artifacts, artifact)) {
                    Ok(artifact) => {
                        record.status = StepExecutionStatus::Succeeded;
                        artifacts.insert(step.id, artifact);
                    }
                    Err(failure) => record.status = StepExecutionStatus::Failed(failure),
                }
            }
        }

        let outcome = forced_outcome.unwrap_or_else(|| derive_outcome(&plan, &records, &artifacts));
        let usage = records
            .values()
            .fold(ResourceUsage::default(), |mut total, record| {
                total.tool_calls = total.tool_calls.saturating_add(record.usage.tool_calls);
                total.tokens = total.tokens.saturating_add(record.usage.tokens);
                total
            });
        Ok(ResearchExecutionReport {
            outcome,
            steps: records.into_values().collect(),
            artifacts: artifacts.into_iter().collect(),
            usage,
        })
    }
}

fn steps_of_kind(plan: &ResearchPlan, kind: ResearchStepKind) -> Vec<&ResearchStep> {
    plan.steps.iter().filter(|step| step.kind == kind).collect()
}

fn topological_order(plan: &ResearchPlan) -> Result<Vec<String>, PlanValidationError> {
    let mut indegree: BTreeMap<String, usize> = plan
        .steps
        .iter()
        .map(|step| (step.id.clone(), step.dependencies.len()))
        .collect();
    let mut dependents: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for step in &plan.steps {
        for dependency in &step.dependencies {
            dependents
                .entry(dependency.clone())
                .or_default()
                .push(step.id.clone());
        }
    }
    for children in dependents.values_mut() {
        children.sort();
    }
    let mut ready: VecDeque<String> = indegree
        .iter()
        .filter(|(_, count)| **count == 0)
        .map(|(id, _)| id.clone())
        .collect();
    let mut order = Vec::with_capacity(plan.steps.len());
    while let Some(id) = ready.pop_front() {
        order.push(id.clone());
        if let Some(children) = dependents.get(&id) {
            for child in children {
                let count = indegree.get_mut(child).expect("known dependent");
                *count -= 1;
                if *count == 0 {
                    let position = ready
                        .iter()
                        .position(|queued| queued > child)
                        .unwrap_or(ready.len());
                    ready.insert(position, child.clone());
                }
            }
        }
    }
    if order.len() == plan.steps.len() {
        Ok(order)
    } else {
        Err(PlanValidationError::Cycle)
    }
}

fn is_ancestor(plan: &ResearchPlan, ancestor: &str, descendant: &str) -> bool {
    let by_id: BTreeMap<&str, &ResearchStep> = plan
        .steps
        .iter()
        .map(|step| (step.id.as_str(), step))
        .collect();
    let mut pending = vec![descendant];
    let mut seen = BTreeSet::new();
    while let Some(id) = pending.pop() {
        if !seen.insert(id) {
            continue;
        }
        let Some(step) = by_id.get(id) else {
            continue;
        };
        for dependency in &step.dependencies {
            if dependency == ancestor {
                return true;
            }
            pending.push(dependency);
        }
    }
    false
}

fn validate_artifact(
    step: &ResearchStep,
    completed: &BTreeMap<String, EvidenceArtifact>,
    artifact: EvidenceArtifact,
) -> Result<EvidenceArtifact, WorkerFailure> {
    if artifact.artifact_ref.trim().is_empty() {
        return Err(WorkerFailure::new(
            "invalid_artifact_ref",
            "artifact_ref must be a durable non-empty reference",
        ));
    }
    if artifact.produced_by != step.worker_identity {
        return Err(WorkerFailure::new(
            "worker_identity_mismatch",
            "artifact producer does not match the assigned worker identity",
        ));
    }
    if artifact
        .evidence
        .iter()
        .any(|reference| reference.artifact_ref.trim().is_empty())
    {
        return Err(WorkerFailure::new(
            "invalid_evidence_ref",
            "evidence references must be non-empty durable references",
        ));
    }
    if step.kind == ResearchStepKind::Retrieval && artifact.evidence.is_empty() {
        return Err(WorkerFailure::new(
            "missing_retrieval_evidence",
            "retrieval steps must return at least one evidence artifact reference",
        ));
    }
    if step.kind != ResearchStepKind::CitationVerifier && !artifact.citation_verdicts.is_empty() {
        return Err(WorkerFailure::new(
            "verdict_from_non_verifier",
            "only a citation verifier may emit citation verdicts",
        ));
    }
    if step.kind == ResearchStepKind::CitationVerifier && !artifact.citations.is_empty() {
        return Err(WorkerFailure::new(
            "citation_from_verifier",
            "the verifier must judge synthesis citations, not author replacements",
        ));
    }

    let available_evidence: BTreeSet<&str> = completed
        .values()
        .flat_map(|prior| prior.evidence.iter())
        .map(|reference| reference.artifact_ref.as_str())
        .collect();
    let mut citation_ids = BTreeSet::new();
    for citation in &artifact.citations {
        if citation.id.trim().is_empty()
            || citation.claim.trim().is_empty()
            || citation.claim.len() > MAX_CITATION_CLAIM_BYTES
            || !citation_ids.insert(citation.id.as_str())
            || citation.evidence.is_empty()
            || citation
                .evidence
                .iter()
                .any(|reference| !available_evidence.contains(reference.artifact_ref.as_str()))
        {
            return Err(WorkerFailure::new(
                "invalid_citation",
                "citations must carry a bounded claim, be unique, and reference evidence returned by prior steps",
            ));
        }
    }
    Ok(artifact)
}

fn derive_outcome(
    plan: &ResearchPlan,
    records: &BTreeMap<String, StepExecution>,
    artifacts: &BTreeMap<String, EvidenceArtifact>,
) -> TerminalOutcome {
    if records
        .values()
        .all(|record| matches!(record.status, StepExecutionStatus::Succeeded))
    {
        let synthesis = plan
            .steps
            .iter()
            .find(|step| step.kind == ResearchStepKind::Synthesis)
            .expect("validated synthesis");
        let verifier = plan
            .steps
            .iter()
            .find(|step| step.kind == ResearchStepKind::CitationVerifier)
            .expect("validated verifier");
        let synthesis_artifact = &artifacts[&synthesis.id];
        let verifier_artifact = &artifacts[&verifier.id];
        let mut verdicts = BTreeMap::new();
        let mut duplicate_verdicts = BTreeSet::new();
        for verdict in &verifier_artifact.citation_verdicts {
            if verdicts
                .insert(verdict.citation_id.as_str(), verdict)
                .is_some()
            {
                duplicate_verdicts.insert(verdict.citation_id.clone());
            }
        }
        // A synthesis with no citations at all has verified nothing; it must
        // not finalize as Completed just because there was nothing to check.
        if synthesis_artifact.citations.is_empty() {
            return TerminalOutcome::FinalizationFailed {
                unsupported_citations: vec!["synthesis_produced_no_citations".to_string()],
            };
        }
        let mut unsupported = Vec::new();
        for citation in &synthesis_artifact.citations {
            let citation_refs: BTreeSet<&EvidenceRef> = citation.evidence.iter().collect();
            let supported = verdicts.get(citation.id.as_str()).is_some_and(|verdict| {
                // The verdict must attest EXACTLY the citation's evidence set:
                // a subset would let one verified reference carry unverified
                // companions, and an empty set attests nothing.
                let verdict_refs: BTreeSet<&EvidenceRef> = verdict.evidence.iter().collect();
                verdict.supported && !citation_refs.is_empty() && verdict_refs == citation_refs
            });
            if !supported || duplicate_verdicts.contains(&citation.id) {
                unsupported.push(citation.id.clone());
            }
        }
        for verdict_id in verdicts.keys() {
            if !synthesis_artifact
                .citations
                .iter()
                .any(|citation| citation.id == *verdict_id)
            {
                unsupported.push((*verdict_id).to_string());
            }
        }
        unsupported.sort();
        unsupported.dedup();
        if unsupported.is_empty() {
            TerminalOutcome::Completed
        } else {
            TerminalOutcome::FinalizationFailed {
                unsupported_citations: unsupported,
            }
        }
    } else if records
        .values()
        .any(|record| matches!(record.status, StepExecutionStatus::Succeeded))
    {
        TerminalOutcome::PartialFailure
    } else {
        TerminalOutcome::Failed
    }
}

fn is_terminal(status: &StepExecutionStatus) -> bool {
    matches!(
        status,
        StepExecutionStatus::Succeeded
            | StepExecutionStatus::Failed(_)
            | StepExecutionStatus::Blocked { .. }
            | StepExecutionStatus::Cancelled
            | StepExecutionStatus::TimedOut
    )
}

fn mark_unfinished(
    records: &mut BTreeMap<String, StepExecution>,
    terminal_status: StepExecutionStatus,
) {
    for record in records.values_mut() {
        if !is_terminal(&record.status) {
            record.status = terminal_status.clone();
        }
    }
}

#[cfg(test)]
#[path = "research_workflow/tests.rs"]
mod tests;
