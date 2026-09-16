//! Pure planning and restart rules for durable workflow frames.
//!
//! This module does not schedule work or write a ledger. It turns an already
//! validated workflow definition into a deterministic node order and decides
//! which canonical node attempt may be admitted next from durable frame state.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::step_policy::{GateDecision, PredecessorOutcome, TriggerRule};
use crate::workflow_definition::{
    NodeExecutionPolicy, WorkflowDefinition, WorkflowNode, WorkflowNodeKind,
};

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum SequentialNodeDirective {
    Sequence,
    Task {
        execution_policy: NodeExecutionPolicy,
    },
    Approval {
        authority: String,
        when: Option<String>,
    },
    Review {
        independent: bool,
        execution_policy: NodeExecutionPolicy,
    },
    Wait {
        predicate: String,
    },
    Parallel {
        max_concurrency: u32,
        children: Vec<PlannedWorkflowNode>,
    },
    Loop {
        max_iterations: u32,
        until: LoopStopCondition,
        children: Vec<PlannedWorkflowNode>,
    },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LoopStopCondition {
    ReviewApproved { node_id: String },
    ValidationPassed { node_id: String },
    FrameSucceeded { node_id: String },
    TaskState { node_id: String, state: String },
}

impl LoopStopCondition {
    pub fn evaluate(&self, evidence: &LoopStopEvidence) -> bool {
        match self {
            Self::ReviewApproved { node_id }
            | Self::ValidationPassed { node_id }
            | Self::FrameSucceeded { node_id } => evidence
                .outcomes
                .get(node_id)
                .is_some_and(|outcome| *outcome == PredecessorOutcome::Succeeded),
            Self::TaskState { node_id, state } => evidence
                .task_states
                .get(node_id)
                .is_some_and(|actual| actual == state),
        }
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct LoopStopEvidence {
    pub outcomes: BTreeMap<String, PredecessorOutcome>,
    pub task_states: BTreeMap<String, String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlannedWorkflowNode {
    pub node_id: String,
    pub node_kind: WorkflowNodeKind,
    pub label: Option<String>,
    pub parent_node_id: Option<String>,
    pub node_order: u32,
    pub directive: SequentialNodeDirective,
}

impl PlannedWorkflowNode {
    pub fn is_actionable(&self) -> bool {
        !matches!(self.directive, SequentialNodeDirective::Sequence)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SequentialPlanError {
    InvalidLoopStopCondition {
        node_id: String,
        predicate: String,
    },
    UnsupportedCompositionChild {
        parent_node_id: String,
        node_id: String,
        node_kind: WorkflowNodeKind,
    },
    TooManyNodes,
}

impl std::fmt::Display for SequentialPlanError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidLoopStopCondition { node_id, predicate } => write!(
                formatter,
                "workflow loop `{node_id}` has unsupported typed stop condition `{predicate}`"
            ),
            Self::UnsupportedCompositionChild {
                parent_node_id,
                node_id,
                node_kind,
            } => write!(
                formatter,
                "workflow composition `{parent_node_id}` cannot lower child `{node_id}` of kind {node_kind:?} without recursive scheduling"
            ),
            Self::TooManyNodes => formatter.write_str("workflow node order exceeds u32"),
        }
    }
}

impl std::error::Error for SequentialPlanError {}

pub fn plan_sequential_workflow(
    definition: &WorkflowDefinition,
) -> Result<Vec<PlannedWorkflowNode>, SequentialPlanError> {
    let mut nodes = Vec::new();
    let mut next_order = 0;
    plan_node(
        definition.root(),
        None,
        definition
            .budgets()
            .and_then(|budgets| budgets.max_parallelism()),
        &mut next_order,
        &mut nodes,
    )?;
    Ok(nodes)
}

fn plan_node(
    node: &WorkflowNode,
    parent_node_id: Option<&str>,
    workflow_max_parallelism: Option<u32>,
    next_order: &mut u32,
    planned: &mut Vec<PlannedWorkflowNode>,
) -> Result<(), SequentialPlanError> {
    let node_order = *next_order;
    *next_order = next_order
        .checked_add(1)
        .ok_or(SequentialPlanError::TooManyNodes)?;
    let directive = match node {
        WorkflowNode::Sequence(_) => SequentialNodeDirective::Sequence,
        WorkflowNode::Task(task) => SequentialNodeDirective::Task {
            execution_policy: task.execution_policy().clone(),
        },
        WorkflowNode::Approval(approval) => SequentialNodeDirective::Approval {
            authority: approval.authority().to_owned(),
            when: approval
                .when()
                .map(|predicate| predicate.as_str().to_owned()),
        },
        WorkflowNode::Review(review) => SequentialNodeDirective::Review {
            independent: review.independent(),
            execution_policy: review.execution_policy().clone(),
        },
        WorkflowNode::Wait(wait) => SequentialNodeDirective::Wait {
            predicate: wait.predicate().as_str().to_owned(),
        },
        WorkflowNode::Parallel(parallel) => {
            let mut children = Vec::new();
            for child in parallel.children() {
                validate_composition_child(node.id(), child)?;
                plan_node(
                    child,
                    Some(node.id()),
                    workflow_max_parallelism,
                    next_order,
                    &mut children,
                )?;
            }
            SequentialNodeDirective::Parallel {
                max_concurrency: workflow_max_parallelism
                    .map_or(parallel.max_concurrency(), |global| {
                        global.min(parallel.max_concurrency())
                    }),
                children,
            }
        }
        WorkflowNode::Loop(loop_node) => {
            let mut children = Vec::new();
            for child in loop_node.children() {
                validate_composition_child(node.id(), child)?;
                plan_node(
                    child,
                    Some(node.id()),
                    workflow_max_parallelism,
                    next_order,
                    &mut children,
                )?;
            }
            SequentialNodeDirective::Loop {
                max_iterations: loop_node.max_iterations(),
                until: parse_loop_stop_condition(node.id(), loop_node.until().as_str(), &children)?,
                children,
            }
        }
    };
    planned.push(PlannedWorkflowNode {
        node_id: node.id().to_owned(),
        node_kind: node.kind(),
        label: node.label().map(str::to_owned),
        parent_node_id: parent_node_id.map(str::to_owned),
        node_order,
        directive,
    });
    if let WorkflowNode::Sequence(sequence) = node {
        for child in sequence.children() {
            plan_node(
                child,
                Some(node.id()),
                workflow_max_parallelism,
                next_order,
                planned,
            )?;
        }
    }
    Ok(())
}

fn validate_composition_child(
    parent_node_id: &str,
    child: &WorkflowNode,
) -> Result<(), SequentialPlanError> {
    match child {
        WorkflowNode::Task(_) | WorkflowNode::Review(_) => Ok(()),
        WorkflowNode::Sequence(sequence) => {
            for descendant in sequence.children() {
                validate_composition_child(parent_node_id, descendant)?;
            }
            Ok(())
        }
        _ => Err(SequentialPlanError::UnsupportedCompositionChild {
            parent_node_id: parent_node_id.to_owned(),
            node_id: child.id().to_owned(),
            node_kind: child.kind(),
        }),
    }
}

fn parse_loop_stop_condition(
    loop_node_id: &str,
    predicate: &str,
    children: &[PlannedWorkflowNode],
) -> Result<LoopStopCondition, SequentialPlanError> {
    let by_node_id = |node_id: &str, kind: WorkflowNodeKind| {
        children
            .iter()
            .any(|child| child.node_id == node_id && child.node_kind == kind)
    };
    if let Some(node_id) = predicate.strip_suffix(".approved") {
        if by_node_id(node_id, WorkflowNodeKind::Review)
            || by_node_id(node_id, WorkflowNodeKind::Approval)
        {
            return Ok(LoopStopCondition::ReviewApproved {
                node_id: node_id.to_owned(),
            });
        }
    }
    if let Some(output_name) = predicate.strip_suffix(".passed") {
        if let Some(node_id) = children.iter().find_map(|child| match &child.directive {
            SequentialNodeDirective::Task { execution_policy }
            | SequentialNodeDirective::Review {
                execution_policy, ..
            } if execution_policy.output() == Some(output_name) => Some(child.node_id.clone()),
            _ => None,
        }) {
            return Ok(LoopStopCondition::ValidationPassed { node_id });
        }
    }
    if let Some(node_id) = predicate.strip_prefix("frame_succeeded:") {
        if children.iter().any(|child| child.node_id == node_id) {
            return Ok(LoopStopCondition::FrameSucceeded {
                node_id: node_id.to_owned(),
            });
        }
    }
    if let Some(rest) = predicate.strip_prefix("task_state:") {
        if let Some((node_id, state)) = rest.split_once(':') {
            if children.iter().any(|child| child.node_id == node_id)
                && matches!(state, "done" | "closed" | "cancelled")
            {
                return Ok(LoopStopCondition::TaskState {
                    node_id: node_id.to_owned(),
                    state: state.to_owned(),
                });
            }
        }
    }
    Err(SequentialPlanError::InvalidLoopStopCondition {
        node_id: loop_node_id.to_owned(),
        predicate: predicate.to_owned(),
    })
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkflowFrameStatus {
    Queued,
    Running,
    Waiting,
    SettlementPending,
    Succeeded,
    Failed,
    Cancelled,
    Skipped,
    Interrupted,
}

impl WorkflowFrameStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Waiting => "waiting",
            Self::SettlementPending => "settlement_pending",
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::Skipped => "skipped",
            Self::Interrupted => "interrupted",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "queued" => Some(Self::Queued),
            "running" => Some(Self::Running),
            "waiting" => Some(Self::Waiting),
            "settlement_pending" => Some(Self::SettlementPending),
            "succeeded" => Some(Self::Succeeded),
            "failed" => Some(Self::Failed),
            "cancelled" => Some(Self::Cancelled),
            "skipped" => Some(Self::Skipped),
            "interrupted" => Some(Self::Interrupted),
            _ => None,
        }
    }

    pub fn is_settled_success(self) -> bool {
        matches!(self, Self::Succeeded | Self::Skipped)
    }

    pub fn is_active(self) -> bool {
        matches!(
            self,
            Self::Queued | Self::Running | Self::Waiting | Self::SettlementPending
        )
    }

    pub fn predecessor_outcome(self) -> PredecessorOutcome {
        match self {
            Self::Succeeded => PredecessorOutcome::Succeeded,
            Self::Failed | Self::Interrupted => PredecessorOutcome::Failed,
            Self::Cancelled => PredecessorOutcome::Cancelled,
            Self::Skipped => PredecessorOutcome::Skipped,
            Self::Queued | Self::Running | Self::Waiting | Self::SettlementPending => {
                PredecessorOutcome::Pending
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CompositionHardStop {
    Cancelled,
    BudgetExhausted,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ParallelDecision<'a> {
    Admit(Vec<&'a PlannedWorkflowNode>),
    Hold,
    JoinSucceeded,
    JoinFailed,
    HardStop(CompositionHardStop),
}

pub fn next_parallel_decision<'a>(
    children: &'a [PlannedWorkflowNode],
    latest_status_by_node: &BTreeMap<String, WorkflowFrameStatus>,
    max_concurrency: u32,
    hard_stop: Option<CompositionHardStop>,
) -> ParallelDecision<'a> {
    if let Some(stop) = hard_stop {
        return ParallelDecision::HardStop(stop);
    }
    let actionable = children
        .iter()
        .filter(|child| child.is_actionable())
        .collect::<Vec<_>>();
    let outcomes = actionable
        .iter()
        .map(|child| {
            latest_status_by_node
                .get(&child.node_id)
                .copied()
                .map(WorkflowFrameStatus::predecessor_outcome)
                .unwrap_or(PredecessorOutcome::Pending)
        })
        .collect::<Vec<_>>();
    match TriggerRule::AllSuccess.evaluate(&outcomes) {
        GateDecision::Admit if outcomes.iter().all(|outcome| outcome.is_terminal()) => {
            return ParallelDecision::JoinSucceeded;
        }
        GateDecision::Skip => return ParallelDecision::JoinFailed,
        GateDecision::Admit | GateDecision::Hold => {}
    }
    let active = actionable
        .iter()
        .filter(|child| {
            latest_status_by_node
                .get(&child.node_id)
                .is_some_and(|status| status.is_active())
        })
        .count();
    let open_slots = usize::try_from(max_concurrency)
        .unwrap_or(usize::MAX)
        .saturating_sub(active);
    let admit = actionable
        .into_iter()
        .filter(|child| !latest_status_by_node.contains_key(&child.node_id))
        .take(open_slots)
        .collect::<Vec<_>>();
    if admit.is_empty() {
        ParallelDecision::Hold
    } else {
        ParallelDecision::Admit(admit)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum LoopDecision<'a> {
    Admit(&'a PlannedWorkflowNode),
    Skip(&'a PlannedWorkflowNode),
    Hold,
    StopSatisfied,
    StartNextIteration,
    MaxIterationsExhausted,
    HardStop(CompositionHardStop),
}

#[allow(clippy::excessive_nesting, reason = "loop scheduling decision table")]
pub fn next_loop_decision<'a>(
    children: &'a [PlannedWorkflowNode],
    latest_status_by_node: &BTreeMap<String, WorkflowFrameStatus>,
    task_states_by_node: &BTreeMap<String, String>,
    iteration: u32,
    max_iterations: u32,
    until: &LoopStopCondition,
    hard_stop: Option<CompositionHardStop>,
) -> LoopDecision<'a> {
    if let Some(stop) = hard_stop {
        return LoopDecision::HardStop(stop);
    }
    for child in children.iter().filter(|child| child.is_actionable()) {
        match latest_status_by_node.get(&child.node_id).copied() {
            None => {
                let when = match &child.directive {
                    SequentialNodeDirective::Task { execution_policy }
                    | SequentialNodeDirective::Review {
                        execution_policy, ..
                    } => execution_policy.when(),
                    _ => None,
                };
                if let Some(review_node_id) = when
                    .and_then(|predicate| predicate.strip_prefix('!'))
                    .and_then(|predicate| predicate.strip_suffix(".approved"))
                {
                    if latest_status_by_node
                        .get(review_node_id)
                        .is_some_and(|status| *status == WorkflowFrameStatus::Succeeded)
                    {
                        return LoopDecision::Skip(child);
                    }
                }
                return LoopDecision::Admit(child);
            }
            Some(status) if status.is_active() => return LoopDecision::Hold,
            Some(_) => continue,
        }
    }
    let evidence = LoopStopEvidence {
        outcomes: latest_status_by_node
            .iter()
            .map(|(node_id, status)| (node_id.clone(), status.predecessor_outcome()))
            .collect(),
        task_states: task_states_by_node.clone(),
    };
    if until.evaluate(&evidence) {
        LoopDecision::StopSatisfied
    } else if iteration >= max_iterations {
        LoopDecision::MaxIterationsExhausted
    } else {
        LoopDecision::StartNextIteration
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SequentialDecision<'a> {
    AdmitFirstAttempt(&'a PlannedWorkflowNode),
    ResumeExisting(&'a PlannedWorkflowNode),
    AdmitRetryAttempt(&'a PlannedWorkflowNode),
    Blocked {
        node: &'a PlannedWorkflowNode,
        status: WorkflowFrameStatus,
    },
    Complete,
}

pub fn next_sequential_decision<'a>(
    plan: &'a [PlannedWorkflowNode],
    latest_status_by_node: &BTreeMap<String, WorkflowFrameStatus>,
) -> SequentialDecision<'a> {
    for node in plan.iter().filter(|node| node.is_actionable()) {
        match latest_status_by_node.get(&node.node_id).copied() {
            None => return SequentialDecision::AdmitFirstAttempt(node),
            Some(status) if status.is_settled_success() => continue,
            Some(status) if status.is_active() => {
                return SequentialDecision::ResumeExisting(node);
            }
            Some(WorkflowFrameStatus::Failed | WorkflowFrameStatus::Interrupted) => {
                return SequentialDecision::AdmitRetryAttempt(node);
            }
            Some(status @ WorkflowFrameStatus::Cancelled) => {
                return SequentialDecision::Blocked { node, status };
            }
            Some(_) => unreachable!("all workflow frame statuses are classified"),
        }
    }
    SequentialDecision::Complete
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workflow_definition::compile_workflow_markdown;

    fn compile(tree: &str) -> WorkflowDefinition {
        let source = format!(
            "---\nname: Sequential proof\nversion: 1\n---\n\n```hsm-workflow\n{tree}\n```\n"
        );
        compile_workflow_markdown(&source)
            .expect("valid workflow")
            .definition()
            .clone()
    }

    #[test]
    fn plans_supported_nodes_in_stable_preorder() {
        let definition = compile(
            r#"<Sequence id="delivery">
  <Task id="implement" profile="auto" />
  <Sequence id="gates">
    <Review id="review" independent="true" profile="reviewer" />
    <Approval id="ship" authority="dri" />
    <Wait id="deploy-window" predicate="signal.deploy" />
  </Sequence>
</Sequence>"#,
        );
        let plan = plan_sequential_workflow(&definition).expect("sequential plan");
        assert_eq!(
            plan.iter()
                .map(|node| node.node_id.as_str())
                .collect::<Vec<_>>(),
            [
                "delivery",
                "implement",
                "gates",
                "review",
                "ship",
                "deploy-window"
            ]
        );
        assert_eq!(plan[3].parent_node_id.as_deref(), Some("gates"));
        assert!(matches!(
            plan[3].directive,
            SequentialNodeDirective::Review {
                independent: true,
                ..
            }
        ));
    }

    #[test]
    fn composition_nodes_own_nested_plans_without_global_double_admission() {
        let definition = compile(
            r#"<Sequence id="root">
  <Parallel id="fleet" maxConcurrency="2"><Task id="a" /><Task id="b" /></Parallel>
  <Loop id="repair" maxIterations="2" until="review.approved"><Review id="review" independent="true" /></Loop>
  <Task id="after" />
</Sequence>"#,
        );
        let plan = plan_sequential_workflow(&definition).unwrap();
        assert_eq!(
            plan.iter()
                .map(|node| node.node_id.as_str())
                .collect::<Vec<_>>(),
            ["root", "fleet", "repair", "after"]
        );
        let SequentialNodeDirective::Parallel {
            max_concurrency,
            children,
        } = &plan[1].directive
        else {
            panic!("parallel container directive")
        };
        assert_eq!(*max_concurrency, 2);
        assert_eq!(
            children
                .iter()
                .map(|node| node.node_id.as_str())
                .collect::<Vec<_>>(),
            ["a", "b"]
        );
        let SequentialNodeDirective::Loop {
            max_iterations,
            until,
            children,
        } = &plan[2].directive
        else {
            panic!("loop container directive")
        };
        assert_eq!(*max_iterations, 2);
        assert_eq!(
            until,
            &LoopStopCondition::ReviewApproved {
                node_id: "review".into()
            }
        );
        assert_eq!(children[0].parent_node_id.as_deref(), Some("repair"));
        assert!(plan[1].node_order < plan[2].node_order);
        assert!(plan[2].node_order < children[0].node_order);
    }

    #[test]
    fn invalid_loop_stop_conditions_fail_closed() {
        let error = plan_sequential_workflow(&compile(
            r#"<Loop id="repair" maxIterations="2" until="some prose"><Task id="a" /></Loop>"#,
        ))
        .unwrap_err();
        assert_eq!(
            error,
            SequentialPlanError::InvalidLoopStopCondition {
                node_id: "repair".into(),
                predicate: "some prose".into(),
            }
        );
    }

    #[test]
    fn composition_refuses_recursive_schedulers_and_per_child_wait_lanes() {
        for (tree, node_id, kind) in [
            (
                r#"<Parallel id="outer" maxConcurrency="2"><Loop id="inner" maxIterations="2" until="frame_succeeded:a"><Task id="a" /></Loop></Parallel>"#,
                "inner",
                WorkflowNodeKind::Loop,
            ),
            (
                r#"<Loop id="outer" maxIterations="2" until="frame_succeeded:a"><Wait id="wait" predicate="human_approval:ship" /><Task id="a" /></Loop>"#,
                "wait",
                WorkflowNodeKind::Wait,
            ),
        ] {
            assert_eq!(
                plan_sequential_workflow(&compile(tree)),
                Err(SequentialPlanError::UnsupportedCompositionChild {
                    parent_node_id: "outer".into(),
                    node_id: node_id.into(),
                    node_kind: kind,
                })
            );
        }
    }

    #[test]
    fn parallel_capacity_join_and_hard_stops_are_deterministic() {
        let plan = plan_sequential_workflow(&compile(
            r#"<Parallel id="fleet" maxConcurrency="2"><Task id="a" /><Task id="b" /><Task id="c" /></Parallel>"#,
        ))
        .unwrap();
        let SequentialNodeDirective::Parallel { children, .. } = &plan[0].directive else {
            panic!("parallel")
        };
        assert!(matches!(
            next_parallel_decision(children, &BTreeMap::new(), 2, None),
            ParallelDecision::Admit(nodes) if nodes.iter().map(|node| node.node_id.as_str()).collect::<Vec<_>>() == ["a", "b"]
        ));
        let statuses = BTreeMap::from([
            ("a".into(), WorkflowFrameStatus::Running),
            ("b".into(), WorkflowFrameStatus::Succeeded),
        ]);
        assert!(matches!(
            next_parallel_decision(children, &statuses, 2, None),
            ParallelDecision::Admit(nodes) if nodes[0].node_id == "c"
        ));
        let succeeded = BTreeMap::from([
            ("a".into(), WorkflowFrameStatus::Succeeded),
            ("b".into(), WorkflowFrameStatus::Succeeded),
            ("c".into(), WorkflowFrameStatus::Succeeded),
        ]);
        assert_eq!(
            next_parallel_decision(children, &succeeded, 2, None),
            ParallelDecision::JoinSucceeded
        );
        let failed = BTreeMap::from([("a".into(), WorkflowFrameStatus::Failed)]);
        assert_eq!(
            next_parallel_decision(children, &failed, 2, None),
            ParallelDecision::JoinFailed
        );
        assert_eq!(
            next_parallel_decision(
                children,
                &BTreeMap::new(),
                2,
                Some(CompositionHardStop::BudgetExhausted),
            ),
            ParallelDecision::HardStop(CompositionHardStop::BudgetExhausted)
        );
    }

    #[test]
    fn loop_is_attempt_indexed_and_stops_only_on_typed_evidence() {
        let plan = plan_sequential_workflow(&compile(
            r#"<Loop id="repair" maxIterations="2" until="review.approved"><Task id="fix" /><Review id="review" independent="true" /></Loop>"#,
        ))
        .unwrap();
        let SequentialNodeDirective::Loop {
            children,
            until,
            max_iterations,
        } = &plan[0].directive
        else {
            panic!("loop")
        };
        assert!(matches!(
            next_loop_decision(
                children,
                &BTreeMap::new(),
                &BTreeMap::new(),
                1,
                *max_iterations,
                until,
                None,
            ),
            LoopDecision::Admit(node) if node.node_id == "fix"
        ));
        let first_failed = BTreeMap::from([
            ("fix".into(), WorkflowFrameStatus::Succeeded),
            ("review".into(), WorkflowFrameStatus::Failed),
        ]);
        assert_eq!(
            next_loop_decision(
                children,
                &first_failed,
                &BTreeMap::new(),
                1,
                *max_iterations,
                until,
                None,
            ),
            LoopDecision::StartNextIteration
        );
        assert_eq!(
            next_loop_decision(
                children,
                &first_failed,
                &BTreeMap::new(),
                2,
                *max_iterations,
                until,
                None,
            ),
            LoopDecision::MaxIterationsExhausted
        );
        let approved = BTreeMap::from([
            ("fix".into(), WorkflowFrameStatus::Succeeded),
            ("review".into(), WorkflowFrameStatus::Succeeded),
        ]);
        assert_eq!(
            next_loop_decision(
                children,
                &approved,
                &BTreeMap::new(),
                2,
                *max_iterations,
                until,
                None,
            ),
            LoopDecision::StopSatisfied
        );
        assert_eq!(
            next_loop_decision(
                children,
                &BTreeMap::new(),
                &BTreeMap::new(),
                1,
                *max_iterations,
                until,
                Some(CompositionHardStop::Cancelled),
            ),
            LoopDecision::HardStop(CompositionHardStop::Cancelled)
        );
    }

    #[test]
    fn restart_rule_never_reruns_settled_nodes_and_retries_interrupted_work() {
        let definition = compile(
            r#"<Sequence id="delivery"><Task id="implement" /><Review id="review" independent="true" /></Sequence>"#,
        );
        let plan = plan_sequential_workflow(&definition).unwrap();
        let mut states = BTreeMap::new();
        assert!(matches!(
            next_sequential_decision(&plan, &states),
            SequentialDecision::AdmitFirstAttempt(node) if node.node_id == "implement"
        ));
        states.insert("implement".into(), WorkflowFrameStatus::Succeeded);
        states.insert("review".into(), WorkflowFrameStatus::Interrupted);
        assert!(matches!(
            next_sequential_decision(&plan, &states),
            SequentialDecision::AdmitRetryAttempt(node) if node.node_id == "review"
        ));
        states.insert("review".into(), WorkflowFrameStatus::Succeeded);
        assert_eq!(
            next_sequential_decision(&plan, &states),
            SequentialDecision::Complete
        );
    }

    #[test]
    fn active_and_cancelled_nodes_do_not_create_duplicate_attempts() {
        let definition = compile(r#"<Task id="work" />"#);
        let plan = plan_sequential_workflow(&definition).unwrap();
        for active in [
            WorkflowFrameStatus::Queued,
            WorkflowFrameStatus::Running,
            WorkflowFrameStatus::Waiting,
            WorkflowFrameStatus::SettlementPending,
        ] {
            let states = BTreeMap::from([("work".into(), active)]);
            assert!(matches!(
                next_sequential_decision(&plan, &states),
                SequentialDecision::ResumeExisting(_)
            ));
        }
        let states = BTreeMap::from([("work".into(), WorkflowFrameStatus::Cancelled)]);
        assert!(matches!(
            next_sequential_decision(&plan, &states),
            SequentialDecision::Blocked {
                status: WorkflowFrameStatus::Cancelled,
                ..
            }
        ));
    }

    #[test]
    fn frame_status_wire_names_round_trip() {
        for status in [
            WorkflowFrameStatus::Queued,
            WorkflowFrameStatus::Running,
            WorkflowFrameStatus::Waiting,
            WorkflowFrameStatus::SettlementPending,
            WorkflowFrameStatus::Succeeded,
            WorkflowFrameStatus::Failed,
            WorkflowFrameStatus::Cancelled,
            WorkflowFrameStatus::Skipped,
            WorkflowFrameStatus::Interrupted,
        ] {
            assert_eq!(WorkflowFrameStatus::parse(status.as_str()), Some(status));
        }
        assert_eq!(WorkflowFrameStatus::parse("unknown"), None);
    }
}
