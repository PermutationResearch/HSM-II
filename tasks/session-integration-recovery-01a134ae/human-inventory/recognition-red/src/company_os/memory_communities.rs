//! Pure, deterministic community synthesis for bounded company-memory graphs.
//!
//! This module deliberately performs no database or model I/O. Callers provide
//! an explicitly tenant-scoped graph snapshot, persist the returned versioned
//! plan themselves, and supply summary text through the validated artifact
//! contract below. This keeps lazy GraphRAG-style synthesis reproducible and
//! makes every summary's member-level provenance mechanically checkable.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

// v2 marks summaries created with secret-redacted titles and excerpts. Reads
// must not reuse append-only artifacts from the older, unredacted policy.
pub const COMMUNITY_POLICY_VERSION: &str = "memory-community-redacted-v2";
pub const COMMUNITY_SUMMARY_SCHEMA_VERSION: u32 = 1;

const HARD_MAX_NODES: usize = 10_000;
const HARD_MAX_EDGES: usize = 50_000;
const HARD_MAX_COMMUNITIES: usize = 1_000;
const HARD_MAX_MEMBERS_PER_COMMUNITY: usize = 1_000;
const HARD_MAX_SUMMARY_CHARS: usize = 100_000;
const MAX_VERSION_BYTES: usize = 512;
const MAX_RELATION_BYTES: usize = 96;

/// A latest/non-latest memory row supplied to community synthesis.
///
/// `source_version` should identify the exact content revision (for example a
/// content SHA-256 or immutable ledger revision). Non-latest nodes are accepted
/// so callers can pass a bounded ledger slice, but they do not participate in
/// versions or clustering.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommunityNodeInput {
    pub company_id: Uuid,
    pub memory_id: Uuid,
    pub source_version: String,
    pub is_latest: bool,
}

/// A typed memory edge. Clustering treats edges as undirected affinity while
/// version hashing preserves direction, type, weight, and source revision.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CommunityEdgeInput {
    pub company_id: Uuid,
    pub from_memory_id: Uuid,
    pub to_memory_id: Uuid,
    pub relation_type: String,
    pub weight: f64,
    pub source_version: String,
}

/// Hard work and output limits. Invalid or unsafe budgets fail closed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CommunityBudgets {
    pub max_nodes: usize,
    pub max_edges: usize,
    pub max_communities: usize,
    pub max_members_per_community: usize,
    pub max_summary_chars: usize,
    pub max_citations_per_summary: usize,
    /// Effective relation-weighted edges below this value do not merge groups.
    pub minimum_merge_affinity: f64,
}

impl Default for CommunityBudgets {
    fn default() -> Self {
        Self {
            max_nodes: 2_000,
            max_edges: 8_000,
            max_communities: 128,
            max_members_per_community: 64,
            max_summary_chars: 12_000,
            max_citations_per_summary: 64,
            minimum_merge_affinity: 0.35,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommunityMemberSource {
    pub memory_id: Uuid,
    pub source_version: String,
}

/// One bounded cluster and the precise revisions a lazy summary must cover.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryCommunity {
    pub community_id: String,
    pub company_id: Uuid,
    pub member_sources: Vec<CommunityMemberSource>,
    pub internal_edge_count: usize,
    /// Version of this community's induced typed topology.
    pub graph_version: String,
    /// Version of member and induced-edge source revisions.
    pub source_version: String,
}

impl MemoryCommunity {
    pub fn member_ids(&self) -> Vec<Uuid> {
        self.member_sources
            .iter()
            .map(|member| member.memory_id)
            .collect()
    }
}

/// Deterministic, bounded work product. Omitted membership is represented by a
/// count and digest rather than an unbounded list.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommunitySynthesisPlan {
    pub policy_version: String,
    pub company_id: Uuid,
    pub graph_version: String,
    pub source_version: String,
    pub latest_node_count: usize,
    pub active_edge_count: usize,
    pub communities: Vec<MemoryCommunity>,
    pub omitted_node_count: usize,
    pub omitted_members_digest: Option<String>,
}

/// A mandatory member citation. The version prevents a citation from silently
/// referring to a newer or older revision of the same memory ID.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommunitySummaryCitation {
    pub memory_id: Uuid,
    pub source_version: String,
}

