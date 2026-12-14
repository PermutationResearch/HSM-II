use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const WORKFLOW_DEFINITION_SCHEMA_V2: &str = "hsm.company_os.workflow_definition.v2";

const MAX_SOURCE_BYTES: usize = 256 * 1024;
const MAX_DEPTH: usize = 32;
const MAX_NODES: usize = 1_024;
const MAX_TAGS: usize = 1_024;
const MAX_ID_LENGTH: usize = 128;
const MAX_STRING_LENGTH: usize = 4_096;
const MAX_PARALLEL_CONCURRENCY: u32 = 64;
const MAX_LOOP_ITERATIONS: u32 = 10_000;

// Keep fields of the definition, budgets and execution policy sorted by
// their serialized camelCase keys. Input and output maps are BTreeMaps.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowDefinition {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    budgets: Option<WorkflowBudgets>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    capabilities: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    dri_policy: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    inputs: BTreeMap<String, String>,
    name: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    outputs: BTreeMap<String, String>,
    root: WorkflowNode,
    schema: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    tags: Vec<String>,
    version: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkflowBudgets {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    max_duration_seconds: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    max_parallelism: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    max_spend_micros: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    max_tokens: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NodeExecutionPolicy {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    adapter_classes: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    capabilities: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    context_budget_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    egress: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    fallback: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    handbook_knowledge: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    output: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    profile: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sandbox: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    token_budget: Option<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    tools: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    when: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkflowNode {
    Sequence(SequenceNode),
    Task(TaskNode),
    Parallel(ParallelNode),
    Loop(LoopNode),
    Approval(ApprovalNode),
    Review(ReviewNode),
    Wait(WaitNode),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SequenceNode {
    id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    label: Option<String>,
    children: Vec<WorkflowNode>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskNode {
    id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    label: Option<String>,
    #[serde(default, skip_serializing_if = "NodeExecutionPolicy::is_empty")]
    execution_policy: NodeExecutionPolicy,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ParallelNode {
    id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    label: Option<String>,
    max_concurrency: u32,
    children: Vec<WorkflowNode>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LoopNode {
    id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    label: Option<String>,
    max_iterations: u32,
    until: PredicateLiteral,
    children: Vec<WorkflowNode>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalNode {
    id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    label: Option<String>,
    authority: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    when: Option<PredicateLiteral>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewNode {
    id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    label: Option<String>,
    independent: bool,
    #[serde(default, skip_serializing_if = "NodeExecutionPolicy::is_empty")]
    execution_policy: NodeExecutionPolicy,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WaitNode {
    id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    label: Option<String>,
    predicate: PredicateLiteral,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct PredicateLiteral(String);

impl WorkflowDefinition {
    pub fn schema(&self) -> &str {
        &self.schema
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn version(&self) -> u32 {
        self.version
    }

    pub fn description(&self) -> Option<&str> {
        self.description.as_deref()
    }

    pub fn tags(&self) -> &[String] {
        &self.tags
    }

    pub fn inputs(&self) -> &BTreeMap<String, String> {
        &self.inputs
    }

    pub fn outputs(&self) -> &BTreeMap<String, String> {
        &self.outputs
    }

    pub fn dri_policy(&self) -> Option<&str> {
        self.dri_policy.as_deref()
    }

    pub fn capabilities(&self) -> &[String] {
        &self.capabilities
    }

    pub fn budgets(&self) -> Option<&WorkflowBudgets> {
        self.budgets.as_ref()
    }

    pub fn root(&self) -> &WorkflowNode {
        &self.root
    }
}

// Workflow hashes cover the exact JSON bytes. Serde's internally tagged
// derive emits "kind" first, but canonical order puts it between
// "independent" and "label". Emit fields in wire-key order at every depth.
impl Serialize for WorkflowNode {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;

        let mut node = serializer.serialize_map(None)?;
        match self {
            Self::Approval(approval) => node.serialize_entry("authority", &approval.authority)?,
            Self::Sequence(sequence) => node.serialize_entry("children", &sequence.children)?,
            Self::Parallel(parallel) => node.serialize_entry("children", &parallel.children)?,
            Self::Loop(repetition) => node.serialize_entry("children", &repetition.children)?,
            Self::Task(task) if !task.execution_policy.is_empty() => {
                node.serialize_entry("executionPolicy", &task.execution_policy)?;
            }
            Self::Review(review) if !review.execution_policy.is_empty() => {
                node.serialize_entry("executionPolicy", &review.execution_policy)?;
            }
            Self::Task(_) | Self::Review(_) | Self::Wait(_) => {}
        }
        node.serialize_entry("id", self.id())?;
        if let Self::Review(review) = self {
            node.serialize_entry("independent", &review.independent)?;
        }
        node.serialize_entry("kind", &self.kind())?;
        if let Some(label) = self.label() {
            node.serialize_entry("label", label)?;
        }
        match self {
            Self::Parallel(parallel) => {
                node.serialize_entry("maxConcurrency", &parallel.max_concurrency)?;
            }
            Self::Loop(repetition) => {
                node.serialize_entry("maxIterations", &repetition.max_iterations)?;
                node.serialize_entry("until", &repetition.until)?;
            }
            Self::Wait(wait) => node.serialize_entry("predicate", &wait.predicate)?,
            Self::Approval(ApprovalNode {
                when: Some(when), ..
            }) => {
                node.serialize_entry("when", when)?;
            }
            Self::Approval(_) | Self::Task(_) | Self::Review(_) | Self::Sequence(_) => {}
        }
        node.end()
    }
}

impl WorkflowNode {
    pub fn kind(&self) -> WorkflowNodeKind {
        match self {
            Self::Sequence(_) => WorkflowNodeKind::Sequence,
            Self::Task(_) => WorkflowNodeKind::Task,
            Self::Parallel(_) => WorkflowNodeKind::Parallel,
            Self::Loop(_) => WorkflowNodeKind::Loop,
            Self::Approval(_) => WorkflowNodeKind::Approval,
            Self::Review(_) => WorkflowNodeKind::Review,
            Self::Wait(_) => WorkflowNodeKind::Wait,
        }
    }

    pub fn id(&self) -> &str {
        match self {
            Self::Sequence(node) => node.id(),
            Self::Task(node) => node.id(),
            Self::Parallel(node) => node.id(),
            Self::Loop(node) => node.id(),
            Self::Approval(node) => node.id(),
            Self::Review(node) => node.id(),
            Self::Wait(node) => node.id(),
        }
    }

    pub fn label(&self) -> Option<&str> {
        match self {
            Self::Sequence(node) => node.label(),
            Self::Task(node) => node.label(),
            Self::Parallel(node) => node.label(),
            Self::Loop(node) => node.label(),
            Self::Approval(node) => node.label(),
            Self::Review(node) => node.label(),
            Self::Wait(node) => node.label(),
        }
    }

    pub fn children(&self) -> WorkflowChildren<'_> {
        match self {
            Self::Sequence(node) => WorkflowChildren::Many(node.children()),
            Self::Parallel(node) => WorkflowChildren::Many(node.children()),
            Self::Loop(node) => WorkflowChildren::Many(node.children()),
            _ => WorkflowChildren::None,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub enum WorkflowChildren<'a> {
    None,
    One(&'a WorkflowNode),
    Many(&'a [WorkflowNode]),
}

macro_rules! identity_getters {
    ($type:ty) => {
        impl $type {
            pub fn id(&self) -> &str {
                &self.id
            }

            pub fn label(&self) -> Option<&str> {
                self.label.as_deref()
            }
        }
    };
}

identity_getters!(SequenceNode);
identity_getters!(TaskNode);
identity_getters!(ParallelNode);
identity_getters!(LoopNode);
identity_getters!(ApprovalNode);
identity_getters!(ReviewNode);
identity_getters!(WaitNode);

impl SequenceNode {
    pub fn children(&self) -> &[WorkflowNode] {
        &self.children
    }
}

impl ParallelNode {
    pub fn max_concurrency(&self) -> u32 {
        self.max_concurrency
    }

    pub fn children(&self) -> &[WorkflowNode] {
        &self.children
    }
}

impl LoopNode {
    pub fn max_iterations(&self) -> u32 {
        self.max_iterations
    }

    pub fn until(&self) -> &PredicateLiteral {
        &self.until
    }

    pub fn children(&self) -> &[WorkflowNode] {
        &self.children
    }
}

impl TaskNode {
    pub fn execution_policy(&self) -> &NodeExecutionPolicy {
        &self.execution_policy
    }
}

impl ApprovalNode {
    pub fn authority(&self) -> &str {
        &self.authority
    }

    pub fn when(&self) -> Option<&PredicateLiteral> {
        self.when.as_ref()
    }
}

impl ReviewNode {
    pub fn independent(&self) -> bool {
        self.independent
    }

    pub fn execution_policy(&self) -> &NodeExecutionPolicy {
        &self.execution_policy
    }
}

impl WaitNode {
    pub fn predicate(&self) -> &PredicateLiteral {
        &self.predicate
    }
}

impl PredicateLiteral {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompiledWorkflow {
    definition: WorkflowDefinition,
    canonical_json: String,
    content_hash: String,
}

impl CompiledWorkflow {
    pub fn definition(&self) -> &WorkflowDefinition {
        &self.definition
    }

    pub fn canonical_json(&self) -> &str {
        &self.canonical_json
    }

    pub fn content_hash(&self) -> &str {
        &self.content_hash
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WorkflowNodeKind {
    Sequence,
    Task,
    Parallel,
    Loop,
    Approval,
    Review,
    Wait,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkflowTreePreview {
    id: String,
    kind: WorkflowNodeKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    label: Option<String>,
    children: Vec<WorkflowTreePreview>,
}

impl WorkflowTreePreview {
    pub fn from_definition(definition: &WorkflowDefinition) -> Self {
        Self::from_node(&definition.root)
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn kind(&self) -> WorkflowNodeKind {
        self.kind
    }

    pub fn label(&self) -> Option<&str> {
        self.label.as_deref()
    }

    pub fn children(&self) -> &[WorkflowTreePreview] {
        &self.children
    }

    fn from_node(node: &WorkflowNode) -> Self {
        let (id, kind, label, children): (&str, WorkflowNodeKind, Option<&String>, Vec<_>) =
            match node {
                WorkflowNode::Sequence(node) => (
                    &node.id,
                    WorkflowNodeKind::Sequence,
                    node.label.as_ref(),
                    node.children.iter().map(Self::from_node).collect(),
                ),
                WorkflowNode::Task(node) => (
                    &node.id,
                    WorkflowNodeKind::Task,
                    node.label.as_ref(),
                    Vec::new(),
                ),
                WorkflowNode::Parallel(node) => (
                    &node.id,
                    WorkflowNodeKind::Parallel,
                    node.label.as_ref(),
                    node.children.iter().map(Self::from_node).collect(),
                ),
                WorkflowNode::Loop(node) => (
                    &node.id,
                    WorkflowNodeKind::Loop,
                    node.label.as_ref(),
                    node.children.iter().map(Self::from_node).collect(),
                ),
                WorkflowNode::Approval(node) => (
                    &node.id,
                    WorkflowNodeKind::Approval,
                    node.label.as_ref(),
                    Vec::new(),
                ),
                WorkflowNode::Review(node) => (
                    &node.id,
                    WorkflowNodeKind::Review,
                    node.label.as_ref(),
                    Vec::new(),
                ),
                WorkflowNode::Wait(node) => (
                    &node.id,
                    WorkflowNodeKind::Wait,
                    node.label.as_ref(),
                    Vec::new(),
                ),
            };
        Self {
            id: id.to_owned(),
            kind,
            label: label.cloned(),
            children,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SourceSpan {
    pub line: usize,
    pub column: usize,
    pub end_line: usize,
    pub end_column: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkflowDiagnostic {
    pub code: &'static str,
    pub message: String,
    pub span: SourceSpan,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RawWorkflowDefinition {
    schema: String,
    name: String,
    version: u32,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    inputs: BTreeMap<String, String>,
    #[serde(default)]
    outputs: BTreeMap<String, String>,
    #[serde(default)]
    dri_policy: Option<String>,
    #[serde(default)]
    capabilities: Vec<String>,
    #[serde(default)]
    budgets: Option<WorkflowBudgets>,
    root: RawWorkflowNode,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
enum RawWorkflowNode {
    Sequence(RawSequenceNode),
    Task(RawTaskNode),
    Parallel(RawParallelNode),
    Loop(RawLoopNode),
    Approval(RawApprovalNode),
    Review(RawReviewNode),
    Wait(RawWaitNode),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RawSequenceNode {
    id: String,
    #[serde(default)]
    label: Option<String>,
    children: Vec<RawWorkflowNode>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RawTaskNode {
    id: String,
    #[serde(default)]
    label: Option<String>,
    #[serde(default)]
    execution_policy: NodeExecutionPolicy,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RawParallelNode {
    id: String,
    #[serde(default)]
    label: Option<String>,
    max_concurrency: u32,
    children: Vec<RawWorkflowNode>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RawLoopNode {
    id: String,
    #[serde(default)]
    label: Option<String>,
    max_iterations: u32,
    until: String,
    children: Vec<RawWorkflowNode>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RawApprovalNode {
    id: String,
    #[serde(default)]
    label: Option<String>,
    authority: String,
    #[serde(default)]
    when: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RawReviewNode {
    id: String,
    #[serde(default)]
    label: Option<String>,
    independent: bool,
    #[serde(default)]
    execution_policy: NodeExecutionPolicy,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RawWaitNode {
    id: String,
    #[serde(default)]
    label: Option<String>,
    predicate: String,
}

impl<'de> Deserialize<'de> for WorkflowDefinition {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        use serde::de::Error as _;

        let raw = RawWorkflowDefinition::deserialize(deserializer)?;
        Self::try_from(raw).map_err(D::Error::custom)
    }
}

impl TryFrom<RawWorkflowDefinition> for WorkflowDefinition {
    type Error = String;

    fn try_from(raw: RawWorkflowDefinition) -> Result<Self, Self::Error> {
        if raw.schema != WORKFLOW_DEFINITION_SCHEMA_V2 {
            return Err(format!(
                "schema must equal `{WORKFLOW_DEFINITION_SCHEMA_V2}`"
            ));
        }
        validate_ir_string(&raw.name, "name", MAX_STRING_LENGTH)?;
        if raw.version == 0 {
            return Err("version must be a positive integer".to_owned());
        }
        if let Some(description) = &raw.description {
            validate_ir_string(description, "description", MAX_STRING_LENGTH)?;
        }
        if raw.tags.len() > MAX_TAGS {
            return Err(format!("tags exceed maximum count {MAX_TAGS}"));
        }
        validate_ir_list(&raw.tags, "tags")?;
        validate_ir_map(&raw.inputs, "inputs")?;
        validate_ir_map(&raw.outputs, "outputs")?;
        if let Some(dri_policy) = &raw.dri_policy {
            validate_ir_string(dri_policy, "driPolicy", MAX_STRING_LENGTH)?;
        }
        validate_ir_list(&raw.capabilities, "capabilities")?;
        if let Some(budgets) = &raw.budgets {
            validate_budgets(budgets)?;
        }

        let mut state = DefinitionValidation::default();
        let root = validate_raw_node(raw.root, 1, &mut state)?;
        Ok(Self {
            schema: raw.schema,
            name: raw.name,
            version: raw.version,
            description: raw.description,
            tags: raw.tags,
            inputs: raw.inputs,
            outputs: raw.outputs,
            dri_policy: raw.dri_policy,
            capabilities: raw.capabilities,
            budgets: raw.budgets,
            root,
        })
    }
}

#[derive(Default)]
struct DefinitionValidation {
    ids: BTreeSet<String>,
    node_count: usize,
}

impl DefinitionValidation {
    fn identity(
        &mut self,
        id: String,
        label: Option<String>,
    ) -> Result<(String, Option<String>), String> {
        validate_ir_string(&id, "node id", MAX_ID_LENGTH)?;
        if !self.ids.insert(id.clone()) {
            return Err(format!("duplicate workflow node id `{id}`"));
        }
        if let Some(label) = &label {
            validate_ir_string(label, "node label", MAX_STRING_LENGTH)?;
        }
        Ok((id, label))
    }
}

fn validate_raw_node(
    raw: RawWorkflowNode,
    depth: usize,
    state: &mut DefinitionValidation,
) -> Result<WorkflowNode, String> {
    if depth > MAX_DEPTH {
        return Err(format!("workflow exceeds maximum depth {MAX_DEPTH}"));
    }
    state.node_count += 1;
    if state.node_count > MAX_NODES {
        return Err(format!("workflow exceeds maximum node count {MAX_NODES}"));
    }

    match raw {
        RawWorkflowNode::Sequence(raw) => {
            let (id, label) = state.identity(raw.id, raw.label)?;
            if raw.children.is_empty() {
                return Err("Sequence requires at least one child".to_owned());
            }
            let children = raw
                .children
                .into_iter()
                .map(|child| validate_raw_node(child, depth + 1, state))
                .collect::<Result<_, _>>()?;
            Ok(WorkflowNode::Sequence(SequenceNode {
                id,
                label,
                children,
            }))
        }
        RawWorkflowNode::Task(raw) => {
            let (id, label) = state.identity(raw.id, raw.label)?;
            validate_execution_policy(&raw.execution_policy)?;
            Ok(WorkflowNode::Task(TaskNode {
                id,
                label,
                execution_policy: raw.execution_policy,
            }))
        }
        RawWorkflowNode::Parallel(raw) => {
            let (id, label) = state.identity(raw.id, raw.label)?;
            if !(1..=MAX_PARALLEL_CONCURRENCY).contains(&raw.max_concurrency) {
                return Err(format!(
                    "Parallel maxConcurrency must be between 1 and {MAX_PARALLEL_CONCURRENCY}"
                ));
            }
            if raw.children.is_empty() {
                return Err("Parallel requires at least one child".to_owned());
            }
            let children = raw
                .children
                .into_iter()
                .map(|child| validate_raw_node(child, depth + 1, state))
                .collect::<Result<_, _>>()?;
            Ok(WorkflowNode::Parallel(ParallelNode {
                id,
                label,
                max_concurrency: raw.max_concurrency,
                children,
            }))
        }
        RawWorkflowNode::Loop(raw) => {
            let (id, label) = state.identity(raw.id, raw.label)?;
            if !(1..=MAX_LOOP_ITERATIONS).contains(&raw.max_iterations) {
                return Err(format!(
                    "Loop maxIterations must be between 1 and {MAX_LOOP_ITERATIONS}"
                ));
            }
            validate_ir_string(&raw.until, "Loop until", MAX_STRING_LENGTH)?;
            if raw.children.is_empty() {
                return Err("Loop requires at least one child".to_owned());
            }
            let children = raw
                .children
                .into_iter()
                .map(|child| validate_raw_node(child, depth + 1, state))
                .collect::<Result<_, _>>()?;
            Ok(WorkflowNode::Loop(LoopNode {
                id,
                label,
                max_iterations: raw.max_iterations,
                until: PredicateLiteral(raw.until),
                children,
            }))
        }
        RawWorkflowNode::Approval(raw) => {
            let (id, label) = state.identity(raw.id, raw.label)?;
            validate_ir_string(&raw.authority, "Approval authority", MAX_STRING_LENGTH)?;
            if let Some(when) = &raw.when {
                validate_ir_string(when, "Approval when", MAX_STRING_LENGTH)?;
            }
            Ok(WorkflowNode::Approval(ApprovalNode {
                id,
                label,
                authority: raw.authority,
                when: raw.when.map(PredicateLiteral),
            }))
        }
        RawWorkflowNode::Review(raw) => {
            let (id, label) = state.identity(raw.id, raw.label)?;
            if !raw.independent {
                return Err("Review independent must be true".to_owned());
            }
            validate_execution_policy(&raw.execution_policy)?;
            Ok(WorkflowNode::Review(ReviewNode {
                id,
                label,
                independent: true,
                execution_policy: raw.execution_policy,
            }))
        }
        RawWorkflowNode::Wait(raw) => {
            let (id, label) = state.identity(raw.id, raw.label)?;
            validate_ir_string(&raw.predicate, "Wait predicate", MAX_STRING_LENGTH)?;
            Ok(WorkflowNode::Wait(WaitNode {
                id,
                label,
                predicate: PredicateLiteral(raw.predicate),
            }))
        }
    }
}

fn validate_ir_map(map: &BTreeMap<String, String>, field: &str) -> Result<(), String> {
    for (key, value) in map {
        validate_ir_string(key, &format!("{field} key"), MAX_STRING_LENGTH)?;
        if key.trim() != key || key.contains(':') {
            return Err(format!(
                "{field} keys may not have surrounding whitespace or contain colons"
            ));
        }
        validate_ir_string(value, &format!("{field} value"), MAX_STRING_LENGTH)?;
    }
    Ok(())
}

fn validate_ir_list(values: &[String], field: &str) -> Result<(), String> {
    if values.len() > MAX_TAGS {
        return Err(format!("{field} exceeds maximum count {MAX_TAGS}"));
    }
    for value in values {
        validate_ir_string(value, field, MAX_STRING_LENGTH)?;
        if value.trim() != value || value.contains(',') {
            return Err(format!(
                "{field} entries may not have surrounding whitespace or contain commas"
            ));
        }
    }
    Ok(())
}

fn validate_positive(value: Option<u64>, field: &str) -> Result<(), String> {
    if value == Some(0) {
        Err(format!("{field} must be a positive integer"))
    } else {
        Ok(())
    }
}

fn validate_budgets(value: &WorkflowBudgets) -> Result<(), String> {
    validate_positive(value.max_tokens, "maxTokens")?;
    validate_positive(value.max_spend_micros, "maxSpendMicros")?;
    validate_positive(value.max_duration_seconds, "maxDurationSeconds")?;
    if value.max_parallelism == Some(0) || value.max_parallelism.is_some_and(|v| v > 64) {
        return Err("maxParallelism must be between 1 and 64".to_owned());
    }
    Ok(())
}

fn validate_execution_policy(value: &NodeExecutionPolicy) -> Result<(), String> {
    for (field, item) in [
        ("profile", &value.profile),
        ("output", &value.output),
        ("when", &value.when),
        ("sandbox", &value.sandbox),
        ("egress", &value.egress),
        ("fallback", &value.fallback),
        ("handbookKnowledge", &value.handbook_knowledge),
    ] {
        if let Some(item) = item {
            validate_ir_string(item, field, MAX_STRING_LENGTH)?;
        }
    }
    if value
        .handbook_knowledge
        .as_deref()
        .is_some_and(|value| value != "required_current")
    {
        return Err("handbookKnowledge must equal `required_current` when declared".to_owned());
    }
    validate_ir_list(&value.capabilities, "capabilities")?;
    validate_ir_list(&value.tools, "tools")?;
    validate_ir_list(&value.adapter_classes, "adapterClasses")?;
    validate_positive(value.context_budget_tokens, "contextBudgetTokens")?;
    validate_positive(value.token_budget, "tokenBudget")
}

fn validate_ir_string(value: &str, field: &str, max: usize) -> Result<(), String> {
    let length = value.chars().count();
    if length == 0 || length > max {
        return Err(format!("{field} must contain 1..={max} characters"));
    }
    if value.contains(['{', '}', '<', '>', '"', '\n', '\r']) {
        return Err(format!("{field} must be an inert literal string"));
    }
    Ok(())
}

type CompileResult<T> = Result<T, Vec<WorkflowDiagnostic>>;

mod formatter;
mod parser;
mod policy;
pub use formatter::format_workflow_markdown;

pub fn compile_workflow_markdown(source: &str) -> CompileResult<CompiledWorkflow> {
    let definition = parser::parse_definition(source)?;
    let canonical_json = serde_json::to_string(&definition).map_err(|error| {
        vec![parser::diagnostic(
            source,
            "workflow.serialization",
            error.to_string(),
            0,
            1,
        )]
    })?;
    let mut hasher = Sha256::new();
    hasher.update(WORKFLOW_DEFINITION_SCHEMA_V2.as_bytes());
    hasher.update([0]);
    hasher.update(canonical_json.as_bytes());
    let digest = hasher.finalize();
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut content_hash = String::with_capacity(7 + 64);
    content_hash.push_str("sha256:");
    for byte in digest {
        content_hash.push(HEX[usize::from(byte >> 4)] as char);
        content_hash.push(HEX[usize::from(byte & 15)] as char);
    }

    Ok(CompiledWorkflow {
        definition,
        canonical_json,
        content_hash,
    })
}

#[cfg(test)]
mod tests;
