//! Beads Viewer — graph triage, priority scoring, dependency plans,
//! robot-mode recommendations, and agent briefs.
//!
//! Complements the external `bv` CLI (which stays the operator-facing viewer)
//! with an in-process analysis layer for Rust callers such as the
//! `company_beads_insight` tool.
//! Consumes the same flat bead ledger via [`super::beads_ledger`], typically
//! hydrated from real `br` CLI output.

use serde::{Deserialize, Serialize};

use super::beads_ledger::{Bead, BeadState, BeadsLedger, DependencyEdge};

// ── Types ─────────────────────────────────────────────────────────────

/// A triage recommendation for the next piece of work.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TriageRecommendation {
    pub bead_id: String,
    pub score: f64,
    pub reason: String,
    pub suggested_action: String,
    pub risk_factors: Vec<String>,
    pub estimated_effort: String,
}

/// An agent brief — context package for a worker agent.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AgentBrief {
    pub bead_id: String,
    pub intent: String,
    pub priority: String,
    pub context: String,
    pub dependencies: Vec<String>,
    pub evidence: Vec<String>,
    pub constraints: Vec<String>,
    pub suggested_approach: String,
}

/// Dependency analysis result.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DependencyAnalysis {
    pub critical_path: Vec<String>,
    pub bottlenecks: Vec<Bottleneck>,
    pub parallelizable: Vec<Vec<String>>,
    pub total_dependencies: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Bottleneck {
    pub bead_id: String,
    pub blocked_count: usize,
    pub blocked_beads: Vec<String>,
    pub suggestion: String,
}

/// Graph insight — high-level view of the bead graph.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GraphInsight {
    pub total_beads: usize,
    pub by_state: std::collections::HashMap<String, usize>,
    pub by_priority: std::collections::HashMap<String, usize>,
    pub by_project: std::collections::HashMap<String, usize>,
    pub edges: usize,
    pub orphan_count: usize,
    pub critical_beads: Vec<String>,
}

// ── BeadsViewer ───────────────────────────────────────────────────────

/// Graph triage and ready-work scoring.
pub struct BeadsViewer {
    ledger: std::sync::Arc<BeadsLedger>,
}

impl BeadsViewer {
    pub fn new(ledger: std::sync::Arc<BeadsLedger>) -> Self {
        Self { ledger }
    }

    /// Get robot-mode triage recommendations (sorted by priority).
    /// Covers the full open work queue; dependency-blocked beads score 0.
    pub fn triage(&self) -> Vec<TriageRecommendation> {
        let queue = self.ledger.work_queue();
        let beads = self.ledger.all_beads();

        let mut recommendations: Vec<TriageRecommendation> = queue
            .iter()
            .map(|rw| {
                let score = if rw.blocked_by.is_empty() {
                    self.score_bead(&rw.bead, &beads)
                } else {
                    0.0
                };
                let risk_factors = self.assess_risk(&rw.bead);
                let effort = self.estimate_effort(&rw.bead);

                TriageRecommendation {
                    bead_id: rw.bead.id.clone(),
                    score,
                    reason: if rw.blocked_by.is_empty() {
                        format!("Ready for work (score: {:.2})", score)
                    } else {
                        format!("Blocked by: {}", rw.blocked_by.join(", "))
                    },
                    suggested_action: rw.suggested_action.clone(),
                    risk_factors,
                    estimated_effort: effort,
                }
            })
            .collect();

        // Sort by score descending so the returned Vec actually matches the
        // "sorted by priority" contract callers (and next_action()) rely on;
        // score_bead()'s blocking_boost can otherwise reorder the ranking
        // relative to work_queue()'s readiness-score order.
        recommendations.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        recommendations
    }

    /// Get the top recommended next action.
    pub fn next_action(&self) -> Option<TriageRecommendation> {
        self.triage().into_iter().find(|r| r.score > 0.0)
    }

