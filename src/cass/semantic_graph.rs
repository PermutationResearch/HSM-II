//! Semantic graph of skill relationships.
//!
//! Models skills as nodes and their relationships as edges,
//! enabling skill chaining and discovery.

use super::{RelatedSkill, SkillChain, SkillEmbedding};
use crate::skill::Skill;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

/// Graph representing semantic relationships between skills
pub struct SemanticGraph {
    nodes: HashMap<String, SkillNode>,
    edges: Vec<SemanticEdge>,
}

#[derive(Clone, Debug)]
pub struct SkillNode {
    pub skill_id: String,
    pub embedding: SkillEmbedding,
    pub usage_count: u64,
    pub success_rate: f64,
    pub centrality: f64, // PageRank-style importance
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct SemanticEdge {
    source: String,
    target: String,
    edge_type: EdgeType,
    weight: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub enum EdgeType {
    /// Skills are semantically similar
    Similarity,
    /// Skills often used together
    Cooccurrence,
    /// One skill enables/depends on another
    Dependency,
    /// Skills are alternatives for similar goals
    Alternative,
    /// Skills form a sequence (A → B → C)
    Sequence,
}

impl SemanticGraph {
    pub fn new() -> Self {
        Self {
            nodes: HashMap::new(),
            edges: Vec::new(),
        }
    }

    /// Add a skill node to the graph
    pub fn add_skill_node(&mut self, skill: &Skill, embedding: SkillEmbedding) {
        let node = SkillNode {
            skill_id: skill.id.clone(),
            embedding,
            usage_count: skill.usage_count,
            success_rate: if skill.usage_count > 0 {
                skill.success_count as f64 / skill.usage_count as f64
            } else {
                0.5
            },
            centrality: 0.0,
        };

        self.nodes.insert(skill.id.clone(), node);
    }

    /// Build relationships based on embedding similarity
    pub fn build_relationships(&mut self, embeddings: &HashMap<String, SkillEmbedding>) {
        let skill_ids: Vec<String> = self.nodes.keys().cloned().collect();

        for (i, id_a) in skill_ids.iter().enumerate() {
            for id_b in skill_ids.iter().skip(i + 1) {
                if let (Some(emb_a), Some(emb_b)) = (embeddings.get(id_a), embeddings.get(id_b)) {
                    let similarity = emb_a.similarity(emb_b, super::SimilarityMetric::Cosine);

                    if similarity > 0.7 {
                        self.add_edge(id_a.clone(), id_b.clone(), EdgeType::Similarity, similarity);
                    }
                }
            }
        }

        // Calculate centrality
        self.calculate_centrality();
    }

    /// Update relationships for a specific skill
    pub fn update_relationships(
        &mut self,
        skill_id: &str,
        embeddings: &HashMap<String, SkillEmbedding>,
    ) {
        // Get the embedding for this skill first
        let skill_embedding = self.nodes.get(skill_id).map(|node| node.embedding.clone());

        if let Some(skill_emb) = skill_embedding {
            // Remove old edges involving this skill
            self.edges
                .retain(|e| e.source != skill_id && e.target != skill_id);

            // Add new edges based on current embeddings
            for (other_id, other_emb) in embeddings {
                if other_id == skill_id {
                    continue;
                }

                let similarity = skill_emb.similarity(other_emb, super::SimilarityMetric::Cosine);

                if similarity > 0.7 {
                    self.add_edge(
                        skill_id.to_string(),
                        other_id.clone(),
                        EdgeType::Similarity,
                        similarity,
                    );
                }
            }
        }

        self.calculate_centrality();
    }

    /// Get skills related to a given skill
    pub fn get_related(&self, skill_id: &str, limit: usize) -> Vec<RelatedSkill> {
        let mut related = Vec::new();

        for edge in &self.edges {
            if edge.source == skill_id {
                related.push(RelatedSkill {
                    skill_id: edge.target.clone(),
                    relationship: format!("{:?}", edge.edge_type),
                    strength: edge.weight,
                });
            } else if edge.target == skill_id {
                related.push(RelatedSkill {
                    skill_id: edge.source.clone(),
                    relationship: format!("{:?}", edge.edge_type),
                    strength: edge.weight,
                });
            }
        }

        // Sort by strength and take top
        related.retain(|r| r.strength.is_finite());
        related.sort_by(|a, b| b.strength.total_cmp(&a.strength));
        related.truncate(limit);

        related
    }

    /// Get centrality score for a skill
    pub fn centrality_score(&self, skill_id: &str) -> f64 {
        self.nodes
            .get(skill_id)
            .map(|n| n.centrality)
            .unwrap_or(0.0)
    }

    /// Boost a skill's importance after successful use
    pub fn boost_skill(&mut self, skill_id: &str) {
        if let Some(node) = self.nodes.get_mut(skill_id) {
            node.success_rate = (node.success_rate * node.usage_count as f64 + 1.0)
                / (node.usage_count as f64 + 1.0);
            node.usage_count += 1;
        }
    }

    /// Find a path of skills from start to goal
    pub fn find_path(
        &self,
        start_skill: &str,
        _goal_description: &str,
        _embeddings: &HashMap<String, SkillEmbedding>,
    ) -> Option<SkillChain> {
        // Simple greedy path finding
        // In production, use A* with learned heuristics

        let path = Vec::new();
        let mut visited = HashSet::new();
        let mut current = start_skill.to_string();

        visited.insert(current.clone());

        // Get start node
        if let Some(_node) = self.nodes.get(&current) {
            // Find skill by ID (in production, would query skill bank)
            // For now, return empty chain

            // Try to find a path of related skills
            for _ in 0..5 {
                // Max depth
                // Get neighbors sorted by relevance to goal
                let neighbors: Vec<_> = self
                    .edges
                    .iter()
                    .filter(|e| e.source == current || e.target == current)
                    .filter(|e| {
                        let neighbor_id = if e.source == current {
                            &e.target
                        } else {
                            &e.source
                        };
                        !visited.contains(neighbor_id)
                    })
                    .collect();

                if neighbors.is_empty() {
                    break;
                }

                // Pick best neighbor (simplified - would use goal embedding)
                let best = neighbors
                    .iter()
                    .filter(|edge| edge.weight.is_finite())
                    .max_by(|a, b| a.weight.total_cmp(&b.weight));
                let Some(best) = best else {
                    break;
                };

                let next = if best.source == current {
                    &best.target
                } else {
                    &best.source
                };

                visited.insert(next.clone());
                current = next.clone();
            }
        }

        // `path` only ever accumulates traversal bookkeeping (`visited`,
        // `current`) — this layer has no skill-bank access to resolve
        // traversed ids into real `Skill` values, and `_goal_description` is
        // not used to steer the walk, so it never gets pushed to. Report "no
        // composition found" instead of fabricating a confidence score for a
        // chain that was never actually built.
        if path.is_empty() {
            return None;
        }

        Some(SkillChain {
            skills: path,
            total_confidence: 0.5,
            estimated_effectiveness: 0.5,
        })
    }

    /// Get related skills list
    pub fn related_skills(&self, skill_id: &str, limit: usize) -> Vec<String> {
        self.get_related(skill_id, limit)
            .into_iter()
            .map(|r| r.skill_id)
            .collect()
    }

    /// Persist graph edges to database
    #[cfg(feature = "legacy-roodb")]
    pub async fn persist(&self, db: &crate::database::RooDb) -> anyhow::Result<()> {
        for edge in &self.edges {
            if !edge.weight.is_finite() {
                continue;
            }
            let source_sql = super::sql_string_literal(&edge.source);
            let target_sql = super::sql_string_literal(&edge.target);
            let edge_type_sql = super::sql_string_literal(&format!("{:?}", edge.edge_type));
            let sql = format!(
                "INSERT INTO cass_graph_edges 
                 (source_skill, target_skill, edge_type, weight, created_at)
                 VALUES ({}, {}, {}, {}, {})
                 ON DUPLICATE KEY UPDATE weight = VALUES(weight)",
                source_sql,
                target_sql,
                edge_type_sql,
                edge.weight,
                current_timestamp()
            );
            db.execute(&sql).await?;
        }
        Ok(())
    }

    fn add_edge(&mut self, source: String, target: String, edge_type: EdgeType, weight: f64) {
        if !weight.is_finite() {
            return;
        }
        self.edges.push(SemanticEdge {
            source,
            target,
            edge_type,
            weight,
        });
    }

    /// Calculate PageRank-style centrality
    fn calculate_centrality(&mut self) {
        let damping = 0.85;
        let iterations = 20;

        // Initialize
        let n = self.nodes.len() as f64;
        if n == 0.0 {
            return;
        }

        let initial_rank = 1.0 / n;
        for node in self.nodes.values_mut() {
            node.centrality = initial_rank;
        }

        // Every edge `add_edge` creates today is an undirected similarity
        // relationship, added once with its `source`/`target` fields set by
        // iterating `self.nodes.keys()` (a HashMap, so iteration order — and
        // therefore which endpoint lands in `source` vs `target` — is
        // arbitrary per process). Treating the edge as directed here made
        // centrality depend on that arbitrary order and differ between runs.
        // Count each edge as connecting both endpoints instead, and
        // precompute each node's degree once per call instead of rescanning
        // all edges for every (node, edge) pair on every iteration (this was
        // previously O(iterations * nodes * edges^2)).
        let mut degree: HashMap<String, f64> = HashMap::new();
        for edge in &self.edges {
            *degree.entry(edge.source.clone()).or_insert(0.0) += 1.0;
            *degree.entry(edge.target.clone()).or_insert(0.0) += 1.0;
        }

        // Iterate
        for _ in 0..iterations {
            let mut new_ranks = HashMap::new();

            for id in self.nodes.keys() {
                let mut rank = (1.0 - damping) / n;

                // Sum contributions from every edge touching this node,
                // regardless of which side it was stored on.
                for edge in &self.edges {
                    let neighbor_id = if edge.target == *id {
                        Some(&edge.source)
                    } else if edge.source == *id {
                        Some(&edge.target)
                    } else {
                        None
                    };

                    if let Some(neighbor_id) = neighbor_id {
                        if let Some(neighbor_node) = self.nodes.get(neighbor_id) {
                            let neighbor_degree = degree.get(neighbor_id).copied().unwrap_or(0.0);
                            if neighbor_degree > 0.0 {
                                rank += damping * neighbor_node.centrality / neighbor_degree;
                            }
                        }
                    }
                }

                new_ranks.insert(id.clone(), rank);
            }

            // Update
            for (id, rank) in new_ranks {
                if let Some(node) = self.nodes.get_mut(&id) {
                    node.centrality = rank;
                }
            }
        }
    }
}

impl Default for SemanticGraph {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(feature = "legacy-roodb")]
fn current_timestamp() -> u64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
