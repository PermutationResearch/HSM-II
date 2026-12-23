//! Canonical executable-plan graph and closed expression ISA.
//!
//! A source-language frontend may compile a short JS-like program into this
//! contract, but the source language is never executed by the plan runtime.
//! The runtime interprets only the closed [`PlanExpression`] vocabulary and
//! materializes effectful call leaves into the existing [`CompanyOp`] seam.

use crate::{
    canonical_input_digest, canonical_json_bytes, CompanyOp, CompanyOpKind, EffectClass,
    WorkspaceEffectOperation,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

mod evidence;
mod replay;

pub use evidence::*;
pub use replay::*;

pub const EXECUTABLE_PLAN_SCHEMA_V1: &str = "hsm.company_os.executable_plan.v1";
pub const MAX_PLAN_COLLECTION_ITEMS: u8 = 10;
const MAX_EXPRESSION_NODES: usize = 1_024;
const MAX_PLAN_NODES: usize = 256;
const MAX_PLAN_DEPTH: usize = 32;
const MAX_SEQUENCE_STEPS: usize = 64;
const MAX_IDENTIFIER_BYTES: usize = 256;

/// A closed, JSON-shaped expression instruction set.
///
/// There are no dynamic calls, property setters, globals, coercions, I/O,
/// time, or randomness. `filter` and `map` bodies are evaluated with an
/// environment containing only their explicit binder.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum PlanExpression {
    Literal {
        value: Value,
    },
    Ref {
        name: String,
    },
    Get {
        value: Box<PlanExpression>,
        key: String,
    },
    Eq {
        left: Box<PlanExpression>,
        right: Box<PlanExpression>,
    },
    And {
        operands: Vec<PlanExpression>,
    },
    Or {
        operands: Vec<PlanExpression>,
    },
    Not {
        value: Box<PlanExpression>,
    },
    Array {
        items: Vec<PlanExpression>,
    },
    Object {
        fields: BTreeMap<String, PlanExpression>,
    },
    Filter {
        collection: Box<PlanExpression>,
        binder: String,
        predicate: Box<PlanExpression>,
        max_items: u8,
    },
    Map {
        collection: Box<PlanExpression>,
        binder: String,
        body: Box<PlanExpression>,
        max_items: u8,
    },
    Take {
        collection: Box<PlanExpression>,
        max_items: u8,
    },
}