    /// Generate an agent brief for a specific bead.
    pub fn agent_brief(&self, bead_id: &str) -> Option<AgentBrief> {
        let beads = self.ledger.all_beads();
        let bead = beads.iter().find(|b| b.id == bead_id)?;

        let dependencies: Vec<String> = bead
            .typed_edges
            .iter()
            .filter(|e| e.edge_type == "depends_on" || e.edge_type == "blocks")
            .map(|e| {
                let target = beads.iter().find(|b| b.id == e.target_id);
                match target {
                    Some(t) => format!("{}: {} ({})", e.edge_type, e.target_id, t.state),
                    None => format!("{}: {} (not found)", e.edge_type, e.target_id),
                }
            })
            .collect();

        let context = format!(
            "Bead {} is {} with priority {}. Intent: {}. Project: {}. Customer: {}.",
            bead.id,
            bead.state,
            bead.priority,
            bead.intent,
            bead.project_hint.as_deref().unwrap_or("none"),
            bead.customer_hint.as_deref().unwrap_or("none"),
        );

        let constraints: Vec<String> = bead
            .notes
            .iter()
            .filter(|n| {
                n.kind == super::beads_ledger::NoteKind::Blocker
                    || n.kind == super::beads_ledger::NoteKind::Correction
            })
            .map(|n| n.content.clone())
            .collect();

        let suggested_approach = self.suggest_approach(bead);

        Some(AgentBrief {
            bead_id: bead.id.clone(),
            intent: bead.intent.clone(),
            priority: bead.priority.clone(),
            context,
            dependencies,
            evidence: bead.evidence_refs.clone(),
            constraints,
            suggested_approach,
        })
    }

    /// Analyze dependencies across all beads.
    pub fn analyze_dependencies(&self) -> DependencyAnalysis {
        let graph = self.ledger.dependency_graph();
        let beads = self.ledger.all_beads();

        // Find bottlenecks
        let mut blocked_counts: std::collections::HashMap<String, Vec<String>> =
            std::collections::HashMap::new();
        for edge in &graph {
            // `depends_on`: from depends_on to, so `to` is the blocker.
            // `blocks`: from blocks to, so `from` is the blocker — crediting
            // `to` here (as the old code did for both types) inverted the
            // relationship for every `blocks` edge.
            match edge.edge_type.as_str() {
                "depends_on" => {
                    blocked_counts
                        .entry(edge.to.clone())
                        .or_default()
                        .push(edge.from.clone());
                }
                "blocks" => {
                    blocked_counts
                        .entry(edge.from.clone())
                        .or_default()
                        .push(edge.to.clone());
                }
                _ => {}
            }
        }

        let bottlenecks: Vec<Bottleneck> = blocked_counts
            .iter()
            .filter(|(_, blocked)| blocked.len() > 1)
            .map(|(bead_id, blocked)| Bottleneck {
                bead_id: bead_id.clone(),
                blocked_count: blocked.len(),
                blocked_beads: blocked.clone(),
                suggestion: format!(
                    "Prioritize {} to unblock {} bead(s)",
                    bead_id,
                    blocked.len()
                ),
            })
            .collect();

        // Find parallelizable groups (beads with no inter-dependencies)
        let open_beads: Vec<&Bead> = beads
            .iter()
            .filter(|b| b.state == BeadState::Open)
            .collect();
        let mut parallel_groups: Vec<Vec<String>> = Vec::new();
        let mut visited = std::collections::HashSet::new();

        for bead in &open_beads {
            if visited.contains(&bead.id) {
                continue;
            }
            let mut group = vec![bead.id.clone()];
            visited.insert(bead.id.clone());

            for other in &open_beads {
                if visited.contains(&other.id) {
                    continue;
                }
                let has_dep = graph.iter().any(|e| {
                    (e.from == bead.id && e.to == other.id)
                        || (e.from == other.id && e.to == bead.id)
                });
                if !has_dep {
                    group.push(other.id.clone());
                    visited.insert(other.id.clone());
                }
            }

            if group.len() > 1 {
                parallel_groups.push(group);
            }
        }

        // Critical path (simplified: longest chain of dependencies)
        let critical_path = self.find_critical_path(&beads, &graph);

        DependencyAnalysis {
            critical_path,
            bottlenecks,
            parallelizable: parallel_groups,
            total_dependencies: graph.len(),
        }
    }

