//! Deterministic, tenant-bounded Personalized PageRank for memory graphs.
//!
//! This module deliberately has no database or runtime dependencies. Callers
//! construct a [`TenantGraph`] only after applying their tenant authorization
//! boundary, then use lexical/dense retrieval hits as [`PprSeed`] values.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::fmt;

/// The tenant boundary to which every node and edge in a graph belongs.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct TenantId(pub String);

impl TenantId {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }
}

impl From<&str> for TenantId {
    fn from(value: &str) -> Self {
        Self::new(value)
    }
}

impl From<String> for TenantId {
    fn from(value: String) -> Self {
        Self::new(value)
    }
}

/// A memory or entity identifier, unique within a [`TenantGraph`].
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct PprNodeId(pub String);

impl PprNodeId {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }
}

impl From<&str> for PprNodeId {
    fn from(value: &str) -> Self {
        Self::new(value)
    }
}

impl From<String> for PprNodeId {
    fn from(value: String) -> Self {
        Self::new(value)
    }
}

/// A normalized relation label used to select a configured relation weight.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct RelationType(pub String);

impl RelationType {
    pub fn new(value: impl AsRef<str>) -> Self {
        Self(value.as_ref().trim().to_ascii_lowercase())
    }
}

impl From<&str> for RelationType {
    fn from(value: &str) -> Self {
        Self::new(value)
    }
}

