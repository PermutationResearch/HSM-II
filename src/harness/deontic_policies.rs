//! Deontic Policies — formal logic for agent governance.
//!
//! Based on Deontic Policies (2026.19464): agents must be constrained by
//! formal logic (permit/prohibit/obligate/waive), not just implicit trust.
//! Policies are evaluated OUTSIDE the LLM, making them deterministic and auditable.

use super::executable_memory::RuleSource;
use serde::{Deserialize, Serialize};

// ── Deontic Types ──────────────────────────────────────────────────────

/// A deontic policy rule.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DeonticRule {
    /// Unique rule identifier.
    pub id: String,
    /// Human-readable name.
    pub name: String,
    /// The deontic operator.
    pub operator: DeonticOperator,
    /// Who this applies to (agent ID, role, or "all").
    pub subject: String,
    /// What action this applies to.
    pub action: String,
    /// Conditions under which this rule applies.
    pub conditions: Vec<String>,
    /// Priority (for conflict resolution).
    pub priority: i32,
    /// Whether this rule is active.
    pub active: bool,
    /// Source of this rule.
    pub source: RuleSource,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum DeonticOperator {
    /// Permission: the subject IS ALLOWED to perform the action.
    Permit,
    /// Prohibition: the subject is NOT ALLOWED to perform the action.
    Prohibit,
    /// Obligation: the subject MUST perform the action.
    Obligate,
    /// Waiver: a standing prohibition or obligation is lifted.
    Waiver,
    /// Dispensation: an exception granted under specific circumstances.
    Dispensation,
}

// ── Deontic Engine ─────────────────────────────────────────────────────

/// The deontic policy engine — evaluates policies outside the LLM.
pub struct DeonticEngine {
    /// All registered policies.
    policies: Vec<DeonticRule>,
    /// Conflict resolution strategy.
    conflict_resolution: ConflictResolution,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum ConflictResolution {
    /// Strictest wins (most restrictive policy applies).
    Strictest,
    /// Most specific wins (most specific subject/action match).
    MostSpecific,
    /// Highest priority wins.
    HighestPriority,
    /// Most recent wins.
    MostRecent,
}

impl DeonticEngine {
    pub fn new(conflict_resolution: ConflictResolution) -> Self {
        Self {
            policies: Vec::new(),
            conflict_resolution,
        }
    }

    /// Register a new policy.
    pub fn register_policy(&mut self, rule: DeonticRule) {
        self.policies.push(rule);
    }

    /// Evaluate whether an action is permitted for a subject.
    pub fn evaluate(&self, subject: &str, action: &str) -> DeonticDecision {
        let mut permits = Vec::new();
        let mut prohibitions = Vec::new();
        let mut obligations = Vec::new();
        let mut waivers = Vec::new();
        let mut matching_rules = Vec::new();

        for policy in &self.policies {
            if !policy.active {
                continue;
            }

            // Check if this policy applies to the subject
            let subject_matches = policy.subject == "all" || policy.subject == subject;
            if !subject_matches {
                continue;
            }

            // Check if this policy applies to the action
            let action_matches = policy.action == "*" || policy.action == action;
            if !action_matches {
                continue;
            }

            matching_rules.push(policy.clone());
            match policy.operator {
                DeonticOperator::Permit => permits.push(policy.clone()),
                DeonticOperator::Prohibit => prohibitions.push(policy.clone()),
                DeonticOperator::Obligate => obligations.push(policy.clone()),
                DeonticOperator::Waiver => waivers.push(policy.clone()),
                DeonticOperator::Dispensation => waivers.push(policy.clone()),
            }
        }

        // Apply conflict resolution
        self.resolve_conflicts(
            subject,
            action,
            &permits,
            &prohibitions,
            &obligations,
            &waivers,
            &matching_rules,
        )
    }

