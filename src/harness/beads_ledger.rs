//! Beads Ledger — in-process view over the real beads ledger owned by the
//! external `br` CLI (`.beads/beads.db`).
//!
//! It does not replace `br`: [`BeadsLedger::hydrate_from_br_issues`] loads
//! `br list --json` / `br dep list --json` output into this flat-bead model so
//! Rust callers (e.g. the `company_beads_insight` tool) can run triage and
//! graph analysis without shelling out per query. Mutations to the durable
//! ledger still go through `br`.
//!
//! Key invariant: **Beads stay flat. Hierarchy is tags, typed edges, filters, and saved views.**

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::{Arc, RwLock};

// ── Types ─────────────────────────────────────────────────────────────

/// A flat bead — the atomic unit of work.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Bead {
    pub id: String,
    pub schema: String,
    pub source: String,
    pub source_ref: String,
    pub intent: String,
    pub priority: String,
    pub state: BeadState,
    pub tags: Vec<String>,
    pub typed_edges: Vec<TypedEdge>,
    pub dedupe_keys: Vec<String>,
    pub evidence_refs: Vec<String>,
    pub project_hint: Option<String>,
    pub customer_hint: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub notes: Vec<BeadNote>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum BeadState {
    Open,
    InProgress,
    Blocked,
    Done,
    Cancelled,
}

/// Typed edge between beads.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TypedEdge {
    pub edge_type: String,
    pub target_id: String,
    pub confidence: Option<f64>,
}

/// A note attached to a bead.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BeadNote {
    pub id: String,
    pub author: String,
    pub content: String,
    pub timestamp: String,
    pub kind: NoteKind,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum NoteKind {
    Update,
    Correction,
    Blocker,
    Decision,
    Evidence,
}

/// Ready-work item with scoring.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ReadyWork {
    pub bead: Bead,
    pub readiness_score: f64,
    pub blocked_by: Vec<String>,
    pub unmet_conditions: Vec<String>,
    pub suggested_action: String,
}

/// Audit event for a bead mutation.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AuditEvent {
    pub timestamp: String,
    pub bead_id: String,
    pub action: String,
    pub old_value: Option<String>,
    pub new_value: Option<String>,
    pub actor: String,
}

/// Dependency graph edge.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DependencyEdge {
    pub from: String,
    pub to: String,
    pub edge_type: String,
}

// ── BeadsLedger ───────────────────────────────────────────────────────