/// Persistable output contract for model- or human-produced community text.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommunitySummaryArtifact {
    pub schema_version: u32,
    pub policy_version: String,
    pub company_id: Uuid,
    pub community_id: String,
    pub graph_version: String,
    pub source_version: String,
    pub member_ids: Vec<Uuid>,
    pub summary_text: String,
    pub citations: Vec<CommunitySummaryCitation>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[allow(dead_code)] // staged surface: consumed by the in-flight hybrid/adaptive retrieval lane (hsm-adaptive-retrieval-49z2); drop this allow when wired
pub enum CommunitySummaryStaleReason {
    SchemaVersion,
    PolicyVersion,
    Company,
    Community,
    GraphVersion,
    SourceVersion,
    Members,
    InvalidArtifact(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
#[allow(dead_code)] // staged surface: consumed by the in-flight hybrid/adaptive retrieval lane (hsm-adaptive-retrieval-49z2); drop this allow when wired
pub enum CommunitySummaryStatus {
    Missing,
    Current,
    Stale {
        reasons: Vec<CommunitySummaryStaleReason>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CommunityError {
    InvalidBudget(String),
    TooManyNodes {
        supplied: usize,
        maximum: usize,
    },
    TooManyEdges {
        supplied: usize,
        maximum: usize,
    },
    TenantMismatch {
        input_kind: &'static str,
        index: usize,
        expected: Uuid,
        actual: Uuid,
    },
    NilId {
        input_kind: &'static str,
        index: usize,
    },
    DuplicateNode(Uuid),
    DuplicateEdge {
        from: Uuid,
        to: Uuid,
        relation_type: String,
    },
    MissingEndpoint {
        edge_index: usize,
        memory_id: Uuid,
    },
    InvalidSourceVersion {
        input_kind: &'static str,
        index: usize,
    },
    InvalidRelationType {
        edge_index: usize,
    },
    InvalidEdgeWeight {
        edge_index: usize,
    },
    InvalidArtifact(String),
}

impl fmt::Display for CommunityError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidBudget(message) => write!(f, "invalid community budget: {message}"),
            Self::TooManyNodes { supplied, maximum } => {
                write!(
                    f,
                    "node budget exceeded: supplied {supplied}, maximum {maximum}"
                )
            }
            Self::TooManyEdges { supplied, maximum } => {
                write!(
                    f,
                    "edge budget exceeded: supplied {supplied}, maximum {maximum}"
                )
            }
            Self::TenantMismatch {
                input_kind,
                index,
                expected,
                actual,
            } => write!(
                f,
                "{input_kind} {index} belongs to company {actual}, expected {expected}"
            ),
            Self::NilId { input_kind, index } => {
                write!(f, "{input_kind} {index} contains a nil memory ID")
            }
            Self::DuplicateNode(id) => write!(f, "duplicate memory node {id}"),
            Self::DuplicateEdge {
                from,
                to,
                relation_type,
            } => write!(f, "duplicate typed edge {from}->{to} ({relation_type})"),
            Self::MissingEndpoint {
                edge_index,
                memory_id,
            } => write!(f, "edge {edge_index} references missing memory {memory_id}"),
            Self::InvalidSourceVersion { input_kind, index } => {
                write!(f, "{input_kind} {index} has an invalid source version")
            }
            Self::InvalidRelationType { edge_index } => {
                write!(f, "edge {edge_index} has an invalid relation type")
            }
            Self::InvalidEdgeWeight { edge_index } => {
                write!(f, "edge {edge_index} weight must be finite and in [0, 1]")
            }
            Self::InvalidArtifact(message) => write!(f, "invalid community summary: {message}"),
        }
    }
}

impl std::error::Error for CommunityError {}

#[derive(Clone, Debug)]
struct ActiveEdge {
    from: Uuid,
    to: Uuid,
    relation_type: String,
    weight: f64,
    source_version: String,
}

/// Build a deterministic tenant-local community plan.
///
/// Validation happens before latest-node filtering, so a foreign-company row
/// cannot hide in ignored history. Input order never affects hashes or groups.
pub fn synthesize_memory_communities(
    company_id: Uuid,
    nodes: &[CommunityNodeInput],
    edges: &[CommunityEdgeInput],
    budgets: &CommunityBudgets,
) -> Result<CommunitySynthesisPlan, CommunityError> {
    validate_budgets(budgets)?;
    if company_id.is_nil() {
        return Err(CommunityError::InvalidBudget(
            "company_id must not be nil".to_string(),
        ));
    }
    if nodes.len() > budgets.max_nodes {
        return Err(CommunityError::TooManyNodes {
            supplied: nodes.len(),
            maximum: budgets.max_nodes,
        });
    }
    if edges.len() > budgets.max_edges {
        return Err(CommunityError::TooManyEdges {
            supplied: edges.len(),
            maximum: budgets.max_edges,
        });
    }

    let mut all_node_ids = BTreeSet::new();
    let mut latest_nodes = BTreeMap::new();
    for (index, node) in nodes.iter().enumerate() {
        require_tenant("node", index, company_id, node.company_id)?;
        if node.memory_id.is_nil() {
            return Err(CommunityError::NilId {
                input_kind: "node",
                index,
            });
        }
        validate_source_version("node", index, &node.source_version)?;
        if !all_node_ids.insert(node.memory_id) {
            return Err(CommunityError::DuplicateNode(node.memory_id));
        }
        if node.is_latest {
            latest_nodes.insert(node.memory_id, node.source_version.trim().to_string());
        }
    }

    let mut typed_edge_keys = BTreeSet::new();
    let mut active_edges = Vec::new();
    for (index, edge) in edges.iter().enumerate() {
        require_tenant("edge", index, company_id, edge.company_id)?;
        if edge.from_memory_id.is_nil() || edge.to_memory_id.is_nil() {
            return Err(CommunityError::NilId {
                input_kind: "edge",
                index,
            });
        }
        for endpoint in [edge.from_memory_id, edge.to_memory_id] {
            if !all_node_ids.contains(&endpoint) {
                return Err(CommunityError::MissingEndpoint {
                    edge_index: index,
                    memory_id: endpoint,
                });
            }
        }
        let relation_type = normalize_relation_type(&edge.relation_type)
            .ok_or(CommunityError::InvalidRelationType { edge_index: index })?;
        if !edge.weight.is_finite() || !(0.0..=1.0).contains(&edge.weight) {
            return Err(CommunityError::InvalidEdgeWeight { edge_index: index });
        }
        validate_source_version("edge", index, &edge.source_version)?;
        let key = (
            edge.from_memory_id,
            edge.to_memory_id,
            relation_type.clone(),
        );
        if !typed_edge_keys.insert(key) {
            return Err(CommunityError::DuplicateEdge {
                from: edge.from_memory_id,
                to: edge.to_memory_id,
                relation_type,
            });
        }
        if latest_nodes.contains_key(&edge.from_memory_id)
            && latest_nodes.contains_key(&edge.to_memory_id)
            && edge.from_memory_id != edge.to_memory_id
        {
            active_edges.push(ActiveEdge {
                from: edge.from_memory_id,
                to: edge.to_memory_id,
                relation_type,
                weight: edge.weight,
                source_version: edge.source_version.trim().to_string(),
            });
        }
    }
    sort_active_edges_canonically(&mut active_edges);

    let graph_version = graph_version(company_id, &latest_nodes, &active_edges);
    let source_version = source_version(company_id, &latest_nodes, &active_edges);
    let member_groups = cluster_members(&latest_nodes, &active_edges, budgets);

    let mut communities = member_groups
        .into_iter()
        .map(|members| build_community(company_id, members, &latest_nodes, &active_edges))
        .collect::<Vec<_>>();
    communities.sort_by(|left, right| {
        right
            .member_sources
            .len()
            .cmp(&left.member_sources.len())
            .then_with(|| left.community_id.cmp(&right.community_id))
    });

    let omitted = if communities.len() > budgets.max_communities {
        communities.split_off(budgets.max_communities)
    } else {
        Vec::new()
    };
    let omitted_node_count = omitted
        .iter()
        .map(|community| community.member_sources.len())
        .sum();
    let omitted_members_digest = if omitted_node_count == 0 {
        None
    } else {
        let mut ids = omitted
            .iter()
            .flat_map(|community| community.member_sources.iter())
            .map(|member| member.memory_id)
            .collect::<Vec<_>>();
        ids.sort_unstable();
        Some(hash_uuid_sequence(
            "hsm.memory-community.omitted.v1",
            company_id,
            &ids,
        ))
    };

    Ok(CommunitySynthesisPlan {
        policy_version: COMMUNITY_POLICY_VERSION.to_string(),
        company_id,
        graph_version,
        source_version,
        latest_node_count: latest_nodes.len(),
        active_edge_count: active_edges.len(),
        communities,
        omitted_node_count,
        omitted_members_digest,
    })
}

/// Strictly validate summary text and exact one-citation-per-member coverage.
/// Additional or duplicate citations are rejected rather than silently ignored.
pub fn validate_community_summary(
    artifact: &CommunitySummaryArtifact,
    expected: &MemoryCommunity,
    budgets: &CommunityBudgets,
) -> Result<(), CommunityError> {
    validate_budgets(budgets)?;
    if artifact.schema_version != COMMUNITY_SUMMARY_SCHEMA_VERSION {
        return artifact_error("unsupported schema version");
    }
    if artifact.policy_version != COMMUNITY_POLICY_VERSION {
        return artifact_error("policy version mismatch");
    }
    if artifact.company_id != expected.company_id {
        return artifact_error("company mismatch");
    }
    if artifact.community_id != expected.community_id {
        return artifact_error("community ID mismatch");
    }
    if artifact.graph_version != expected.graph_version {
        return artifact_error("graph version mismatch");
    }
    if artifact.source_version != expected.source_version {
        return artifact_error("source version mismatch");
    }
    if artifact.summary_text.trim().is_empty() {
        return artifact_error("summary text must not be empty");
    }
    if artifact.summary_text.chars().count() > budgets.max_summary_chars {
        return artifact_error("summary text exceeds character budget");
    }
    if artifact.citations.len() > budgets.max_citations_per_summary {
        return artifact_error("citation budget exceeded");
    }

    let expected_ids = expected.member_ids();
    if artifact.member_ids != expected_ids {
        return artifact_error("member IDs must exactly match canonical member order");
    }
    if artifact.citations.len() != expected.member_sources.len() {
        return artifact_error("every member must have exactly one citation");
    }
    let expected_sources = expected
        .member_sources
        .iter()
        .map(|member| (member.memory_id, member.source_version.as_str()))
        .collect::<BTreeMap<_, _>>();
    let mut cited = BTreeSet::new();
    for citation in &artifact.citations {
        if !cited.insert(citation.memory_id) {
            return artifact_error("duplicate member citation");
        }
        match expected_sources.get(&citation.memory_id) {
            Some(expected_version) if *expected_version == citation.source_version => {}
            Some(_) => return artifact_error("citation source version mismatch"),
            None => return artifact_error("citation references a non-member memory"),
        }
    }
    Ok(())
}

/// Decide whether a lazy summary can be reused or must be regenerated.
#[allow(dead_code)] // staged surface: consumed by the in-flight hybrid/adaptive retrieval lane (hsm-adaptive-retrieval-49z2); drop this allow when wired
pub fn community_summary_status(
    artifact: Option<&CommunitySummaryArtifact>,
    expected: &MemoryCommunity,
    budgets: &CommunityBudgets,
) -> CommunitySummaryStatus {
    let Some(artifact) = artifact else {
        return CommunitySummaryStatus::Missing;
    };
    let mut reasons = Vec::new();
    if artifact.schema_version != COMMUNITY_SUMMARY_SCHEMA_VERSION {
        reasons.push(CommunitySummaryStaleReason::SchemaVersion);
    }
    if artifact.policy_version != COMMUNITY_POLICY_VERSION {
        reasons.push(CommunitySummaryStaleReason::PolicyVersion);
    }
    if artifact.company_id != expected.company_id {
        reasons.push(CommunitySummaryStaleReason::Company);
    }
    if artifact.community_id != expected.community_id {
        reasons.push(CommunitySummaryStaleReason::Community);
    }
    if artifact.graph_version != expected.graph_version {
        reasons.push(CommunitySummaryStaleReason::GraphVersion);
    }
    if artifact.source_version != expected.source_version {
        reasons.push(CommunitySummaryStaleReason::SourceVersion);
    }
    if artifact.member_ids != expected.member_ids() {
        reasons.push(CommunitySummaryStaleReason::Members);
    }
    if reasons.is_empty() {
        if let Err(error) = validate_community_summary(artifact, expected, budgets) {
            reasons.push(CommunitySummaryStaleReason::InvalidArtifact(
                error.to_string(),
            ));
        }
    }
    if reasons.is_empty() {
        CommunitySummaryStatus::Current
    } else {
        CommunitySummaryStatus::Stale { reasons }
    }
}

fn validate_budgets(budgets: &CommunityBudgets) -> Result<(), CommunityError> {
    let bounded = [
        ("max_nodes", budgets.max_nodes, HARD_MAX_NODES),
        ("max_edges", budgets.max_edges, HARD_MAX_EDGES),
        (
            "max_communities",
            budgets.max_communities,
            HARD_MAX_COMMUNITIES,
        ),
        (
            "max_members_per_community",
            budgets.max_members_per_community,
            HARD_MAX_MEMBERS_PER_COMMUNITY,
        ),
        (
            "max_summary_chars",
            budgets.max_summary_chars,
            HARD_MAX_SUMMARY_CHARS,
        ),
        (
            "max_citations_per_summary",
            budgets.max_citations_per_summary,
            HARD_MAX_MEMBERS_PER_COMMUNITY,
        ),
    ];
    for (name, value, hard_max) in bounded {
        if value == 0 || value > hard_max {
            return Err(CommunityError::InvalidBudget(format!(
                "{name} must be in 1..={hard_max}"
            )));
        }
    }
    if budgets.max_citations_per_summary < budgets.max_members_per_community {
        return Err(CommunityError::InvalidBudget(
            "max_citations_per_summary must cover max_members_per_community".to_string(),
        ));
    }
    if !budgets.minimum_merge_affinity.is_finite()
        || !(0.0..=1.0).contains(&budgets.minimum_merge_affinity)
    {
        return Err(CommunityError::InvalidBudget(
            "minimum_merge_affinity must be finite and in [0, 1]".to_string(),
        ));
    }
    Ok(())
}

fn require_tenant(
    input_kind: &'static str,
    index: usize,
    expected: Uuid,
    actual: Uuid,
) -> Result<(), CommunityError> {
    if expected == actual {
        Ok(())
    } else {
        Err(CommunityError::TenantMismatch {
            input_kind,
            index,
            expected,
            actual,
        })
    }
}

fn validate_source_version(
    input_kind: &'static str,
    index: usize,
    value: &str,
) -> Result<(), CommunityError> {
    let trimmed = value.trim();
    if trimmed.is_empty()
        || trimmed.len() > MAX_VERSION_BYTES
        || trimmed.chars().any(char::is_control)
    {
        Err(CommunityError::InvalidSourceVersion { input_kind, index })
    } else {
        Ok(())
    }
}

fn normalize_relation_type(value: &str) -> Option<String> {
    let normalized = value.trim().to_ascii_lowercase();
    if normalized.is_empty()
        || normalized.len() > MAX_RELATION_BYTES
        || !normalized
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.' | b':'))
    {
        None
    } else {
        Some(normalized)
    }
}

fn relation_multiplier(relation_type: &str) -> f64 {
    match relation_type {
        "extends" => 1.0,
        "updates" => 0.95,
        "derives" => 0.9,
        "supports" => 0.85,
        "supersedes" => 0.8,
        "related" => 0.7,
        "contradicts" => 0.35,
        _ => 0.6,
    }
}

fn edge_affinity(edge: &ActiveEdge) -> f64 {
    edge.weight * relation_multiplier(&edge.relation_type)
}

fn sort_active_edges_canonically(edges: &mut [ActiveEdge]) {
    edges.sort_by(|left, right| {
        left.from
            .cmp(&right.from)
            .then_with(|| left.to.cmp(&right.to))
            .then_with(|| left.relation_type.cmp(&right.relation_type))
            .then_with(|| left.weight.total_cmp(&right.weight))
            .then_with(|| left.source_version.cmp(&right.source_version))
    });
}

fn cluster_members(
    latest_nodes: &BTreeMap<Uuid, String>,
    edges: &[ActiveEdge],
    budgets: &CommunityBudgets,
) -> Vec<Vec<Uuid>> {
    let mut owner = latest_nodes
        .keys()
        .map(|id| (*id, *id))
        .collect::<BTreeMap<_, _>>();
    let mut groups = latest_nodes
        .keys()
        .map(|id| (*id, BTreeSet::from([*id])))
        .collect::<BTreeMap<_, _>>();
    let mut merge_edges = edges.iter().collect::<Vec<_>>();
    merge_edges.sort_by(|left, right| {
        edge_affinity(right)
            .total_cmp(&edge_affinity(left))
            .then_with(|| left.from.min(left.to).cmp(&right.from.min(right.to)))
            .then_with(|| left.from.max(left.to).cmp(&right.from.max(right.to)))
            .then_with(|| left.relation_type.cmp(&right.relation_type))
            .then_with(|| left.from.cmp(&right.from))
            .then_with(|| left.to.cmp(&right.to))
    });

    for edge in merge_edges {
        if edge_affinity(edge) < budgets.minimum_merge_affinity {
            continue;
        }
        let left_root = owner[&edge.from];
        let right_root = owner[&edge.to];
        if left_root == right_root {
            continue;
        }
        let merged_len = groups[&left_root].len() + groups[&right_root].len();
        if merged_len > budgets.max_members_per_community {
            continue;
        }
        let keep = left_root.min(right_root);
        let remove = left_root.max(right_root);
        let removed_members = groups.remove(&remove).expect("component root exists");
        for member in &removed_members {
            owner.insert(*member, keep);
        }
        groups
            .get_mut(&keep)
            .expect("component root exists")
            .extend(removed_members);
    }

    groups
        .into_values()
        .map(|members| members.into_iter().collect())
        .collect()
}

fn build_community(
    company_id: Uuid,
    members: Vec<Uuid>,
    latest_nodes: &BTreeMap<Uuid, String>,
    edges: &[ActiveEdge],
) -> MemoryCommunity {
    let member_set = members.iter().copied().collect::<BTreeSet<_>>();
    let induced_edges = edges
        .iter()
        .filter(|edge| member_set.contains(&edge.from) && member_set.contains(&edge.to))
        .cloned()
        .collect::<Vec<_>>();
    let member_nodes = members
        .iter()
        .map(|id| (*id, latest_nodes[id].clone()))
        .collect::<BTreeMap<_, _>>();
    let member_sources = members
        .iter()
        .map(|id| CommunityMemberSource {
            memory_id: *id,
            source_version: latest_nodes[id].clone(),
        })
        .collect();
    MemoryCommunity {
        community_id: hash_uuid_sequence("hsm.memory-community.identity.v1", company_id, &members),
        company_id,
        member_sources,
        internal_edge_count: induced_edges.len(),
        graph_version: graph_version(company_id, &member_nodes, &induced_edges),
        source_version: source_version(company_id, &member_nodes, &induced_edges),
    }
}

fn graph_version(company_id: Uuid, nodes: &BTreeMap<Uuid, String>, edges: &[ActiveEdge]) -> String {
    let mut hasher = version_hasher("hsm.memory-community.graph.v1", company_id);
    for id in nodes.keys() {
        hash_field(&mut hasher, b"node");
        hash_field(&mut hasher, id.as_bytes());
    }
    for edge in edges {
        hash_field(&mut hasher, b"edge");
        hash_field(&mut hasher, edge.from.as_bytes());
        hash_field(&mut hasher, edge.to.as_bytes());
        hash_field(&mut hasher, edge.relation_type.as_bytes());
        hash_field(&mut hasher, &edge.weight.to_bits().to_be_bytes());
    }
    format!("sha256:{:x}", hasher.finalize())
}

fn source_version(
    company_id: Uuid,
    nodes: &BTreeMap<Uuid, String>,
    edges: &[ActiveEdge],
) -> String {
    let mut hasher = version_hasher("hsm.memory-community.source.v1", company_id);
    for (id, revision) in nodes {
        hash_field(&mut hasher, b"node-source");
        hash_field(&mut hasher, id.as_bytes());
        hash_field(&mut hasher, revision.as_bytes());
    }
    for edge in edges {
        hash_field(&mut hasher, b"edge-source");
        hash_field(&mut hasher, edge.from.as_bytes());
        hash_field(&mut hasher, edge.to.as_bytes());
        hash_field(&mut hasher, edge.relation_type.as_bytes());
        hash_field(&mut hasher, edge.source_version.as_bytes());
    }
    format!("sha256:{:x}", hasher.finalize())
}

fn hash_uuid_sequence(domain: &str, company_id: Uuid, ids: &[Uuid]) -> String {
    let mut hasher = version_hasher(domain, company_id);
    for id in ids {
        hash_field(&mut hasher, id.as_bytes());
    }
    format!("sha256:{:x}", hasher.finalize())
}

fn version_hasher(domain: &str, company_id: Uuid) -> Sha256 {
    let mut hasher = Sha256::new();
    hash_field(&mut hasher, domain.as_bytes());
    hash_field(&mut hasher, company_id.as_bytes());
    hasher
}

fn hash_field(hasher: &mut Sha256, bytes: &[u8]) {
    hasher.update((bytes.len() as u64).to_be_bytes());
    hasher.update(bytes);
}

fn artifact_error<T>(message: &str) -> Result<T, CommunityError> {
    Err(CommunityError::InvalidArtifact(message.to_string()))
}

#[cfg(test)]
#[path = "memory_communities/tests.rs"]
mod tests;
