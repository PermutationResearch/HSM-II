//! Memory consolidation candidate selection: which groups of memories are
//! worth asking a model to consolidate, decided without a model.
//!
//! Bead: `hsm-memory-consolidation-worker-vlce`. Design:
//! `docs/plans/2026-10-01-memory-consolidation.md`.
//!
//! This is the pure layer. The root crate's `company_os::memory_consolidation`
//! loads memory rows, turns the selected groups into tasks, and submits drafts
//! through `memory_arbitrator::consolidate_memory`, whose admission check and
//! quarantine stay the verification gate.
//!
//! Rules, and the research they follow:
//!
//! * **Cheap signals first.** Groups come from keys the ledger already has
//!   (entity key, else context key), and only groups that received something
//!   new since the last run are selected. Recurrence-gated extraction cut
//!   construction tokens by up to 87% in RecMem (ACL 2026 Findings).
//! * **No summaries of summaries.** A memory that is itself a consolidation is
//!   never a parent. Repeated summarization drifts (SSGM, 2026); a group is
//!   always consolidated from first-generation memories.
//! * **Scopes never mix.** Private agent memory and project memory are grouped
//!   only with memory of the same scope, agent and project.
//! * **Bounded.** 2..=64 parents per group (the arbitrator's lineage bounds)
//!   and a per-run cap on groups.

use std::collections::BTreeMap;

use sha2::{Digest, Sha256};

/// The arbitrator accepts 2..=64 consolidation parents.
pub const MIN_PARENTS: usize = 2;
pub const MAX_PARENTS: usize = 64;

/// One latest memory row, reduced to what selection needs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemoryNode {
    pub id: String,
    /// `scope`, agent and project identity; groups never cross it.
    pub scope_key: String,
    /// `entity:<type>:<id>`, else `context:<key>`; `None` is never grouped.
    pub group_key: Option<String>,
    pub created_at_unix: i64,
    /// Derived from other memories (a consolidation). Never a parent.
    pub is_consolidation: bool,
}

/// Group key for a memory row: the entity key when both parts are present,
/// else the context key. Blank parts do not count.
pub fn group_key(
    entity_type: Option<&str>,
    entity_id: Option<&str>,
    context_key: Option<&str>,
) -> Option<String> {
    fn clean(value: Option<&str>) -> Option<&str> {
        value.map(str::trim).filter(|v| !v.is_empty())
    }
    match (clean(entity_type), clean(entity_id)) {
        (Some(kind), Some(id)) => Some(format!("entity:{kind}:{id}")),
        _ => clean(context_key).map(|key| format!("context:{key}")),
    }
}