    /// Generate a graph insight summary over every bead, not just ready ones.
    pub fn graph_insight(&self) -> GraphInsight {
        let beads = self.ledger.all_beads();
        let graph = self.ledger.dependency_graph();

        let mut by_state = std::collections::HashMap::new();
        let mut by_priority = std::collections::HashMap::new();
        let mut by_project = std::collections::HashMap::new();
        let mut connected = std::collections::HashSet::new();
        let bead_ids: std::collections::HashSet<&str> =
            beads.iter().map(|b| b.id.as_str()).collect();

        for bead in &beads {
            *by_state.entry(bead.state.to_string()).or_insert(0) += 1;
            *by_priority.entry(bead.priority.clone()).or_insert(0) += 1;
            if let Some(ref project) = bead.project_hint {
                *by_project.entry(project.clone()).or_insert(0) += 1;
            }
            for edge in &bead.typed_edges {
                // `bead` itself is real (it came from `beads`), so it always
                // counts as connected. Only credit the *target* when it
                // resolves to a real bead; a dangling/pseudo target (e.g. a
                // not-yet-hydrated dependency) would otherwise inflate
                // connected.len() and under-report orphan_count below.
                connected.insert(bead.id.clone());
                if bead_ids.contains(edge.target_id.as_str()) {
                    connected.insert(edge.target_id.clone());
                }
            }
        }

        let critical_beads: Vec<String> = beads
            .iter()
            .filter(|b| b.priority == "urgent" && b.state == BeadState::Open)
            .map(|b| b.id.clone())
            .collect();

        GraphInsight {
            total_beads: beads.len(),
            by_state,
            by_priority,
            by_project,
            edges: graph.len(),
            orphan_count: beads.len().saturating_sub(connected.len()),
            critical_beads,
        }
    }

    fn score_bead(&self, bead: &Bead, all_beads: &[Bead]) -> f64 {
        let priority_score = match bead.priority.as_str() {
            "urgent" => 1.0,
            "high" => 0.8,
            "normal" => 0.5,
            "low" => 0.2,
            _ => 0.5,
        };

        // Boost score if this bead unblocks others
        let blocking_count = all_beads
            .iter()
            .filter(|b| b.typed_edges.iter().any(|e| e.target_id == bead.id))
            .count();
        let blocking_boost = (blocking_count as f64 * 0.1).min(0.5);

        // Penalty for missing evidence
        let evidence_penalty = if bead.evidence_refs.is_empty() {
            -0.1
        } else {
            0.0
        };

        (priority_score + blocking_boost + evidence_penalty).clamp(0.0, 1.0)
    }

    fn assess_risk(&self, bead: &Bead) -> Vec<String> {
        let mut risks = Vec::new();

        if bead.evidence_refs.is_empty() {
            risks.push("No evidence references".into());
        }
        if bead.notes.is_empty() {
            risks.push("No notes — may need context".into());
        }
        if bead.customer_hint.is_none() && bead.project_hint.is_none() {
            risks.push("No project or customer hint".into());
        }

        risks
    }

    fn estimate_effort(&self, bead: &Bead) -> String {
        match bead.intent.as_str() {
            i if i.contains("review") => "Small (1-2 hours)".into(),
            i if i.contains("create") || i.contains("implement") => "Medium (4-8 hours)".into(),
            i if i.contains("migrate") || i.contains("refactor") => "Large (1-3 days)".into(),
            _ => "Unknown".into(),
        }
    }