impl PlanExpression {
    /// Validates this expression against the names available at its call site.
    pub fn validate_with_bindings<'a>(
        &self,
        bindings: impl IntoIterator<Item = &'a str>,
    ) -> Result<(), ExecutablePlanError> {
        let bindings = bindings
            .into_iter()
            .map(str::to_owned)
            .collect::<BTreeSet<_>>();
        let mut node_count = 0;
        validate_expression(self, &bindings, 0, &mut node_count)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlanEvaluationLimits {
    pub max_steps: u32,
    pub max_depth: u16,
    pub max_collection_items: u8,
    pub max_output_bytes: u32,
}

impl Default for PlanEvaluationLimits {
    fn default() -> Self {
        Self {
            max_steps: 10_000,
            max_depth: 64,
            max_collection_items: MAX_PLAN_COLLECTION_ITEMS,
            max_output_bytes: 256 * 1_024,
        }
    }
}

impl PlanEvaluationLimits {
    fn validate(self) -> Result<(), ExecutablePlanError> {
        if self.max_steps == 0 {
            return Err(invalid("limits.maxSteps", "must be greater than zero"));
        }
        if self.max_depth == 0 {
            return Err(invalid("limits.maxDepth", "must be greater than zero"));
        }
        if !(1..=MAX_PLAN_COLLECTION_ITEMS).contains(&self.max_collection_items) {
            return Err(invalid(
                "limits.maxCollectionItems",
                format!("must be 1..={MAX_PLAN_COLLECTION_ITEMS}"),
            ));
        }
        if self.max_output_bytes == 0 {
            return Err(invalid(
                "limits.maxOutputBytes",
                "must be greater than zero",
            ));
        }
        Ok(())
    }
}

/// Evaluates one expression against immutable JSON bindings.
pub fn evaluate_plan_expression(
    expression: &PlanExpression,
    bindings: &BTreeMap<String, Value>,
    limits: PlanEvaluationLimits,
) -> Result<Value, ExecutablePlanError> {
    limits.validate()?;
    expression.validate_with_bindings(bindings.keys().map(String::as_str))?;
    let mut evaluator = ExpressionEvaluator { limits, steps: 0 };
    evaluator.evaluate(expression, bindings, 0)
}

struct ExpressionEvaluator {
    limits: PlanEvaluationLimits,
    steps: u32,
}

impl ExpressionEvaluator {
    fn evaluate(
        &mut self,
        expression: &PlanExpression,
        bindings: &BTreeMap<String, Value>,
        depth: u16,
    ) -> Result<Value, ExecutablePlanError> {
        if depth > self.limits.max_depth {
            return Err(evaluation(
                "depth_limit_exceeded",
                "expression exceeded the evaluator depth budget",
            ));
        }
        self.charge_step()?;
        let value = match expression {
            PlanExpression::Literal { value } => value.clone(),
            PlanExpression::Ref { name } => bindings.get(name).cloned().ok_or_else(|| {
                evaluation(
                    "unbound_reference",
                    format!("binding {name:?} is unavailable"),
                )
            })?,
            PlanExpression::Get { value, key } => {
                let object = self.evaluate(value, bindings, depth + 1)?;
                object
                    .as_object()
                    .ok_or_else(|| evaluation("type_error", "get requires a JSON object"))?
                    .get(key)
                    .cloned()
                    .ok_or_else(|| {
                        evaluation("missing_key", format!("object key {key:?} is absent"))
                    })?
            }
            PlanExpression::Eq { left, right } => Value::Bool(
                self.evaluate(left, bindings, depth + 1)?
                    == self.evaluate(right, bindings, depth + 1)?,
            ),
            PlanExpression::And { operands } => {
                let mut result = true;
                for operand in operands {
                    let value = self.evaluate(operand, bindings, depth + 1)?;
                    let boolean = value
                        .as_bool()
                        .ok_or_else(|| evaluation("type_error", "and operands must be booleans"))?;
                    if !boolean {
                        result = false;
                        break;
                    }
                }
                Value::Bool(result)
            }
            PlanExpression::Or { operands } => {
                let mut result = false;
                for operand in operands {
                    let value = self.evaluate(operand, bindings, depth + 1)?;
                    let boolean = value
                        .as_bool()
                        .ok_or_else(|| evaluation("type_error", "or operands must be booleans"))?;
                    if boolean {
                        result = true;
                        break;
                    }
                }
                Value::Bool(result)
            }
            PlanExpression::Not { value } => {
                let value = self.evaluate(value, bindings, depth + 1)?;
                Value::Bool(
                    !value
                        .as_bool()
                        .ok_or_else(|| evaluation("type_error", "not requires a boolean"))?,
                )
            }
            PlanExpression::Array { items } => {
                self.require_collection_bound(items.len())?;
                let mut output = Vec::with_capacity(items.len());
                for item in items {
                    output.push(self.evaluate(item, bindings, depth + 1)?);
                }
                Value::Array(output)
            }
            PlanExpression::Object { fields } => {
                self.require_collection_bound(fields.len())?;
                let mut output = Map::new();
                for (key, child) in fields {
                    output.insert(key.clone(), self.evaluate(child, bindings, depth + 1)?);
                }
                Value::Object(output)
            }
            PlanExpression::Filter {
                collection,
                binder,
                predicate,
                max_items,
            } => {
                self.require_declared_bound(*max_items)?;
                let input = self.evaluate(collection, bindings, depth + 1)?;
                let input = input.as_array().ok_or_else(|| {
                    evaluation("type_error", "filter collection must be an array")
                })?;
                let mut output = Vec::new();
                for item in input.iter().take(usize::from(*max_items)) {
                    self.charge_step()?;
                    let body_bindings = BTreeMap::from([(binder.clone(), item.clone())]);
                    let selected = self.evaluate(predicate, &body_bindings, depth + 1)?;
                    if selected.as_bool().ok_or_else(|| {
                        evaluation("type_error", "filter predicate must return a boolean")
                    })? {
                        output.push(item.clone());
                    }
                }
                Value::Array(output)
            }
            PlanExpression::Map {
                collection,
                binder,
                body,
                max_items,
            } => {
                self.require_declared_bound(*max_items)?;
                let input = self.evaluate(collection, bindings, depth + 1)?;
                let input = input
                    .as_array()
                    .ok_or_else(|| evaluation("type_error", "map collection must be an array"))?;
                let mut output = Vec::new();
                for item in input.iter().take(usize::from(*max_items)) {
                    self.charge_step()?;
                    let body_bindings = BTreeMap::from([(binder.clone(), item.clone())]);
                    output.push(self.evaluate(body, &body_bindings, depth + 1)?);
                }
                Value::Array(output)
            }
            PlanExpression::Take {
                collection,
                max_items,
            } => {
                self.require_declared_bound(*max_items)?;
                let input = self.evaluate(collection, bindings, depth + 1)?;
                let input = input
                    .as_array()
                    .ok_or_else(|| evaluation("type_error", "take collection must be an array"))?;
                let mut output = Vec::new();
                for item in input.iter().take(usize::from(*max_items)) {
                    self.charge_step()?;
                    output.push(item.clone());
                }
                Value::Array(output)
            }
        };
        self.require_output_bound(&value)?;
        Ok(value)
    }

    fn charge_step(&mut self) -> Result<(), ExecutablePlanError> {
        self.steps = self.steps.saturating_add(1);
        if self.steps > self.limits.max_steps {
            return Err(evaluation(
                "step_limit_exceeded",
                "expression exceeded the evaluator step budget",
            ));
        }
        Ok(())
    }

    fn require_declared_bound(&self, max_items: u8) -> Result<(), ExecutablePlanError> {
        if max_items > self.limits.max_collection_items {
            return Err(evaluation(
                "collection_limit_exceeded",
                "expression max_items exceeds the evaluator collection budget",
            ));
        }
        Ok(())
    }

    fn require_collection_bound(&self, length: usize) -> Result<(), ExecutablePlanError> {
        if length > usize::from(self.limits.max_collection_items) {
            return Err(evaluation(
                "collection_limit_exceeded",
                "constructed collection exceeds the evaluator collection budget",
            ));
        }
        Ok(())
    }

    fn require_output_bound(&self, value: &Value) -> Result<(), ExecutablePlanError> {
        if canonical_json_bytes(value).len() > self.limits.max_output_bytes as usize {
            return Err(evaluation(
                "output_limit_exceeded",
                "expression value exceeds the evaluator output-byte budget",
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExecutablePlanCall {
    pub op_id: Uuid,
    pub capability: String,
    pub effect: EffectClass,
    pub arguments: PlanExpression,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result_binding: Option<String>,
    /// Declared retry behaviour for this leaf. Absent means one attempt, and
    /// an absent field serializes away so existing plan digests are unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry: Option<ExecutablePlanRetryPolicy>,
}

pub const MAX_PLAN_RETRY_ATTEMPTS: u8 = 10;
pub const MAX_PLAN_RETRY_MULTIPLIER: u8 = 10;
pub const MAX_PLAN_RETRY_BACKOFF_MS: u32 = 60_000;

/// The plan-wire form of a step retry policy.
///
/// The runtime converts this wire type into a core `RetryPolicy` in
/// `executable_plan_runtime::step_retry_policy` before scheduling a step.
/// This mirror exists because the contract crate sits below `company-os-core`
/// and because a sealed plan is hashed: the multiplier is an integer so the
/// canonical digest never depends on float formatting. Bounds are small on
/// purpose; the scheduler waits between attempts while it holds the run lock.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExecutablePlanRetryPolicy {
    /// Total attempts including the first.
    pub max_attempts: u8,
    pub initial_backoff_ms: u32,
    pub max_backoff_ms: u32,
    pub backoff_multiplier: u8,
    /// Retryable failure classes. `None` means all of them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retryable: Option<Vec<PlanRetryableFailure>>,
}

/// Failure classes a plan may declare retryable. Permanent failures, refusals,
/// budget exhaustion, and cancellation are absent because no declaration can
/// make them retryable.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanRetryableFailure {
    Transient,
    RateLimited,
    Timeout,
}

impl ExecutablePlanRetryPolicy {
    pub fn validate(&self) -> Result<(), ExecutablePlanError> {
        if !(1..=MAX_PLAN_RETRY_ATTEMPTS).contains(&self.max_attempts) {
            return Err(invalid(
                "call.retry.maxAttempts",
                format!("must be 1..={MAX_PLAN_RETRY_ATTEMPTS}"),
            ));
        }
        if !(1..=MAX_PLAN_RETRY_MULTIPLIER).contains(&self.backoff_multiplier) {
            return Err(invalid(
                "call.retry.backoffMultiplier",
                format!("must be 1..={MAX_PLAN_RETRY_MULTIPLIER}"),
            ));
        }
        if self.max_backoff_ms > MAX_PLAN_RETRY_BACKOFF_MS
            || self.initial_backoff_ms > self.max_backoff_ms
        {
            return Err(invalid(
                "call.retry",
                format!("backoff must satisfy initialBackoffMs <= maxBackoffMs <= {MAX_PLAN_RETRY_BACKOFF_MS}"),
            ));
        }
        if let Some(classes) = &self.retryable {
            let unique = classes.iter().collect::<BTreeSet<_>>();
            if classes.is_empty() || unique.len() != classes.len() {
                return Err(invalid(
                    "call.retry.retryable",
                    "must name at least one class, each at most once",
                ));
            }
        }
        Ok(())
    }

    #[must_use]
    pub fn allows(&self, class: PlanRetryableFailure) -> bool {
        self.retryable
            .as_ref()
            .is_none_or(|classes| classes.contains(&class))
    }
}

/// Identity of one attempt of a retrying `call` occurrence.
///
/// Every attempt of a leaf that declares a retry policy crosses the effect
/// boundary under its own key, so a retry is a new materialized operation and
/// never a replay of the attempt that failed. The node occurrence key itself is
/// reserved for the leaf's final settlement.
#[must_use]
pub fn plan_attempt_invocation_key(invocation_key: &str, attempt: u32) -> String {
    canonical_input_digest(&serde_json::json!({
        "schema": "hsm.company_os.plan_node_attempt.v1",
        "invocationKey": invocation_key,
        "attempt": attempt,
    }))
}

impl ExecutablePlanCall {
    /// Materializes evaluated arguments at the existing authority/receipt seam.
    pub fn materialize_company_op(
        &self,
        evaluated_arguments: Value,
        depends_on: Vec<Uuid>,
    ) -> Result<CompanyOp, ExecutablePlanError> {
        if !evaluated_arguments.is_object() {
            return Err(invalid("call.arguments", "must evaluate to a JSON object"));
        }
        let mut operation = CompanyOp::new(
            self.op_id,
            CompanyOpKind::Execute,
            self.capability.clone(),
            self.effect,
            evaluated_arguments,
        );
        operation.depends_on = depends_on;
        operation
            .validate()
            .map_err(|error| invalid("call", error.to_string()))?;
        Ok(operation)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ExecutablePlanNode {
    Sequence {
        node_id: String,
        steps: Vec<ExecutablePlanNode>,
    },
    Let {
        node_id: String,
        binding: String,
        value: PlanExpression,
    },
    Call {
        node_id: String,
        call: ExecutablePlanCall,
    },
    WorkspaceEffect {
        node_id: String,
        effect_id: Uuid,
        operation: WorkspaceEffectOperation,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        result_binding: Option<String>,
    },
    Parallel {
        node_id: String,
        branches: Vec<ExecutablePlanNode>,
        max_concurrency: u8,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        result_binding: Option<String>,
    },
    ForEach {
        node_id: String,
        items: PlanExpression,
        binder: String,
        body: Box<ExecutablePlanNode>,
        max_items: u8,
        max_concurrency: u8,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        result_binding: Option<String>,
    },
    Suspend {
        node_id: String,
        approval_key: String,
        prompt: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        result_binding: Option<String>,
    },
    ChildPlan {
        node_id: String,
        plan_digest: String,
        inputs: PlanExpression,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        result_binding: Option<String>,
    },
}

impl ExecutablePlanNode {
    #[must_use]
    pub fn node_id(&self) -> &str {
        match self {
            Self::Sequence { node_id, .. }
            | Self::Let { node_id, .. }
            | Self::Call { node_id, .. }
            | Self::WorkspaceEffect { node_id, .. }
            | Self::Parallel { node_id, .. }
            | Self::ForEach { node_id, .. }
            | Self::Suspend { node_id, .. }
            | Self::ChildPlan { node_id, .. } => node_id,
        }
    }
}

/// The publication promise for plans containing workspace mutations.
///
/// `ExplicitlyPartial` says successful per-file publications remain visible if
/// a later leaf fails. `Journaled` requires the runtime to record and reconcile
/// the named transaction journal; it does not pretend a shell process made the
/// filesystem globally atomic.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
pub enum WorkspacePublishSemantics {
    ExplicitlyPartial,
    Journaled { journal_key: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExecutablePlanV1 {
    pub schema: String,
    pub plan_id: Uuid,
    pub company_id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<Uuid>,
    pub frozen_inputs: Value,
    pub input_digest: String,
    pub root: ExecutablePlanNode,
    pub workspace_publish: WorkspacePublishSemantics,
    pub plan_digest: String,
}

impl ExecutablePlanV1 {
    pub fn new(
        plan_id: Uuid,
        company_id: Uuid,
        task_id: Option<Uuid>,
        frozen_inputs: Value,
        root: ExecutablePlanNode,
        workspace_publish: WorkspacePublishSemantics,
    ) -> Result<Self, ExecutablePlanError> {
        Self {
            schema: EXECUTABLE_PLAN_SCHEMA_V1.into(),
            plan_id,
            company_id,
            task_id,
            frozen_inputs,
            input_digest: String::new(),
            root,
            workspace_publish,
            plan_digest: String::new(),
        }
        .seal()
    }

    pub fn seal(mut self) -> Result<Self, ExecutablePlanError> {
        self.input_digest = canonical_input_digest(&self.frozen_inputs);
        self.plan_digest = self.canonical_digest()?;
        self.validate()?;
        Ok(self)
    }

    pub fn validate(&self) -> Result<(), ExecutablePlanError> {
        if self.schema != EXECUTABLE_PLAN_SCHEMA_V1 {
            return Err(invalid(
                "schema",
                format!("expected {EXECUTABLE_PLAN_SCHEMA_V1}"),
            ));
        }
        if self.plan_id.is_nil() || self.company_id.is_nil() {
            return Err(invalid(
                "identity",
                "plan_id and company_id must be non-nil UUIDs",
            ));
        }
        if !self.frozen_inputs.is_object() {
            return Err(invalid("frozenInputs", "must be a JSON object"));
        }
        let expected_input_digest = canonical_input_digest(&self.frozen_inputs);
        if self.input_digest != expected_input_digest {
            return Err(invalid(
                "inputDigest",
                format!("expected {expected_input_digest}"),
            ));
        }
        if let WorkspacePublishSemantics::Journaled { journal_key } = &self.workspace_publish {
            validate_identifier("workspacePublish.journalKey", journal_key)?;
        }

        let mut context = PlanValidationContext::default();
        let mut bindings = BTreeSet::from(["inputs".to_owned()]);
        validate_plan_node(&self.root, &mut bindings, 0, &mut context)?;

        let expected_plan_digest = self.canonical_digest()?;
        if self.plan_digest != expected_plan_digest {
            return Err(invalid(
                "planDigest",
                format!("expected {expected_plan_digest}"),
            ));
        }
        Ok(())
    }

    pub fn canonical_digest(&self) -> Result<String, ExecutablePlanError> {
        let mut value = serde_json::to_value(self)
            .map_err(|error| ExecutablePlanError::Serialization(error.to_string()))?;
        if let Value::Object(object) = &mut value {
            object.remove("planDigest");
        }
        Ok(canonical_input_digest(&value))
    }
}

#[derive(Default)]
struct PlanValidationContext {
    node_count: usize,
    node_ids: BTreeSet<String>,
    op_ids: BTreeSet<Uuid>,
    workspace_effect_ids: BTreeSet<Uuid>,
}

fn validate_plan_node(
    node: &ExecutablePlanNode,
    bindings: &mut BTreeSet<String>,
    depth: usize,
    context: &mut PlanValidationContext,
) -> Result<(), ExecutablePlanError> {
    if depth > MAX_PLAN_DEPTH {
        return Err(invalid("root", "plan graph exceeds the depth limit"));
    }
    context.node_count += 1;
    if context.node_count > MAX_PLAN_NODES {
        return Err(invalid("root", "plan graph exceeds the node limit"));
    }
    validate_identifier("nodeId", node.node_id())?;
    if !context.node_ids.insert(node.node_id().to_owned()) {
        return Err(invalid("nodeId", "plan contains a duplicate node id"));
    }

    match node {
        ExecutablePlanNode::Sequence { steps, .. } => {
            if steps.is_empty() || steps.len() > MAX_SEQUENCE_STEPS {
                return Err(invalid(
                    "sequence.steps",
                    format!("must contain 1..={MAX_SEQUENCE_STEPS} nodes"),
                ));
            }
            for step in steps {
                validate_plan_node(step, bindings, depth + 1, context)?;
            }
        }
        ExecutablePlanNode::Let { binding, value, .. } => {
            validate_expression_in_scope(value, bindings)?;
            define_binding(bindings, binding)?;
        }
        ExecutablePlanNode::Call { call, .. } => {
            validate_call(call, bindings)?;
            if !context.op_ids.insert(call.op_id) {
                return Err(invalid("call.opId", "plan contains a duplicate op id"));
            }
            define_optional_binding(bindings, call.result_binding.as_deref())?;
        }
        ExecutablePlanNode::WorkspaceEffect {
            effect_id,
            operation,
            result_binding,
            ..
        } => {
            if effect_id.is_nil() || !context.workspace_effect_ids.insert(*effect_id) {
                return Err(invalid(
                    "workspaceEffect.effectId",
                    "must be a unique non-nil UUID",
                ));
            }
            operation
                .validate()
                .map_err(|error| invalid("workspaceEffect.operation", error))?;
            define_optional_binding(bindings, result_binding.as_deref())?;
        }
        ExecutablePlanNode::Parallel {
            branches,
            max_concurrency,
            result_binding,
            ..
        } => {
            validate_parallel_bounds(branches.len(), *max_concurrency, "parallel")?;
            for branch in branches {
                let mut branch_bindings = bindings.clone();
                validate_plan_node(branch, &mut branch_bindings, depth + 1, context)?;
            }
            define_optional_binding(bindings, result_binding.as_deref())?;
        }
        ExecutablePlanNode::ForEach {
            items,
            binder,
            body,
            max_items,
            max_concurrency,
            result_binding,
            ..
        } => {
            validate_expression_in_scope(items, bindings)?;
            validate_bound("forEach.maxItems", *max_items)?;
            if *max_concurrency == 0 || *max_concurrency > *max_items {
                return Err(invalid("forEach.maxConcurrency", "must be 1..=maxItems"));
            }
            validate_identifier("forEach.binder", binder)?;
            let mut body_bindings = BTreeSet::from([binder.clone()]);
            validate_plan_node(body, &mut body_bindings, depth + 1, context)?;
            define_optional_binding(bindings, result_binding.as_deref())?;
        }
        ExecutablePlanNode::Suspend {
            approval_key,
            prompt,
            result_binding,
            ..
        } => {
            validate_identifier("suspend.approvalKey", approval_key)?;
            if prompt.trim().is_empty()
                || prompt.len() > 4_096
                || prompt.chars().any(char::is_control)
            {
                return Err(invalid(
                    "suspend.prompt",
                    "must be 1..=4096 non-control characters",
                ));
            }
            define_optional_binding(bindings, result_binding.as_deref())?;
        }
        ExecutablePlanNode::ChildPlan {
            plan_digest,
            inputs,
            result_binding,
            ..
        } => {
            validate_sha256_digest("childPlan.planDigest", plan_digest)?;
            validate_expression_in_scope(inputs, bindings)?;
            define_optional_binding(bindings, result_binding.as_deref())?;
        }
    }
    Ok(())
}

fn validate_call(
    call: &ExecutablePlanCall,
    bindings: &BTreeSet<String>,
) -> Result<(), ExecutablePlanError> {
    if call.op_id.is_nil() {
        return Err(invalid("call.opId", "must be a non-nil UUID"));
    }
    if capability_is_shell(&call.capability) {
        return Err(invalid(
            "call.capability",
            "shell, bash, and terminal capabilities are not part of the executable-plan IR",
        ));
    }
    if call.effect == EffectClass::WorkspaceMutation {
        return Err(invalid(
            "call.effect",
            "workspace mutations must use a typed workspace_effect node",
        ));
    }
    validate_expression_in_scope(&call.arguments, bindings)?;
    if let Some(retry) = &call.retry {
        retry.validate()?;
    }
    call.materialize_company_op(Value::Object(Map::new()), Vec::new())?;
    Ok(())
}

fn capability_is_shell(capability: &str) -> bool {
    capability
        .split(|character: char| !character.is_ascii_alphanumeric())
        .any(|part| {
            matches!(
                part.to_ascii_lowercase().as_str(),
                "bash" | "sh" | "shell" | "terminal"
            )
        })
}

fn validate_parallel_bounds(
    branch_count: usize,
    max_concurrency: u8,
    field: &str,
) -> Result<(), ExecutablePlanError> {
    if branch_count == 0 || branch_count > usize::from(MAX_PLAN_COLLECTION_ITEMS) {
        return Err(invalid(
            format!("{field}.branches"),
            format!("must contain 1..={MAX_PLAN_COLLECTION_ITEMS} branches"),
        ));
    }
    if max_concurrency == 0 || usize::from(max_concurrency) > branch_count {
        return Err(invalid(
            format!("{field}.maxConcurrency"),
            "must be 1..=the branch count",
        ));
    }
    Ok(())
}

fn define_optional_binding(
    bindings: &mut BTreeSet<String>,
    binding: Option<&str>,
) -> Result<(), ExecutablePlanError> {
    if let Some(binding) = binding {
        define_binding(bindings, binding)?;
    }
    Ok(())
}

fn define_binding(
    bindings: &mut BTreeSet<String>,
    binding: &str,
) -> Result<(), ExecutablePlanError> {
    validate_identifier("binding", binding)?;
    if !bindings.insert(binding.to_owned()) {
        return Err(invalid(
            "binding",
            format!("binding {binding:?} is already defined in this scope"),
        ));
    }
    Ok(())
}

fn validate_expression_in_scope(
    expression: &PlanExpression,
    bindings: &BTreeSet<String>,
) -> Result<(), ExecutablePlanError> {
    expression.validate_with_bindings(bindings.iter().map(String::as_str))
}

fn validate_expression(
    expression: &PlanExpression,
    bindings: &BTreeSet<String>,
    depth: usize,
    node_count: &mut usize,
) -> Result<(), ExecutablePlanError> {
    if depth > usize::from(PlanEvaluationLimits::default().max_depth) {
        return Err(invalid("expression", "exceeds the static depth limit"));
    }
    *node_count += 1;
    if *node_count > MAX_EXPRESSION_NODES {
        return Err(invalid("expression", "exceeds the static node limit"));
    }

    let mut validate_child =
        |child: &PlanExpression| validate_expression(child, bindings, depth + 1, node_count);
    match expression {
        PlanExpression::Literal { value } => validate_literal(value, depth)?,
        PlanExpression::Ref { name } => {
            validate_identifier("expression.ref", name)?;
            if !bindings.contains(name) {
                return Err(invalid(
                    "expression.ref",
                    format!("binding {name:?} is not available in this scope"),
                ));
            }
        }
        PlanExpression::Get { value, key } => {
            validate_object_key("expression.get.key", key)?;
            validate_child(value)?;
        }
        PlanExpression::Eq { left, right } => {
            validate_child(left)?;
            validate_child(right)?;
        }
        PlanExpression::And { operands } | PlanExpression::Or { operands } => {
            if operands.is_empty() || operands.len() > usize::from(MAX_PLAN_COLLECTION_ITEMS) {
                return Err(invalid(
                    "expression.operands",
                    format!("must contain 1..={MAX_PLAN_COLLECTION_ITEMS} expressions"),
                ));
            }
            for operand in operands {
                validate_child(operand)?;
            }
        }
        PlanExpression::Not { value } => validate_child(value)?,
        PlanExpression::Array { items } => {
            if items.len() > usize::from(MAX_PLAN_COLLECTION_ITEMS) {
                return Err(invalid(
                    "expression.array.items",
                    format!("must contain at most {MAX_PLAN_COLLECTION_ITEMS} expressions"),
                ));
            }
            for item in items {
                validate_child(item)?;
            }
        }
        PlanExpression::Object { fields } => {
            if fields.len() > usize::from(MAX_PLAN_COLLECTION_ITEMS) {
                return Err(invalid(
                    "expression.object.fields",
                    format!("must contain at most {MAX_PLAN_COLLECTION_ITEMS} fields"),
                ));
            }
            for (key, child) in fields {
                validate_object_key("expression.object.key", key)?;
                validate_child(child)?;
            }
        }
        PlanExpression::Filter {
            collection,
            binder,
            predicate,
            max_items,
        } => {
            validate_child(collection)?;
            validate_bound("expression.filter.maxItems", *max_items)?;
            validate_identifier("expression.filter.binder", binder)?;
            let body_bindings = BTreeSet::from([binder.clone()]);
            validate_expression(predicate, &body_bindings, depth + 1, node_count)?;
        }
        PlanExpression::Map {
            collection,
            binder,
            body,
            max_items,
        } => {
            validate_child(collection)?;
            validate_bound("expression.map.maxItems", *max_items)?;
            validate_identifier("expression.map.binder", binder)?;
            let body_bindings = BTreeSet::from([binder.clone()]);
            validate_expression(body, &body_bindings, depth + 1, node_count)?;
        }
        PlanExpression::Take {
            collection,
            max_items,
        } => {
            validate_child(collection)?;
            validate_bound("expression.take.maxItems", *max_items)?;
        }
    }
    Ok(())
}

fn validate_literal(value: &Value, depth: usize) -> Result<(), ExecutablePlanError> {
    if depth > usize::from(PlanEvaluationLimits::default().max_depth) {
        return Err(invalid(
            "expression.literal",
            "exceeds the static depth limit",
        ));
    }
    match value {
        Value::Array(items) => {
            if items.len() > usize::from(MAX_PLAN_COLLECTION_ITEMS) {
                return Err(invalid(
                    "expression.literal",
                    format!("arrays may contain at most {MAX_PLAN_COLLECTION_ITEMS} items"),
                ));
            }
            for item in items {
                validate_literal(item, depth + 1)?;
            }
        }
        Value::Object(fields) => {
            if fields.len() > usize::from(MAX_PLAN_COLLECTION_ITEMS) {
                return Err(invalid(
                    "expression.literal",
                    format!("objects may contain at most {MAX_PLAN_COLLECTION_ITEMS} fields"),
                ));
            }
            for (key, child) in fields {
                validate_object_key("expression.literal.key", key)?;
                validate_literal(child, depth + 1)?;
            }
        }
        _ => {}
    }
    Ok(())
}

fn validate_bound(field: &str, max_items: u8) -> Result<(), ExecutablePlanError> {
    if !(1..=MAX_PLAN_COLLECTION_ITEMS).contains(&max_items) {
        return Err(invalid(
            field,
            format!("must be 1..={MAX_PLAN_COLLECTION_ITEMS}"),
        ));
    }
    Ok(())
}

pub(super) fn validate_identifier(field: &str, value: &str) -> Result<(), ExecutablePlanError> {
    if value.trim().is_empty()
        || value.len() > MAX_IDENTIFIER_BYTES
        || value.chars().any(char::is_control)
        || !value.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-' | b':' | b'/')
        })
    {
        return Err(invalid(field, "must be a bounded portable identifier"));
    }
    Ok(())
}

fn validate_object_key(field: &str, value: &str) -> Result<(), ExecutablePlanError> {
    if value.is_empty() || value.len() > MAX_IDENTIFIER_BYTES || value.chars().any(char::is_control)
    {
        return Err(invalid(field, "must be 1..=256 non-control characters"));
    }
    Ok(())
}

pub(super) fn validate_sha256_digest(field: &str, value: &str) -> Result<(), ExecutablePlanError> {
    let valid = value.strip_prefix("sha256:").is_some_and(|hex| {
        hex.len() == 64
            && hex
                .bytes()
                .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
    });
    if !valid {
        return Err(invalid(
            field,
            "must be a sha256:<64 hex characters> digest",
        ));
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExecutablePlanError {
    InvalidField { field: String, reason: String },
    Evaluation { code: String, reason: String },
    Serialization(String),
}

impl std::fmt::Display for ExecutablePlanError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidField { field, reason } => write!(formatter, "{field}: {reason}"),
            Self::Evaluation { code, reason } => write!(formatter, "{code}: {reason}"),
            Self::Serialization(reason) => write!(formatter, "serialization: {reason}"),
        }
    }
}

impl std::error::Error for ExecutablePlanError {}

fn invalid(field: impl Into<String>, reason: impl Into<String>) -> ExecutablePlanError {
    ExecutablePlanError::InvalidField {
        field: field.into(),
        reason: reason.into(),
    }
}

fn evaluation(code: impl Into<String>, reason: impl Into<String>) -> ExecutablePlanError {
    ExecutablePlanError::Evaluation {
        code: code.into(),
        reason: reason.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn get(value: PlanExpression, key: &str) -> PlanExpression {
        PlanExpression::Get {
            value: Box::new(value),
            key: key.into(),
        }
    }

    fn reference(name: &str) -> PlanExpression {
        PlanExpression::Ref { name: name.into() }
    }

    #[test]
    fn evaluator_runs_the_closed_collection_isa_with_deterministic_prefix_bounds() {
        let issues = get(reference("inputs"), "issues");
        let stale = PlanExpression::Filter {
            collection: Box::new(issues),
            binder: "issue".into(),
            predicate: Box::new(get(reference("issue"), "stale")),
            max_items: 2,
        };
        let expression = PlanExpression::Map {
            collection: Box::new(stale),
            binder: "issue".into(),
            body: Box::new(get(reference("issue"), "id")),
            max_items: 2,
        };
        let bindings = BTreeMap::from([(
            "inputs".into(),
            json!({
                "issues": [
                    {"id": 1, "stale": true},
                    {"id": 2, "stale": false},
                    {"id": 3, "stale": true}
                ]
            }),
        )]);

        let value =
            evaluate_plan_expression(&expression, &bindings, PlanEvaluationLimits::default())
                .unwrap();
        assert_eq!(value, json!([1]));
    }

    #[test]
    fn collection_bodies_cannot_capture_outer_bindings() {
        let expression = PlanExpression::Map {
            collection: Box::new(PlanExpression::Array {
                items: vec![PlanExpression::Literal { value: json!(1) }],
            }),
            binder: "item".into(),
            body: Box::new(reference("outer")),
            max_items: 1,
        };
        let bindings = BTreeMap::from([("outer".into(), json!("captured"))]);

        let error =
            evaluate_plan_expression(&expression, &bindings, PlanEvaluationLimits::default())
                .unwrap_err();
        assert!(error.to_string().contains("not available"));
    }

    #[test]
    fn generic_calls_reject_shell_and_workspace_mutation_capabilities() {
        for (capability, effect) in [
            ("tools.bash", EffectClass::LocalArtifact),
            ("company.files.write", EffectClass::WorkspaceMutation),
        ] {
            let call = ExecutablePlanCall {
                op_id: Uuid::new_v4(),
                capability: capability.into(),
                effect,
                arguments: PlanExpression::Object {
                    fields: BTreeMap::new(),
                },
                result_binding: None,
                retry: None,
            };
            let error = validate_call(&call, &BTreeSet::from(["inputs".into()])).unwrap_err();
            assert!(
                error.to_string().contains("not part")
                    || error.to_string().contains("workspace_effect")
            );
        }
    }

    #[test]
    fn sealed_plan_is_hashable_and_call_materializes_as_a_company_op() {
        let call = ExecutablePlanCall {
            op_id: Uuid::new_v4(),
            capability: "github.issue.close".into(),
            effect: EffectClass::ExternalMutation,
            arguments: PlanExpression::Object {
                fields: BTreeMap::from([("issueId".into(), get(reference("inputs"), "issueId"))]),
            },
            result_binding: Some("closed_issue".into()),
            retry: None,
        };
        let plan = ExecutablePlanV1::new(
            Uuid::new_v4(),
            Uuid::new_v4(),
            Some(Uuid::new_v4()),
            json!({"issueId": 42}),
            ExecutablePlanNode::Call {
                node_id: "close-issue".into(),
                call: call.clone(),
            },
            WorkspacePublishSemantics::ExplicitlyPartial,
        )
        .unwrap();

        plan.validate().unwrap();
        let operation = call
            .materialize_company_op(json!({"issueId": 42}), Vec::new())
            .unwrap();
        assert_eq!(operation.capability, "github.issue.close");
        assert_eq!(operation.effect, EffectClass::ExternalMutation);
        assert_eq!(operation.kind, CompanyOpKind::Execute);
    }

    #[test]
    fn foreach_body_sees_only_its_explicit_binder() {
        let plan = ExecutablePlanV1::new(
            Uuid::new_v4(),
            Uuid::new_v4(),
            None,
            json!({"issues": [{"id": 1}]}),
            ExecutablePlanNode::ForEach {
                node_id: "each-issue".into(),
                items: get(reference("inputs"), "issues"),
                binder: "issue".into(),
                body: Box::new(ExecutablePlanNode::Let {
                    node_id: "capture-attempt".into(),
                    binding: "copy".into(),
                    value: reference("inputs"),
                }),
                max_items: 10,
                max_concurrency: 2,
                result_binding: None,
            },
            WorkspacePublishSemantics::ExplicitlyPartial,
        )
        .unwrap_err();

        assert!(plan.to_string().contains("not available"));
    }
}