    /// Score how specific a rule's subject/action match is against the given
    /// subject/action: an exact (non-wildcard) match on each axis is more
    /// specific than a wildcard ("all"/"*") match. Used by `MostSpecific`.
    fn specificity(rule: &DeonticRule, subject: &str, action: &str) -> u8 {
        let subject_specific = u8::from(rule.subject != "all" && rule.subject == subject);
        let action_specific = u8::from(rule.action != "*" && rule.action == action);
        subject_specific * 2 + action_specific
    }

    /// Pick the rule that governs a non-empty set of matching rules, per the
    /// engine's configured conflict resolution strategy.
    fn resolve_winner<'a>(
        &self,
        rules: &'a [DeonticRule],
        subject: &str,
        action: &str,
    ) -> &'a DeonticRule {
        match self.conflict_resolution {
            ConflictResolution::Strictest => rules.iter().min_by_key(|r| r.priority).unwrap(),
            ConflictResolution::MostSpecific => rules
                .iter()
                .max_by_key(|r| (Self::specificity(r, subject, action), r.priority))
                .unwrap(),
            ConflictResolution::HighestPriority => {
                rules.iter().max_by_key(|r| r.priority).unwrap()
            }
            ConflictResolution::MostRecent => rules.last().unwrap(),
        }
    }

    fn waiver_overrides(
        &self,
        waiver: &DeonticRule,
        prohibition: &DeonticRule,
        subject: &str,
        action: &str,
        matching_rules: &[DeonticRule],
    ) -> bool {
        match self.conflict_resolution {
            // A prohibition is more restrictive than a waiver.
            ConflictResolution::Strictest => false,
            ConflictResolution::MostSpecific => {
                let waiver_specificity = Self::specificity(waiver, subject, action);
                let prohibition_specificity = Self::specificity(prohibition, subject, action);
                waiver_specificity > prohibition_specificity
                    || (waiver_specificity == prohibition_specificity
                        && waiver.priority > prohibition.priority)
            }
            ConflictResolution::HighestPriority => waiver.priority > prohibition.priority,
            ConflictResolution::MostRecent => {
                let waiver_position = matching_rules
                    .iter()
                    .rposition(|rule| rule.id == waiver.id);
                let prohibition_position = matching_rules
                    .iter()
                    .rposition(|rule| rule.id == prohibition.id);
                matches!((waiver_position, prohibition_position), (Some(w), Some(p)) if w > p)
            }
        }
    }

    fn resolve_conflicts(
        &self,
        subject: &str,
        action: &str,
        permits: &[DeonticRule],
        prohibitions: &[DeonticRule],
        obligations: &[DeonticRule],
        waivers: &[DeonticRule],
        matching_rules: &[DeonticRule],
    ) -> DeonticDecision {
        // Determine which prohibition (if any) governs under the configured
        // conflict resolution strategy, so a waiver can be weighed against it
        // instead of unconditionally short-circuiting every prohibition.
        let prohibition_winner = if prohibitions.is_empty() {
            None
        } else {
            Some(self.resolve_winner(prohibitions, subject, action))
        };

        // A waiver overrides a competing prohibition only when the waiver's
        // own priority is at least as high as the governing prohibition's
        // priority; a lower-priority waiver no longer silently defeats a
        // higher-priority prohibition. A waiver with no competing
        // prohibition always grants.
        if !waivers.is_empty() {
            let waiver_winner = self.resolve_winner(waivers, subject, action);
            let overrides = prohibition_winner
                .map(|rule| {
                    self.waiver_overrides(
                        waiver_winner,
                        rule,
                        subject,
                        action,
                        matching_rules,
                    )
                })
                .unwrap_or(true);
            if overrides {
                return DeonticDecision {
                    permitted: true,
                    reason: format!(
                        "Waiver/dispensation granted for '{}' by '{}'",
                        action, subject
                    ),
                    active_rules: waivers.iter().map(|r| r.id.clone()).collect(),
                    obligations: vec![],
                };
            }
        }

        // If there are prohibitions and no overriding waiver, the action is not permitted
        if let Some(rule) = prohibition_winner {
            return DeonticDecision {
                permitted: false,
                reason: format!("Prohibited by rule '{}': {}", rule.name, rule.action),
                active_rules: prohibitions.iter().map(|r| r.id.clone()).collect(),
                obligations: vec![],
            };
        }

        // If there are permits and no prohibitions, the action is permitted
        if !permits.is_empty() {
            return DeonticDecision {
                permitted: true,
                reason: format!("Permitted by {} rule(s) for '{}'", permits.len(), action),
                active_rules: permits.iter().map(|r| r.id.clone()).collect(),
                obligations: obligations.iter().map(|r| r.id.clone()).collect(),
            };
        }

        // No explicit permit or prohibit — default to deny (closed-world assumption)
        DeonticDecision {
            permitted: false,
            reason: format!(
                "No rule permits '{}' for '{}' (closed-world assumption: deny by default)",
                action, subject
            ),
            active_rules: vec![],
            obligations: obligations.iter().map(|r| r.id.clone()).collect(),
        }
    }

    /// Get all active policies.
    pub fn policies(&self) -> &[DeonticRule] {
        &self.policies
    }
}