/// Scope identity: memory is only grouped with memory it could already be
/// read alongside.
pub fn scope_key(scope: &str, company_agent_id: Option<&str>, project_id: Option<&str>) -> String {
    format!(
        "{}|agent:{}|project:{}",
        scope.trim(),
        company_agent_id.unwrap_or("-"),
        project_id.unwrap_or("-")
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SelectionPolicy {
    pub max_groups: usize,
}

/// One group worth consolidating.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CandidateGroup {
    pub scope_key: String,
    pub group_key: String,
    /// Sorted, de-duplicated, `MIN_PARENTS..=MAX_PARENTS` long.
    pub parent_ids: Vec<String>,
    /// Stable identity of the parent set; the idempotency key.
    pub parent_set_hash: String,
    /// Members created after `since`.
    pub new_members: usize,
}

/// Hash of a parent set, independent of input order and duplicates.
pub fn parent_set_hash<I, S>(ids: I) -> String
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut ids: Vec<String> = ids.into_iter().map(|s| s.as_ref().to_string()).collect();
    ids.sort_unstable();
    ids.dedup();
    let mut hasher = Sha256::new();
    hasher.update(b"hsm.memory-consolidation.parent-set.v1");
    for id in &ids {
        hasher.update([0u8]);
        hasher.update(id.as_bytes());
    }
    let mut out = String::from("sha256:");
    for byte in hasher.finalize() {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

/// Select candidate groups from the latest memories.
///
/// A group qualifies when it has at least [`MIN_PARENTS`] first-generation
/// members and at least one member created after `since_unix`. Large groups
/// keep their [`MAX_PARENTS`] most recent members. Groups are ordered by new
/// members, then size, then key, and cut to `policy.max_groups`.
pub fn select_groups(
    nodes: &[MemoryNode],
    since_unix: i64,
    policy: SelectionPolicy,
) -> Vec<CandidateGroup> {
    let mut groups: BTreeMap<(String, String), Vec<&MemoryNode>> = BTreeMap::new();
    for node in nodes {
        if node.is_consolidation {
            continue;
        }
        let Some(key) = node.group_key.as_ref() else {
            continue;
        };
        groups
            .entry((node.scope_key.clone(), key.clone()))
            .or_default()
            .push(node);
    }
    let mut selected: Vec<CandidateGroup> = groups
        .into_iter()
        .filter_map(|((scope_key, group_key), mut members)| {
            members.sort_by(|a, b| {
                b.created_at_unix
                    .cmp(&a.created_at_unix)
                    .then_with(|| a.id.cmp(&b.id))
            });
            members.dedup_by(|a, b| a.id == b.id);
            members.truncate(MAX_PARENTS);
            if members.len() < MIN_PARENTS {
                return None;
            }
            let new_members = members
                .iter()
                .filter(|m| m.created_at_unix > since_unix)
                .count();
            if new_members == 0 {
                return None;
            }
            let mut parent_ids: Vec<String> = members.iter().map(|m| m.id.clone()).collect();
            parent_ids.sort_unstable();
            Some(CandidateGroup {
                parent_set_hash: parent_set_hash(&parent_ids),
                scope_key,
                group_key,
                parent_ids,
                new_members,
            })
        })
        .collect();
    selected.sort_by(|a, b| {
        b.new_members
            .cmp(&a.new_members)
            .then_with(|| b.parent_ids.len().cmp(&a.parent_ids.len()))
            .then_with(|| a.group_key.cmp(&b.group_key))
            .then_with(|| a.scope_key.cmp(&b.scope_key))
    });
    selected.truncate(policy.max_groups);
    selected
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHARED: &str = "shared|agent:-|project:-";

    fn node(id: &str, key: Option<&str>, at: i64) -> MemoryNode {
        MemoryNode {
            id: id.into(),
            scope_key: SHARED.into(),
            group_key: key.map(Into::into),
            created_at_unix: at,
            is_consolidation: false,
        }
    }

    const POLICY: SelectionPolicy = SelectionPolicy { max_groups: 10 };

    #[test]
    fn group_key_prefers_entity_then_context() {
        assert_eq!(
            group_key(Some("customer"), Some("acme"), Some("billing")).as_deref(),
            Some("entity:customer:acme")
        );
        assert_eq!(
            group_key(Some("customer"), Some("  "), Some("billing")).as_deref(),
            Some("context:billing")
        );
        assert_eq!(group_key(None, None, Some(" ")), None);
    }

    #[test]
    fn selects_groups_with_new_material_only() {
        let nodes = vec![
            node("a1", Some("context:billing"), 100),
            node("a2", Some("context:billing"), 200),
            node("b1", Some("context:hiring"), 50),
            node("b2", Some("context:hiring"), 60),
            node("c1", None, 300),
            node("c2", None, 300),
        ];
        let groups = select_groups(&nodes, 150, POLICY);
        assert_eq!(groups.len(), 1, "hiring has nothing new; ungrouped rows are skipped");
        assert_eq!(groups[0].group_key, "context:billing");
        assert_eq!(groups[0].parent_ids, vec!["a1", "a2"]);
        assert_eq!(groups[0].new_members, 1);
    }

    #[test]
    fn single_member_groups_are_not_candidates() {
        let nodes = vec![node("a1", Some("context:billing"), 200)];
        assert!(select_groups(&nodes, 0, POLICY).is_empty());
    }

    #[test]
    fn consolidations_are_never_parents() {
        let mut summary = node("s1", Some("context:billing"), 300);
        summary.is_consolidation = true;
        let nodes = vec![summary, node("a1", Some("context:billing"), 200)];
        assert!(
            select_groups(&nodes, 0, POLICY).is_empty(),
            "a summary plus one fact must not form a group"
        );
    }

    #[test]
    fn scopes_never_mix() {
        let mut private = node("p1", Some("context:billing"), 200);
        private.scope_key = "agent|agent:x|project:-".into();
        let nodes = vec![private, node("a1", Some("context:billing"), 200)];
        assert!(select_groups(&nodes, 0, POLICY).is_empty());
    }

    #[test]
    fn large_groups_keep_the_most_recent_members() {
        let nodes: Vec<MemoryNode> = (0..70)
            .map(|i| node(&format!("m{i:02}"), Some("context:ops"), i))
            .collect();
        let groups = select_groups(&nodes, 0, POLICY);
        assert_eq!(groups[0].parent_ids.len(), MAX_PARENTS);
        assert!(!groups[0].parent_ids.contains(&"m00".to_string()), "oldest dropped");
        assert!(groups[0].parent_ids.contains(&"m69".to_string()));
    }

    #[test]
    fn cap_and_order_prefer_groups_with_more_new_material() {
        let nodes = vec![
            node("a1", Some("context:a"), 10),
            node("a2", Some("context:a"), 200),
            node("b1", Some("context:b"), 200),
            node("b2", Some("context:b"), 201),
        ];
        let groups = select_groups(&nodes, 100, SelectionPolicy { max_groups: 1 });
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].group_key, "context:b");
    }

    #[test]
    fn parent_set_hash_is_order_independent_and_matches_selection() {
        assert_eq!(parent_set_hash(["b", "a"]), parent_set_hash(["a", "b", "a"]));
        assert_ne!(parent_set_hash(["ab"]), parent_set_hash(["a", "b"]));
        let nodes = vec![
            node("z", Some("context:k"), 5),
            node("y", Some("context:k"), 6),
        ];
        let group = &select_groups(&nodes, 0, POLICY)[0];
        assert_eq!(group.parent_set_hash, parent_set_hash(["y", "z"]));
    }
}