/// The flat beads task ledger. All beads are flat nodes.
/// Hierarchy is projected from tags, typed edges, filters, and saved views.
pub struct BeadsLedger {
    beads: Arc<RwLock<BTreeMap<String, Bead>>>,
    audit_log: Arc<RwLock<Vec<AuditEvent>>>,
    saved_views: Arc<RwLock<BTreeMap<String, SavedView>>>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SavedView {
    pub name: String,
    pub filters: ViewFilters,
    pub description: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ViewFilters {
    pub states: Option<Vec<String>>,
    pub tags_include: Option<Vec<String>>,
    pub tags_exclude: Option<Vec<String>>,
    pub priority: Option<Vec<String>>,
    pub projects: Option<Vec<String>>,
}

impl Default for BeadsLedger {
    fn default() -> Self {
        Self::new()
    }
}

impl BeadsLedger {
    pub fn new() -> Self {
        let ledger = Self {
            beads: Arc::new(RwLock::new(BTreeMap::new())),
            audit_log: Arc::new(RwLock::new(Vec::new())),
            saved_views: Arc::new(RwLock::new(BTreeMap::new())),
        };
        ledger.init_default_views();
        ledger
    }

    fn init_default_views(&self) {
        let views = vec![
            SavedView {
                name: "Ready work".into(),
                filters: ViewFilters {
                    states: Some(vec!["open".into()]),
                    tags_include: None,
                    tags_exclude: Some(vec!["blocked".into()]),
                    priority: None,
                    projects: None,
                },
                description: "All open beads not blocked by dependencies".into(),
            },
            SavedView {
                name: "Needs human".into(),
                filters: ViewFilters {
                    states: Some(vec!["blocked".into()]),
                    tags_include: Some(vec!["needs-human".into()]),
                    tags_exclude: None,
                    priority: None,
                    projects: None,
                },
                description: "Beads waiting for human decision".into(),
            },
            SavedView {
                name: "Customer evidence".into(),
                filters: ViewFilters {
                    states: None,
                    tags_include: Some(vec!["customer-evidence".into()]),
                    tags_exclude: None,
                    priority: None,
                    projects: None,
                },
                description: "Beads with customer evidence references".into(),
            },
            SavedView {
                name: "TRL proof".into(),
                filters: ViewFilters {
                    states: None,
                    tags_include: Some(vec!["trl-proof".into()]),
                    tags_exclude: None,
                    priority: None,
                    projects: None,
                },
                description: "Technology readiness level evidence".into(),
            },
        ];
        let mut sv = self.saved_views.write().unwrap();
        for view in views {
            sv.insert(view.name.clone(), view);
        }
    }

    /// Create a new bead from a normalized task envelope.
    pub fn create_bead(&self, envelope: &BeadCreateParams) -> Bead {
        let now = chrono::Utc::now().to_rfc3339();
        let bead = Bead {
            id: envelope.id.clone(),
            schema: "company_os.bead.v1".into(),
            source: envelope.source.clone(),
            source_ref: envelope.source_ref.clone(),
            intent: envelope.intent.clone(),
            priority: envelope.priority.clone(),
            state: BeadState::Open,
            tags: envelope.tags.clone(),
            typed_edges: envelope.typed_edges.clone(),
            dedupe_keys: envelope.dedupe_keys.clone(),
            evidence_refs: envelope.evidence_refs.clone(),
            project_hint: envelope.project_hint.clone(),
            customer_hint: envelope.customer_hint.clone(),
            created_at: now.clone(),
            updated_at: now,
            notes: vec![],
        };

        self.record_audit(
            &bead.id,
            "created",
            None,
            Some(bead.state.to_string()),
            "system",
        );

        let mut beads = self.beads.write().unwrap();
        beads.insert(bead.id.clone(), bead.clone());
        bead
    }

    /// Transition a bead's state.
    pub fn transition(
        &self,
        bead_id: &str,
        new_state: BeadState,
        actor: &str,
    ) -> Result<Bead, String> {
        let mut beads = self.beads.write().unwrap();
        let bead = beads
            .get_mut(bead_id)
            .ok_or_else(|| format!("bead {} not found", bead_id))?;

        let old_state = bead.state.to_string();
        bead.state = new_state.clone();
        bead.updated_at = chrono::Utc::now().to_rfc3339();

        self.record_audit(
            bead_id,
            "state_change",
            Some(old_state),
            Some(new_state.to_string()),
            actor,
        );
        Ok(bead.clone())
    }

    /// Add a note to a bead.
    pub fn add_note(
        &self,
        bead_id: &str,
        author: &str,
        content: &str,
        kind: NoteKind,
    ) -> Result<BeadNote, String> {
        let mut beads = self.beads.write().unwrap();
        let bead = beads
            .get_mut(bead_id)
            .ok_or_else(|| format!("bead {} not found", bead_id))?;

        let note = BeadNote {
            id: format!("note-{}", bead.notes.len() + 1),
            author: author.to_string(),
            content: content.to_string(),
            timestamp: chrono::Utc::now().to_rfc3339(),
            kind,
        };

        bead.notes.push(note.clone());
        bead.updated_at = chrono::Utc::now().to_rfc3339();

        self.record_audit(
            bead_id,
            "note_added",
            None,
            Some(content.to_string()),
            author,
        );
        Ok(note)
    }

    /// Add a typed edge between beads.
    pub fn add_edge(&self, from_id: &str, edge_type: &str, to_id: &str) -> Result<(), String> {
        let mut beads = self.beads.write().unwrap();
        let bead = beads
            .get_mut(from_id)
            .ok_or_else(|| format!("bead {} not found", from_id))?;

        // Check for duplicate edge
        let exists = bead
            .typed_edges
            .iter()
            .any(|e| e.edge_type == edge_type && e.target_id == to_id);
        if exists {
            return Ok(());
        }

        bead.typed_edges.push(TypedEdge {
            edge_type: edge_type.to_string(),
            target_id: to_id.to_string(),
            confidence: None,
        });
        bead.updated_at = chrono::Utc::now().to_rfc3339();

        self.record_audit(
            from_id,
            "edge_added",
            None,
            Some(format!("{} -> {}", edge_type, to_id)),
            "system",
        );
        Ok(())
    }

    /// Get ready work — beads that are open and not blocked by dependencies.
    pub fn ready_work(&self) -> Vec<ReadyWork> {
        self.work_queue()
            .into_iter()
            .filter(|item| item.blocked_by.is_empty())
            .collect()
    }

    /// Get the full open work queue — every open bead, including ones blocked
    /// by dependencies (those carry `blocked_by` and a zero readiness score).
    pub fn work_queue(&self) -> Vec<ReadyWork> {
        let beads = self.beads.read().unwrap();
        let mut ready = Vec::new();

        // A `depends_on` edge points from the dependent bead to its blocker,
        // so a bead's own `depends_on` targets are its blockers. A `blocks`
        // edge instead points from the blocker to the bead it blocks, so a
        // bead's own `blocks` targets are beads it blocks, not beads that
        // block it — build the reverse index to find the actual blockers.
        let mut blockers_via_blocks: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (id, bead) in beads.iter() {
            for edge in &bead.typed_edges {
                if edge.edge_type == "blocks" {
                    blockers_via_blocks
                        .entry(edge.target_id.clone())
                        .or_default()
                        .push(id.clone());
                }
            }
        }

        for bead in beads.values() {
            if bead.state != BeadState::Open {
                continue;
            }

            // Check if blocked by dependencies
            let mut blocked_by: Vec<String> = bead
                .typed_edges
                .iter()
                .filter(|e| e.edge_type == "depends_on")
                .map(|e| e.target_id.clone())
                .collect();
            if let Some(blockers) = blockers_via_blocks.get(&bead.id) {
                blocked_by.extend(blockers.iter().cloned());
            }

            let blocking_beads: Vec<&Bead> = blocked_by
                .iter()
                .filter_map(|id| beads.get(id))
                .filter(|b| b.state != BeadState::Done && b.state != BeadState::Cancelled)
                .collect();

            if !blocking_beads.is_empty() {
                ready.push(ReadyWork {
                    bead: bead.clone(),
                    readiness_score: 0.0,
                    blocked_by: blocking_beads.iter().map(|b| b.id.clone()).collect(),
                    unmet_conditions: blocking_beads
                        .iter()
                        .map(|b| format!("blocked by: {}", b.intent))
                        .collect(),
                    suggested_action: format!(
                        "Waiting for: {}",
                        blocking_beads
                            .iter()
                            .map(|b| b.id.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                });
                continue;
            }

            // Score readiness
            let priority_score = match bead.priority.as_str() {
                "urgent" => 1.0,
                "high" => 0.8,
                "normal" => 0.5,
                "low" => 0.2,
                _ => 0.5,
            };

            let evidence_score = if bead.evidence_refs.is_empty() {
                0.0
            } else {
                0.2
            };

            ready.push(ReadyWork {
                bead: bead.clone(),
                readiness_score: priority_score + evidence_score,
                blocked_by: vec![],
                unmet_conditions: vec![],
                suggested_action: format!("Ready: {} (priority: {})", bead.intent, bead.priority),
            });
        }

        // Sort by readiness score descending
        ready.sort_by(|a, b| {
            b.readiness_score
                .partial_cmp(&a.readiness_score)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        ready
    }

    /// Get all beads matching a saved view's filters.
    pub fn query_view(&self, view_name: &str) -> Result<Vec<Bead>, String> {
        let sv = self.saved_views.read().unwrap();
        let view = sv
            .get(view_name)
            .ok_or_else(|| format!("view '{}' not found", view_name))?;
        let filters = view.filters.clone();
        drop(sv);

        let beads = self.beads.read().unwrap();
        Ok(beads
            .values()
            .filter(|b| matches_bead_filters(b, &filters))
            .cloned()
            .collect())
    }

    /// Get every bead in the ledger, regardless of state.
    pub fn all_beads(&self) -> Vec<Bead> {
        let beads = self.beads.read().unwrap();
        beads.values().cloned().collect()
    }

    /// Insert an already-shaped bead (used when hydrating from an external
    /// source such as the `br` CLI). Overwrites any bead with the same id.
    pub fn insert_bead(&self, bead: Bead) {
        self.record_audit(
            &bead.id,
            "hydrated",
            None,
            Some(bead.state.to_string()),
            &bead.source,
        );
        let mut beads = self.beads.write().unwrap();
        beads.insert(bead.id.clone(), bead);
    }

    /// Hydrate the ledger from `br list --json` output (`{"issues":[...]}` or a
    /// bare issue array), with optional `depends_on` edges per issue id.
    /// Returns the number of beads loaded.
    pub fn hydrate_from_br_issues(
        &self,
        issues_json: &serde_json::Value,
        deps_by_id: &BTreeMap<String, Vec<String>>,
    ) -> usize {
        let issues = issues_json
            .get("issues")
            .and_then(|v| v.as_array())
            .or_else(|| issues_json.as_array());
        let Some(issues) = issues else {
            return 0;
        };
        let mut loaded = 0;
        for issue in issues {
            let Some(bead) = bead_from_br_issue(issue, deps_by_id) else {
                continue;
            };
            self.insert_bead(bead);
            loaded += 1;
        }
        loaded
    }

    /// Get beads by project.
    pub fn by_project(&self, project: &str) -> Vec<Bead> {
        let beads = self.beads.read().unwrap();
        beads
            .values()
            .filter(|b| b.project_hint.as_deref() == Some(project))
            .cloned()
            .collect()
    }

    /// Get beads by tag.
    pub fn by_tag(&self, tag: &str) -> Vec<Bead> {
        let beads = self.beads.read().unwrap();
        beads
            .values()
            .filter(|b| b.tags.iter().any(|t| t == tag))
            .cloned()
            .collect()
    }

    /// Export as JSONL for br sync compatibility.
    pub fn export_jsonl(&self) -> String {
        let beads = self.beads.read().unwrap();
        beads
            .values()
            .map(|b| serde_json::to_string(b).unwrap_or_default())
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Get dependency graph edges.
    pub fn dependency_graph(&self) -> Vec<DependencyEdge> {
        let beads = self.beads.read().unwrap();
        beads
            .values()
            .flat_map(|b| {
                b.typed_edges.iter().map(move |e| DependencyEdge {
                    from: b.id.clone(),
                    to: e.target_id.clone(),
                    edge_type: e.edge_type.clone(),
                })
            })
            .collect()
    }

    /// Get audit log for a bead.
    pub fn audit_trail(&self, bead_id: &str) -> Vec<AuditEvent> {
        let log = self.audit_log.read().unwrap();
        log.iter()
            .filter(|e| e.bead_id == bead_id)
            .cloned()
            .collect()
    }

    /// Count beads by state.
    pub fn stats(&self) -> BeadStats {
        let beads = self.beads.read().unwrap();
        let mut stats = BeadStats::default();
        for bead in beads.values() {
            match bead.state {
                BeadState::Open => stats.open += 1,
                BeadState::InProgress => stats.in_progress += 1,
                BeadState::Blocked => stats.blocked += 1,
                BeadState::Done => stats.done += 1,
                BeadState::Cancelled => stats.cancelled += 1,
            }
        }
        stats.total = beads.len();
        stats
    }

    fn record_audit(
        &self,
        bead_id: &str,
        action: &str,
        old: Option<String>,
        new: Option<String>,
        actor: &str,
    ) {
        let event = AuditEvent {
            timestamp: chrono::Utc::now().to_rfc3339(),
            bead_id: bead_id.to_string(),
            action: action.to_string(),
            old_value: old,
            new_value: new,
            actor: actor.to_string(),
        };
        let mut log = self.audit_log.write().unwrap();
        log.push(event);
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BeadCreateParams {
    pub id: String,
    pub source: String,
    pub source_ref: String,
    pub intent: String,
    pub priority: String,
    pub tags: Vec<String>,
    pub typed_edges: Vec<TypedEdge>,
    pub dedupe_keys: Vec<String>,
    pub evidence_refs: Vec<String>,
    pub project_hint: Option<String>,
    pub customer_hint: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct BeadStats {
    pub total: usize,
    pub open: usize,
    pub in_progress: usize,
    pub blocked: usize,
    pub done: usize,
    pub cancelled: usize,
}

/// Map one `br` CLI issue object onto the flat bead shape.
/// Lenient by design: unknown states fall back to `Open`, priorities accept
/// both `br` integers (0-4) and label strings.
pub fn bead_from_br_issue(
    issue: &serde_json::Value,
    deps_by_id: &BTreeMap<String, Vec<String>>,
) -> Option<Bead> {
    let id = issue.get("id")?.as_str()?.trim().to_string();
    if id.is_empty() {
        return None;
    }
    let title = issue
        .get("title")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let state = match issue
        .get("status")
        .and_then(|v| v.as_str())
        .unwrap_or("open")
        .to_ascii_lowercase()
        .as_str()
    {
        "in_progress" => BeadState::InProgress,
        "blocked" => BeadState::Blocked,
        "closed" | "done" => BeadState::Done,
        "cancelled" | "canceled" | "tombstoned" => BeadState::Cancelled,
        _ => BeadState::Open,
    };
    let priority = match issue.get("priority") {
        Some(serde_json::Value::Number(n)) => match n.as_i64().unwrap_or(2) {
            0 => "urgent",
            1 => "high",
            2 => "normal",
            _ => "low",
        }
        .to_string(),
        Some(serde_json::Value::String(s)) => s.trim().to_ascii_lowercase(),
        _ => "normal".to_string(),
    };
    let tags = issue
        .get("labels")
        .and_then(|v| v.as_array())
        .map(|items| {
            items
                .iter()
                .filter_map(|v| v.as_str())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let typed_edges = deps_by_id
        .get(&id)
        .map(|targets| {
            targets
                .iter()
                .map(|target| TypedEdge {
                    edge_type: "depends_on".into(),
                    target_id: target.clone(),
                    confidence: None,
                })
                .collect()
        })
        .unwrap_or_default();
    let created_at = issue
        .get("created_at")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let updated_at = issue
        .get("updated_at")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let notes = issue
        .get("description")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|description| {
            vec![BeadNote {
                id: "note-1".into(),
                author: issue
                    .get("created_by")
                    .and_then(|v| v.as_str())
                    .unwrap_or("br")
                    .to_string(),
                content: description.to_string(),
                timestamp: created_at.clone(),
                kind: NoteKind::Update,
            }]
        })
        .unwrap_or_default();

    Some(Bead {
        id: id.clone(),
        schema: "company_os.bead.v1".into(),
        source: "beads_db".into(),
        source_ref: issue
            .get("source_repo")
            .and_then(|v| v.as_str())
            .unwrap_or(".")
            .to_string(),
        intent: title,
        priority,
        state,
        tags,
        typed_edges,
        dedupe_keys: vec![format!("br:{id}")],
        evidence_refs: vec![],
        project_hint: None,
        customer_hint: None,
        created_at,
        updated_at,
        notes,
    })
}

fn matches_bead_filters(bead: &Bead, filters: &ViewFilters) -> bool {
    if let Some(ref states) = filters.states {
        let state_str = bead.state.to_string().to_lowercase();
        if !states.iter().any(|s| s.to_lowercase() == state_str) {
            return false;
        }
    }
    if let Some(ref include) = filters.tags_include {
        if !include.iter().any(|t| bead.tags.contains(t)) {
            return false;
        }
    }
    if let Some(ref exclude) = filters.tags_exclude {
        if exclude.iter().any(|t| bead.tags.contains(t)) {
            return false;
        }
    }
    if let Some(ref priorities) = filters.priority {
        if !priorities.contains(&bead.priority) {
            return false;
        }
    }
    if let Some(ref projects) = filters.projects {
        if !projects
            .iter()
            .any(|p| bead.project_hint.as_deref() == Some(p))
        {
            return false;
        }
    }
    true
}

impl std::fmt::Display for BeadState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BeadState::Open => write!(f, "Open"),
            BeadState::InProgress => write!(f, "InProgress"),
            BeadState::Blocked => write!(f, "Blocked"),
            BeadState::Done => write!(f, "Done"),
            BeadState::Cancelled => write!(f, "Cancelled"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_ledger() -> BeadsLedger {
        BeadsLedger::new()
    }

    fn test_params(id: &str) -> BeadCreateParams {
        BeadCreateParams {
            id: id.to_string(),
            source: "email".into(),
            source_ref: "MSG-1".into(),
            intent: "invoice.review".into(),
            priority: "high".into(),
            tags: vec!["persona-assistant".into(), "project:finance".into()],
            typed_edges: vec![],
            dedupe_keys: vec!["source:email:MSG-1".into()],
            evidence_refs: vec!["invoice.pdf".into()],
            project_hint: Some("finance".into()),
            customer_hint: Some("acme".into()),
        }
    }

    #[test]
    fn create_bead_is_flat() {
        let ledger = test_ledger();
        let bead = ledger.create_bead(&test_params("bead-1"));
        assert_eq!(bead.state, BeadState::Open);
        assert!(bead.tags.contains(&"persona-assistant".into()));
    }

    #[test]
    fn transition_works() {
        let ledger = test_ledger();
        ledger.create_bead(&test_params("bead-1"));
        let bead = ledger
            .transition("bead-1", BeadState::InProgress, "agent")
            .unwrap();
        assert_eq!(bead.state, BeadState::InProgress);
    }

    #[test]
    fn ready_work_excludes_done() {
        let ledger = test_ledger();
        ledger.create_bead(&test_params("bead-1"));
        ledger.create_bead(&test_params("bead-2"));
        ledger
            .transition("bead-2", BeadState::Done, "agent")
            .unwrap();
        let ready = ledger.ready_work();
        assert_eq!(ready.len(), 1);
        assert_eq!(ready[0].bead.id, "bead-1");
    }

    #[test]
    fn work_queue_detects_blocking_and_ready_work_excludes_it() {
        let ledger = test_ledger();
        ledger.create_bead(&test_params("bead-1"));
        let mut p2 = test_params("bead-2");
        p2.typed_edges.push(TypedEdge {
            edge_type: "depends_on".into(),
            target_id: "bead-1".into(),
            confidence: None,
        });
        ledger.create_bead(&p2);

        let queue = ledger.work_queue();
        assert_eq!(queue.len(), 2);
        let blocked = queue.iter().find(|r| !r.blocked_by.is_empty()).unwrap();
        assert_eq!(blocked.blocked_by, vec!["bead-1"]);

        let ready = ledger.ready_work();
        assert_eq!(ready.len(), 1);
        assert_eq!(ready[0].bead.id, "bead-1");
        assert!(ready[0].blocked_by.is_empty());
    }

    #[test]
    fn hydrate_from_br_issue_json_maps_fields() {
        let ledger = test_ledger();
        let issues = serde_json::json!({
            "issues": [
                {
                    "id": "hsm-1",
                    "title": "Wire br ready into evidence packs",
                    "description": "Use the real br CLI.",
                    "status": "open",
                    "priority": 1,
                    "labels": ["beads", "company-os"],
                    "created_at": "2026-06-13T03:11:43Z",
                    "created_by": "cno",
                    "updated_at": "2026-06-13T03:11:43Z",
                    "source_repo": "."
                },
                {
                    "id": "hsm-2",
                    "title": "Closed item",
                    "status": "closed",
                    "priority": 0
                }
            ]
        });
        let mut deps = BTreeMap::new();
        deps.insert("hsm-2".to_string(), vec!["hsm-1".to_string()]);

        let loaded = ledger.hydrate_from_br_issues(&issues, &deps);
        assert_eq!(loaded, 2);

        let all = ledger.all_beads();
        assert_eq!(all.len(), 2);
        let open = all.iter().find(|b| b.id == "hsm-1").unwrap();
        assert_eq!(open.state, BeadState::Open);
        assert_eq!(open.priority, "high");
        assert_eq!(open.intent, "Wire br ready into evidence packs");
        assert!(open.tags.contains(&"beads".to_string()));
        assert_eq!(open.notes.len(), 1);
        assert_eq!(open.dedupe_keys, vec!["br:hsm-1".to_string()]);

        let closed = all.iter().find(|b| b.id == "hsm-2").unwrap();
        assert_eq!(closed.state, BeadState::Done);
        assert_eq!(closed.priority, "urgent");
        assert_eq!(closed.typed_edges.len(), 1);
        assert_eq!(closed.typed_edges[0].target_id, "hsm-1");

        // Closed bead never shows up as ready work.
        let ready = ledger.ready_work();
        assert_eq!(ready.len(), 1);
        assert_eq!(ready[0].bead.id, "hsm-1");
    }

    #[test]
    fn add_note_works() {
        let ledger = test_ledger();
        ledger.create_bead(&test_params("bead-1"));
        let note = ledger
            .add_note("bead-1", "alice", "Updated requirements", NoteKind::Update)
            .unwrap();
        assert_eq!(note.author, "alice");
    }

    #[test]
    fn dependency_graph() {
        let ledger = test_ledger();
        ledger.create_bead(&test_params("bead-1"));
        let mut p2 = test_params("bead-2");
        p2.typed_edges.push(TypedEdge {
            edge_type: "blocks".into(),
            target_id: "bead-1".into(),
            confidence: None,
        });
        ledger.create_bead(&p2);
        let graph = ledger.dependency_graph();
        assert_eq!(graph.len(), 1);
        assert_eq!(graph[0].edge_type, "blocks");
    }

    #[test]
    fn stats_count_correctly() {
        let ledger = test_ledger();
        ledger.create_bead(&test_params("bead-1"));
        ledger.create_bead(&test_params("bead-2"));
        ledger
            .transition("bead-1", BeadState::Done, "agent")
            .unwrap();
        let stats = ledger.stats();
        assert_eq!(stats.total, 2);
        assert_eq!(stats.done, 1);
        assert_eq!(stats.open, 1);
    }

    #[test]
    fn export_jsonl_is_valid() {
        let ledger = test_ledger();
        ledger.create_bead(&test_params("bead-1"));
        let jsonl = ledger.export_jsonl();
        assert!(jsonl.contains("bead-1"));
        let parsed: Bead = serde_json::from_str(jsonl.lines().next().unwrap()).unwrap();
        assert_eq!(parsed.id, "bead-1");
    }

    #[test]
    fn query_view_ready_work() {
        let ledger = test_ledger();
        ledger.create_bead(&test_params("bead-1"));
        let ready = ledger.query_view("Ready work").unwrap();
        assert_eq!(ready.len(), 1);
    }
}