/// Result of a deontic evaluation.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DeonticDecision {
    pub permitted: bool,
    pub reason: String,
    pub active_rules: Vec<String>,
    pub obligations: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn permit_allows_action() {
        let mut engine = DeonticEngine::new(ConflictResolution::Strictest);
        engine.register_policy(DeonticRule {
            id: "p1".into(),
            name: "Allow read".into(),
            operator: DeonticOperator::Permit,
            subject: "all".into(),
            action: "read".into(),
            conditions: vec![],
            priority: 1,
            active: true,
            source: RuleSource::Manual,
        });

        let decision = engine.evaluate("agent-1", "read");
        assert!(decision.permitted);
    }

    #[test]
    fn prohibit_blocks_action() {
        let mut engine = DeonticEngine::new(ConflictResolution::Strictest);
        engine.register_policy(DeonticRule {
            id: "p1".into(),
            name: "Deny bash".into(),
            operator: DeonticOperator::Prohibit,
            subject: "all".into(),
            action: "bash".into(),
            conditions: vec![],
            priority: 1,
            active: true,
            source: RuleSource::Manual,
        });

        let decision = engine.evaluate("agent-1", "bash");
        assert!(!decision.permitted);
    }

    #[test]
    fn waiver_overrides_prohibition() {
        let mut engine = DeonticEngine::new(ConflictResolution::Strictest);
        engine.register_policy(DeonticRule {
            id: "p1".into(),
            name: "Deny bash".into(),
            operator: DeonticOperator::Prohibit,
            subject: "all".into(),
            action: "bash".into(),
            conditions: vec![],
            priority: 1,
            active: true,
            source: RuleSource::Manual,
        });
        engine.register_policy(DeonticRule {
            id: "w1".into(),
            name: "Waive for admin".into(),
            operator: DeonticOperator::Waiver,
            subject: "admin".into(),
            action: "bash".into(),
            conditions: vec![],
            priority: 10,
            active: true,
            source: RuleSource::Manual,
        });

        let decision = engine.evaluate("admin", "bash");
        assert!(decision.permitted);
    }

    #[test]
    fn closed_world_assumption() {
        let engine = DeonticEngine::new(ConflictResolution::Strictest);
        let decision = engine.evaluate("agent-1", "unknown_action");
        assert!(!decision.permitted); // Deny by default
    }

    #[test]
    fn inactive_rules_ignored() {
        let mut engine = DeonticEngine::new(ConflictResolution::Strictest);
        engine.register_policy(DeonticRule {
            id: "p1".into(),
            name: "Disabled rule".into(),
            operator: DeonticOperator::Permit,
            subject: "all".into(),
            action: "read".into(),
            conditions: vec![],
            priority: 1,
            active: false, // Disabled
            source: RuleSource::Manual,
        });

        let decision = engine.evaluate("agent-1", "read");
        assert!(!decision.permitted); // Closed-world: no active permit = deny
    }
}