impl From<String> for RelationType {
    fn from(value: String) -> Self {
        Self::new(value)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PprNode {
    pub id: PprNodeId,
}

impl PprNode {
    pub fn new(id: impl Into<PprNodeId>) -> Self {
        Self { id: id.into() }
    }
}

/// A directed, relation-aware graph edge.
///
/// Set `bidirectional` when the stored relation should be traversable in both
/// directions. The effective transition weight is `weight * relation_weight`.
#[derive(Clone, Debug, PartialEq)]
pub struct PprEdge {
    pub source: PprNodeId,
    pub target: PprNodeId,
    pub relation: RelationType,
    pub weight: f64,
    pub bidirectional: bool,
}

impl PprEdge {
    pub fn new(
        source: impl Into<PprNodeId>,
        target: impl Into<PprNodeId>,
        relation: impl Into<RelationType>,
    ) -> Self {
        Self {
            source: source.into(),
            target: target.into(),
            relation: relation.into(),
            weight: 1.0,
            bidirectional: false,
        }
    }

    pub fn with_weight(mut self, weight: f64) -> Self {
        self.weight = weight;
        self
    }

    pub fn bidirectional(mut self) -> Self {
        self.bidirectional = true;
        self
    }
}

/// A graph that has already been constrained to one authorized tenant.
#[derive(Clone, Debug, PartialEq)]
pub struct TenantGraph {
    pub tenant_id: TenantId,
    pub nodes: Vec<PprNode>,
    pub edges: Vec<PprEdge>,
}

impl TenantGraph {
    pub fn new(tenant_id: impl Into<TenantId>, nodes: Vec<PprNode>, edges: Vec<PprEdge>) -> Self {
        Self {
            tenant_id: tenant_id.into(),
            nodes,
            edges,
        }
    }
}

/// A retrieval seed and its non-negative lexical/dense relevance score.
#[derive(Clone, Debug, PartialEq)]
pub struct PprSeed {
    pub node_id: PprNodeId,
    pub weight: f64,
}

impl PprSeed {
    pub fn new(node_id: impl Into<PprNodeId>, weight: f64) -> Self {
        Self {
            node_id: node_id.into(),
            weight,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct PprConfig {
    /// Probability of following an edge rather than restarting at a seed.
    pub damping: f64,
    /// Stop when the L1 distance between iterations is at most this value.
    pub convergence_tolerance: f64,
    /// Hard upper bound on work, even when convergence is not reached.
    pub max_iterations: usize,
    /// Maximum number of ranked nodes returned.
    pub max_results: usize,
    /// Scores at or below this threshold are excluded.
    pub min_score: f64,
    /// Weight used when a relation has no explicit entry below.
    pub default_relation_weight: f64,
    /// Multipliers keyed by normalized relation label.
    pub relation_weights: BTreeMap<RelationType, f64>,
}

impl Default for PprConfig {
    fn default() -> Self {
        Self {
            damping: 0.85,
            convergence_tolerance: 1e-10,
            max_iterations: 50,
            max_results: 50,
            min_score: 0.0,
            default_relation_weight: 1.0,
            relation_weights: BTreeMap::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct PprHit {
    pub node_id: PprNodeId,
    pub score: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PprResult {
    pub tenant_id: TenantId,
    pub ranked: Vec<PprHit>,
    pub iterations: usize,
    pub converged: bool,
    pub residual: f64,
    /// Edges ignored because one or both endpoints were absent from the graph.
    pub ignored_edges: usize,
    /// Seeds ignored because their node was absent or their weight was zero.
    pub ignored_seeds: usize,
}

impl PprResult {
    fn empty(tenant_id: TenantId, ignored_edges: usize, ignored_seeds: usize) -> Self {
        Self {
            tenant_id,
            ranked: Vec::new(),
            iterations: 0,
            converged: true,
            residual: 0.0,
            ignored_edges,
            ignored_seeds,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
#[allow(clippy::enum_variant_names)] // Invalid* mirrors the parameter each variant rejects
pub enum PprError {
    InvalidDamping(f64),
    InvalidConvergenceTolerance(f64),
    InvalidMaxIterations,
    InvalidMaxResults,
    InvalidMinScore(f64),
    InvalidDefaultRelationWeight(f64),
    InvalidRelationWeight(RelationType, f64),
    InvalidEdgeWeight {
        source: PprNodeId,
        target: PprNodeId,
        weight: f64,
    },
    InvalidSeedWeight {
        node_id: PprNodeId,
        weight: f64,
    },
}

impl fmt::Display for PprError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidDamping(value) => {
                write!(f, "PPR damping must be finite and in [0, 1), got {value}")
            }
            Self::InvalidConvergenceTolerance(value) => write!(
                f,
                "PPR convergence tolerance must be finite and positive, got {value}"
            ),
            Self::InvalidMaxIterations => write!(f, "PPR max_iterations must be positive"),
            Self::InvalidMaxResults => write!(f, "PPR max_results must be positive"),
            Self::InvalidMinScore(value) => {
                write!(
                    f,
                    "PPR min_score must be finite and non-negative, got {value}"
                )
            }
            Self::InvalidDefaultRelationWeight(value) => write!(
                f,
                "PPR default relation weight must be finite and non-negative, got {value}"
            ),
            Self::InvalidRelationWeight(relation, value) => write!(
                f,
                "PPR relation weight for '{}' must be finite and non-negative, got {value}",
                relation.0
            ),
            Self::InvalidEdgeWeight {
                source,
                target,
                weight,
            } => write!(
                f,
                "PPR edge weight {} -> {} must be finite and non-negative, got {weight}",
                source.0, target.0
            ),
            Self::InvalidSeedWeight { node_id, weight } => write!(
                f,
                "PPR seed weight for '{}' must be finite and non-negative, got {weight}",
                node_id.0
            ),
        }
    }
}

impl Error for PprError {}

/// Run relation-aware Personalized PageRank over one tenant's graph.
///
/// Duplicate nodes, seeds, and edges are accepted. Seeds are summed and
/// normalized to a probability distribution. Dangling-node mass restarts
/// according to that same distribution. Unknown endpoints and seeds are
/// ignored, which makes it safe to run on a bounded graph snapshot.
pub fn personalized_pagerank(
    graph: &TenantGraph,
    seeds: &[PprSeed],
    config: &PprConfig,
) -> Result<PprResult, PprError> {
    validate_config(config)?;

    let node_ids: BTreeSet<PprNodeId> = graph.nodes.iter().map(|node| node.id.clone()).collect();

    // Sort before floating-point aggregation so row/input order cannot alter
    // rounding, convergence, or final tie ordering.
    let mut sorted_seeds = seeds.to_vec();
    sorted_seeds.sort_by(|left, right| {
        left.node_id
            .cmp(&right.node_id)
            .then_with(|| left.weight.total_cmp(&right.weight))
    });
    let mut usable_seeds = Vec::new();
    let mut ignored_seeds = 0;
    for seed in sorted_seeds {
        if !seed.weight.is_finite() || seed.weight < 0.0 {
            return Err(PprError::InvalidSeedWeight {
                node_id: seed.node_id,
                weight: seed.weight,
            });
        }
        if seed.weight == 0.0 || !node_ids.contains(&seed.node_id) {
            ignored_seeds += 1;
            continue;
        }
        usable_seeds.push(seed);
    }

    // Scaling by the largest seed before aggregation avoids overflow without
    // changing the normalized personalization distribution.
    let seed_scale = usable_seeds
        .iter()
        .map(|seed| seed.weight)
        .fold(0.0_f64, f64::max);
    let mut seed_weights: BTreeMap<PprNodeId, f64> = BTreeMap::new();
    if seed_scale > 0.0 {
        for seed in usable_seeds {
            *seed_weights.entry(seed.node_id).or_default() += seed.weight / seed_scale;
        }
    }

    let mut ignored_edges = 0;
    let mut contributions = Vec::new();
    for edge in &graph.edges {
        if !edge.weight.is_finite() || edge.weight < 0.0 {
            return Err(PprError::InvalidEdgeWeight {
                source: edge.source.clone(),
                target: edge.target.clone(),
                weight: edge.weight,
            });
        }
        if !node_ids.contains(&edge.source) || !node_ids.contains(&edge.target) {
            ignored_edges += 1;
            continue;
        }
        let relation_weight = config
            .relation_weights
            .get(&edge.relation)
            .copied()
            .unwrap_or(config.default_relation_weight);
        let effective_weight = edge.weight * relation_weight;
        if !effective_weight.is_finite() {
            return Err(PprError::InvalidEdgeWeight {
                source: edge.source.clone(),
                target: edge.target.clone(),
                weight: effective_weight,
            });
        }
        if effective_weight == 0.0 {
            continue;
        }
        contributions.push((
            edge.source.clone(),
            edge.target.clone(),
            edge.relation.clone(),
            effective_weight,
        ));
        if edge.bidirectional && edge.source != edge.target {
            contributions.push((
                edge.target.clone(),
                edge.source.clone(),
                edge.relation.clone(),
                effective_weight,
            ));
        }
    }
    contributions.sort_by(|left, right| {
        left.0
            .cmp(&right.0)
            .then_with(|| left.1.cmp(&right.1))
            .then_with(|| left.2.cmp(&right.2))
            .then_with(|| left.3.total_cmp(&right.3))
    });

    if node_ids.is_empty() || seed_weights.is_empty() {
        return Ok(PprResult::empty(
            graph.tenant_id.clone(),
            ignored_edges,
            ignored_seeds,
        ));
    }

    let seed_total: f64 = seed_weights.values().sum();
    if seed_total == 0.0 || !seed_total.is_finite() {
        return Ok(PprResult::empty(
            graph.tenant_id.clone(),
            ignored_edges,
            ignored_seeds,
        ));
    }
    let personalization: BTreeMap<PprNodeId, f64> = seed_weights
        .into_iter()
        .map(|(node_id, weight)| (node_id, weight / seed_total))
        .collect();

    let mut adjacency: BTreeMap<PprNodeId, BTreeMap<PprNodeId, f64>> = BTreeMap::new();
    for (source, target, _relation, weight) in contributions {
        *adjacency
            .entry(source)
            .or_default()
            .entry(target)
            .or_default() += weight;
    }

    let mut ranks: BTreeMap<PprNodeId, f64> = node_ids
        .iter()
        .map(|node_id| {
            (
                node_id.clone(),
                personalization.get(node_id).copied().unwrap_or(0.0),
            )
        })
        .collect();
    let mut converged = false;
    let mut residual = f64::INFINITY;
    let mut iterations = 0;

    for iteration in 1..=config.max_iterations {
        let mut next: BTreeMap<PprNodeId, f64> = node_ids
            .iter()
            .map(|node_id| {
                (
                    node_id.clone(),
                    (1.0 - config.damping) * personalization.get(node_id).copied().unwrap_or(0.0),
                )
            })
            .collect();
        let mut dangling_mass = 0.0;

        for (source, rank) in &ranks {
            let Some(neighbors) = adjacency.get(source) else {
                dangling_mass += config.damping * rank;
                continue;
            };
            let outgoing_total: f64 = neighbors.values().sum();
            if outgoing_total == 0.0 {
                dangling_mass += config.damping * rank;
                continue;
            }
            for (target, edge_weight) in neighbors {
                if let Some(target_rank) = next.get_mut(target) {
                    *target_rank += config.damping * rank * edge_weight / outgoing_total;
                }
            }
        }

        for (node_id, probability) in &personalization {
            if let Some(rank) = next.get_mut(node_id) {
                *rank += dangling_mass * probability;
            }
        }

        residual = node_ids
            .iter()
            .map(|node_id| {
                (next.get(node_id).copied().unwrap_or(0.0)
                    - ranks.get(node_id).copied().unwrap_or(0.0))
                .abs()
            })
            .sum();
        ranks = next;
        iterations = iteration;
        if residual <= config.convergence_tolerance {
            converged = true;
            break;
        }
    }

    let mut ranked: Vec<PprHit> = ranks
        .into_iter()
        .filter(|(_, score)| *score > config.min_score)
        .map(|(node_id, score)| PprHit { node_id, score })
        .collect();
    ranked.sort_by(|left, right| {
        right
            .score
            .partial_cmp(&left.score)
            .unwrap_or(Ordering::Equal)
            .then_with(|| left.node_id.cmp(&right.node_id))
    });
    ranked.truncate(config.max_results);

    Ok(PprResult {
        tenant_id: graph.tenant_id.clone(),
        ranked,
        iterations,
        converged,
        residual,
        ignored_edges,
        ignored_seeds,
    })
}

fn validate_config(config: &PprConfig) -> Result<(), PprError> {
    if !config.damping.is_finite() || !(0.0..1.0).contains(&config.damping) {
        return Err(PprError::InvalidDamping(config.damping));
    }
    if !config.convergence_tolerance.is_finite() || config.convergence_tolerance <= 0.0 {
        return Err(PprError::InvalidConvergenceTolerance(
            config.convergence_tolerance,
        ));
    }
    if config.max_iterations == 0 {
        return Err(PprError::InvalidMaxIterations);
    }
    if config.max_results == 0 {
        return Err(PprError::InvalidMaxResults);
    }
    if !config.min_score.is_finite() || config.min_score < 0.0 {
        return Err(PprError::InvalidMinScore(config.min_score));
    }
    if !config.default_relation_weight.is_finite() || config.default_relation_weight < 0.0 {
        return Err(PprError::InvalidDefaultRelationWeight(
            config.default_relation_weight,
        ));
    }
    for (relation, weight) in &config.relation_weights {
        if !weight.is_finite() || *weight < 0.0 {
            return Err(PprError::InvalidRelationWeight(relation.clone(), *weight));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(id: &'static str) -> PprNode {
        PprNode::new(id)
    }

    fn edge(source: &'static str, target: &'static str, relation: &'static str) -> PprEdge {
        PprEdge::new(source, target, relation)
    }

    fn score(result: &PprResult, node_id: &str) -> Option<f64> {
        result
            .ranked
            .iter()
            .find(|hit| hit.node_id.0 == node_id)
            .map(|hit| hit.score)
    }

    #[test]
    fn two_hop_nodes_receive_lift_from_a_seed() {
        let graph = TenantGraph::new(
            "tenant-a",
            vec![node("a"), node("b"), node("c")],
            vec![edge("a", "b", "mentions"), edge("b", "c", "supports")],
        );

        let result =
            personalized_pagerank(&graph, &[PprSeed::new("a", 7.0)], &PprConfig::default())
                .expect("PPR should succeed");

        assert!(score(&result, "b").unwrap() > 0.0);
        assert!(score(&result, "c").unwrap() > 0.0);
        assert!(result.iterations <= PprConfig::default().max_iterations);
    }

    #[test]
    fn result_is_deterministic_across_input_orderings() {
        let first = TenantGraph::new(
            "tenant-a",
            vec![node("c"), node("a"), node("b")],
            vec![
                edge("a", "c", "related").with_weight(0.2),
                edge("a", "b", "related").with_weight(0.1),
                edge("a", "b", "related").with_weight(0.3),
            ],
        );
        let second = TenantGraph::new(
            "tenant-a",
            vec![node("b"), node("c"), node("a")],
            vec![
                edge("a", "b", "related").with_weight(0.3),
                edge("a", "b", "related").with_weight(0.1),
                edge("a", "c", "related").with_weight(0.2),
            ],
        );
        let first_seeds = [PprSeed::new("a", 0.1), PprSeed::new("a", 0.2)];
        let second_seeds = [PprSeed::new("a", 0.2), PprSeed::new("a", 0.1)];

        let first_result =
            personalized_pagerank(&first, &first_seeds, &PprConfig::default()).unwrap();
        let second_result =
            personalized_pagerank(&second, &second_seeds, &PprConfig::default()).unwrap();

        assert_eq!(first_result, second_result);
    }

    #[test]
    fn relation_weights_change_transition_priority() {
        let graph = TenantGraph::new(
            "tenant-a",
            vec![node("seed"), node("supported"), node("mentioned")],
            vec![
                edge("seed", "mentioned", "mentions"),
                edge("seed", "supported", "supports"),
            ],
        );
        let mut config = PprConfig::default();
        config
            .relation_weights
            .insert(RelationType::new("supports"), 4.0);
        config
            .relation_weights
            .insert(RelationType::new("mentions"), 0.5);

        let result = personalized_pagerank(&graph, &[PprSeed::new("seed", 1.0)], &config).unwrap();

        assert!(score(&result, "supported").unwrap() > score(&result, "mentioned").unwrap());
    }

    #[test]
    fn disconnected_components_are_excluded() {
        let graph = TenantGraph::new(
            "tenant-a",
            vec![node("a"), node("b"), node("x"), node("y")],
            vec![edge("a", "b", "related"), edge("x", "y", "related")],
        );

        let result =
            personalized_pagerank(&graph, &[PprSeed::new("a", 1.0)], &PprConfig::default())
                .unwrap();

        assert!(score(&result, "a").is_some());
        assert!(score(&result, "b").is_some());
        assert!(score(&result, "x").is_none());
        assert!(score(&result, "y").is_none());
    }

    #[test]
    fn empty_nodes_or_usable_seeds_return_an_empty_result() {
        let empty_graph = TenantGraph::new("tenant-a", Vec::new(), Vec::new());
        let no_nodes = personalized_pagerank(
            &empty_graph,
            &[PprSeed::new("missing", 1.0)],
            &PprConfig::default(),
        )
        .unwrap();
        assert!(no_nodes.ranked.is_empty());
        assert_eq!(no_nodes.iterations, 0);
        assert!(no_nodes.converged);

        let graph = TenantGraph::new("tenant-a", vec![node("a")], Vec::new());
        let no_seeds = personalized_pagerank(&graph, &[], &PprConfig::default()).unwrap();
        assert!(no_seeds.ranked.is_empty());
        assert_eq!(no_seeds.iterations, 0);
        assert!(no_seeds.converged);
    }

    #[test]
    fn equal_scores_use_node_id_as_a_stable_tie_breaker() {
        let graph = TenantGraph::new(
            "tenant-a",
            vec![node("seed"), node("z"), node("a")],
            vec![edge("seed", "z", "same"), edge("seed", "a", "same")],
        );

        let result =
            personalized_pagerank(&graph, &[PprSeed::new("seed", 1.0)], &PprConfig::default())
                .unwrap();
        let a_index = result
            .ranked
            .iter()
            .position(|hit| hit.node_id.0 == "a")
            .unwrap();
        let z_index = result
            .ranked
            .iter()
            .position(|hit| hit.node_id.0 == "z")
            .unwrap();
        assert!(a_index < z_index);
    }
}