    fn suggest_approach(&self, bead: &Bead) -> String {
        if !bead.evidence_refs.is_empty() {
            format!(
                "Review evidence ({}) first, then execute intent: {}",
                bead.evidence_refs.join(", "),
                bead.intent
            )
        } else if bead
            .notes
            .iter()
            .any(|n| n.kind == super::beads_ledger::NoteKind::Correction)
        {
            "Previous correction exists — review before proceeding".into()
        } else {
            format!("Execute: {}", bead.intent)
        }
    }

    fn find_critical_path(&self, beads: &[Bead], graph: &[DependencyEdge]) -> Vec<String> {
        // Simplified: find the longest chain of depends_on edges
        let mut chains: Vec<Vec<String>> = Vec::new();

        for bead in beads {
            let mut chain = vec![bead.id.clone()];
            let mut current = &bead.id;

            loop {
                let next = graph
                    .iter()
                    .find(|e| e.from == *current && e.edge_type == "depends_on")
                    .map(|e| e.to.clone());

                match next {
                    Some(n) if !chain.contains(&n) => {
                        chain.push(n);
                        current = chain.last().unwrap();
                    }
                    _ => break,
                }
            }

            if chain.len() > 1 {
                chains.push(chain);
            }
        }

        chains
            .into_iter()
            .max_by_key(|c| c.len())
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::super::beads_ledger::{BeadCreateParams, TypedEdge};
    use super::*;
    use std::sync::Arc;

    fn setup() -> (Arc<BeadsLedger>, BeadsViewer) {
        let ledger = Arc::new(BeadsLedger::new());
        let viewer = BeadsViewer::new(ledger.clone());

        ledger.create_bead(&BeadCreateParams {
            id: "bead-1".into(),
            source: "email".into(),
            source_ref: "MSG-1".into(),
            intent: "invoice.review".into(),
            priority: "urgent".into(),
            tags: vec!["persona-assistant".into()],
            typed_edges: vec![],
            dedupe_keys: vec![],
            evidence_refs: vec!["invoice.pdf".into()],
            project_hint: Some("finance".into()),
            customer_hint: Some("acme".into()),
        });

        ledger.create_bead(&BeadCreateParams {
            id: "bead-2".into(),
            source: "ticket".into(),
            source_ref: "TICK-1".into(),
            intent: "feature.implement".into(),
            priority: "normal".into(),
            tags: vec!["persona-assistant".into()],
            typed_edges: vec![TypedEdge {
                edge_type: "depends_on".into(),
                target_id: "bead-1".into(),
                confidence: None,
            }],
            dedupe_keys: vec![],
            evidence_refs: vec![],
            project_hint: Some("engineering".into()),
            customer_hint: None,
        });

        (ledger, viewer)
    }

    #[test]
    fn triage_returns_sorted_recommendations() {
        let (_, viewer) = setup();
        let recs = viewer.triage();
        assert_eq!(recs.len(), 2);
        assert_eq!(recs[0].bead_id, "bead-1"); // higher score
    }

    #[test]
    fn next_action_returns_top_ready() {
        let (_, viewer) = setup();
        let next = viewer.next_action();
        assert!(next.is_some());
        assert_eq!(next.unwrap().bead_id, "bead-1");
    }

    #[test]
    fn agent_brief_has_context() {
        let (_, viewer) = setup();
        let brief = viewer.agent_brief("bead-1").unwrap();
        assert_eq!(brief.bead_id, "bead-1");
        assert!(brief.context.contains("invoice.review"));
        assert!(brief.evidence.contains(&"invoice.pdf".into()));
    }

    #[test]
    fn dependency_analysis_finds_bottlenecks() {
        let (_, viewer) = setup();
        let analysis = viewer.analyze_dependencies();
        assert!(analysis.total_dependencies >= 1);
    }

    #[test]
    fn graph_insight_counts_correctly() {
        let (_, viewer) = setup();
        let insight = viewer.graph_insight();
        assert_eq!(insight.total_beads, 2);
        assert_eq!(insight.edges, 1);
    }
}
