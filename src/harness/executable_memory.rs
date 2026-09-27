//! Executable Memory Rules — typed objects + functions that execute.
//!
//! Based on UaC (2606.16707): User memory should be executable — typed
//! objects hold state and functions encode rules that govern it.
//! Storing a fact and acting on it happen in one medium an interpreter can run.
//!
//! Unlike HybridMemory (retrieval-based), MemoryRules execute deterministically
//! when new facts arrive, enabling proactive alerts and rule enforcement.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

// ── Memory Rules ───────────────────────────────────────────────────────

/// An executable rule that fires when conditions are met.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MemoryRule {
    /// Unique rule identifier.
    pub id: String,
    /// Human-readable name.
    pub name: String,
    /// Description of what this rule does.
    pub description: String,
    /// Conditions that must all be true for this rule to fire.
    pub conditions: Vec<Condition>,
    /// Actions to take when the rule fires.
    pub actions: Vec<Action>,
    /// Priority (higher = fires first).
    pub priority: i32,
    /// Whether this rule is currently active.
    pub active: bool,
    /// Source of this rule (user correction, inferred, manual).
    pub source: RuleSource,
    /// When this rule was last fired.
    pub last_fired_ms: Option<u64>,
    /// How many times this rule has fired.
    pub fire_count: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum RuleSource {
    UserCorrection,
    Inferred,
    Manual,
    SystemGenerated,
}

/// A condition that must be true for a rule to fire.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Condition {
    /// The fact key to check (e.g., "experiment_gate", "table_name").
    pub fact_key: String,
    /// How to match the fact value.
    pub matcher: Matcher,
    /// Optional additional context for the condition.
    pub context: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Matcher {
    /// Exact match.
    Equals(String),
    /// Contains substring.
    Contains(String),
    /// Regex match.
    Matches(String),
    /// Greater than (numeric comparison).
    GreaterThan(f64),
    /// Less than (numeric comparison).
    LessThan(f64),
    /// Exists (key is present with any value).
    Exists,
    /// Not exists (key is absent).
    NotExists,
}

/// An action to take when a rule fires.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Action {
    /// The action type.
    pub action_type: ActionType,
    /// Parameters for the action.
    pub params: HashMap<String, String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum ActionType {
    /// Add a fact to memory.
    AddFact,
    /// Remove a fact from memory.
    RemoveFact,
    /// Set a constraint on the current task.
    SetConstraint,
    /// Modify a filter (e.g., "use experiment_gate instead of experiment_name").
    ModifyFilter,
    /// Log a warning.
    LogWarning,
    /// Send a notification to the user.
    NotifyUser,
    /// Execute a custom function.
    Custom(String),
}

// ── Rule Engine ────────────────────────────────────────────────────────

/// The executable memory rule engine.
pub struct MemoryRuleEngine {
    /// All registered rules.
    rules: Vec<MemoryRule>,
    /// Current facts (key → value).
    facts: HashMap<String, String>,
    /// History of rule firings.
    firings: Vec<RuleFiring>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RuleFiring {
    pub rule_id: String,
    pub rule_name: String,
    pub timestamp_ms: u64,
    pub matched_conditions: Vec<String>,
    pub actions_taken: Vec<String>,
}

impl Default for MemoryRuleEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl MemoryRuleEngine {
    pub fn new() -> Self {
        Self {
            rules: Vec::new(),
            facts: HashMap::new(),
            firings: Vec::new(),
        }
    }

    /// Register a new rule.
    pub fn register_rule(&mut self, rule: MemoryRule) {
        self.rules.push(rule);
    }

    /// Add or update a fact.
    pub fn set_fact(&mut self, key: &str, value: &str) {
        self.facts.insert(key.to_string(), value.to_string());
    }

    /// Remove a fact.
    pub fn remove_fact(&mut self, key: &str) {
        self.facts.remove(key);
    }

    /// Get a fact value.
    pub fn get_fact(&self, key: &str) -> Option<&str> {
        self.facts.get(key).map(|s| s.as_str())
    }

    /// Evaluate all rules against current facts and execute matching ones.
    pub fn evaluate(&mut self) -> Vec<RuleFiring> {
        let mut firings = Vec::new();

        // Collect rule IDs, conditions, and priority first (immutable borrow)
        let mut active_rules: Vec<(String, Vec<Condition>, Vec<Action>, String, i32)> = self
            .rules
            .iter()
            .filter(|r| r.active)
            .map(|r| {
                (
                    r.id.clone(),
                    r.conditions.clone(),
                    r.actions.clone(),
                    r.name.clone(),
                    r.priority,
                )
            })
            .collect();

        // Sort by priority (higher first); `sort_by_key` is stable, so rules
        // with equal priority keep their registration order.
        active_rules.sort_by_key(|(_, _, _, _, priority)| std::cmp::Reverse(*priority));

        for (rule_id, conditions, actions, rule_name, _priority) in active_rules {
            if self.evaluate_conditions(&conditions) {
                let mut actions_taken = Vec::new();
                for action in &actions {
                    let result = self.execute_action(action);
                    actions_taken.push(result);
                }

                let firing = RuleFiring {
                    rule_id: rule_id.clone(),
                    rule_name,
                    timestamp_ms: now_millis(),
                    matched_conditions: conditions
                        .iter()
                        .map(|c| format!("{} {:?}", c.fact_key, c.matcher))
                        .collect(),
                    actions_taken,
                };

                // Update rule stats (now safe — no borrow conflict)
                if let Some(r) = self.rules.iter_mut().find(|r| r.id == rule_id) {
                    r.last_fired_ms = Some(now_millis());
                    r.fire_count += 1;
                }

                firings.push(firing);
            }
        }

        self.firings.extend(firings.clone());
        firings
    }

    fn evaluate_conditions(&self, conditions: &[Condition]) -> bool {
        conditions.iter().all(|c| self.evaluate_condition(c))
    }

    fn evaluate_condition(&self, condition: &Condition) -> bool {
        let fact_value = self.facts.get(&condition.fact_key).map(|s| s.as_str());

        match &condition.matcher {
            Matcher::Equals(expected) => {
                fact_value.map(|v| v == expected.as_str()).unwrap_or(false)
            }
            Matcher::Contains(substring) => fact_value
                .map(|v| v.contains(substring.as_str()))
                .unwrap_or(false),
            Matcher::Matches(pattern) => {
                if let Some(value) = fact_value {
                    regex::Regex::new(pattern)
                        .ok()
                        .map(|re| re.is_match(value))
                        .unwrap_or(false)
                } else {
                    false
                }
            }
            Matcher::GreaterThan(threshold) => fact_value
                .and_then(|v| v.parse::<f64>().ok())
                .map(|v| v > *threshold)
                .unwrap_or(false),
            Matcher::LessThan(threshold) => fact_value
                .and_then(|v| v.parse::<f64>().ok())
                .map(|v| v < *threshold)
                .unwrap_or(false),
            Matcher::Exists => fact_value.is_some(),
            Matcher::NotExists => fact_value.is_none(),
        }
    }

    fn execute_action(&mut self, action: &Action) -> String {
        match &action.action_type {
            ActionType::AddFact => {
                if let (Some(key), Some(value)) =
                    (action.params.get("key"), action.params.get("value"))
                {
                    self.facts.insert(key.clone(), value.clone());
                    format!("Added fact: {} = {}", key, value)
                } else {
                    "AddFact: missing key or value".into()
                }
            }
            ActionType::RemoveFact => {
                if let Some(key) = action.params.get("key") {
                    self.facts.remove(key);
                    format!("Removed fact: {}", key)
                } else {
                    "RemoveFact: missing key".into()
                }
            }
            ActionType::SetConstraint => {
                if let (Some(key), Some(value)) =
                    (action.params.get("constraint"), action.params.get("value"))
                {
                    format!("Constraint set: {} = {}", key, value)
                } else {
                    "SetConstraint: missing constraint or value".into()
                }
            }
            ActionType::ModifyFilter => {
                if let (Some(field), Some(replacement)) =
                    (action.params.get("field"), action.params.get("replacement"))
                {
                    format!("Filter modified: use {} = {}", field, replacement)
                } else {
                    "ModifyFilter: missing field or replacement".into()
                }
            }
            ActionType::LogWarning => {
                let msg = action
                    .params
                    .get("message")
                    .map(|s| s.as_str())
                    .unwrap_or("warning");
                format!("WARNING: {}", msg)
            }
            ActionType::NotifyUser => {
                let msg = action
                    .params
                    .get("message")
                    .map(|s| s.as_str())
                    .unwrap_or("notification");
                format!("NOTIFY: {}", msg)
            }
            ActionType::Custom(name) => {
                format!("Custom action '{}' executed", name)
            }
        }
    }

    /// Get all registered rules.
    pub fn rules(&self) -> &[MemoryRule] {
        &self.rules
    }

    /// Get all rule firings.
    pub fn firings(&self) -> &[RuleFiring] {
        &self.firings
    }

    /// Get current facts.
    pub fn facts(&self) -> &HashMap<String, String> {
        &self.facts
    }
}

fn now_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rule_fires_on_matching_condition() {
        let mut engine = MemoryRuleEngine::new();
        engine.set_fact("experiment_gate", "exp_12345");
        engine.register_rule(MemoryRule {
            id: "r1".into(),
            name: "Filter Rule".into(),
            description: "Use experiment_gate for filtering".into(),
            conditions: vec![Condition {
                fact_key: "experiment_gate".into(),
                matcher: Matcher::Exists,
                context: None,
            }],
            actions: vec![Action {
                action_type: ActionType::ModifyFilter,
                params: HashMap::from([
                    ("field".into(), "experiment_gate".into()),
                    ("replacement".into(), "exp_12345".into()),
                ]),
            }],
            priority: 10,
            active: true,
            source: RuleSource::UserCorrection,
            last_fired_ms: None,
            fire_count: 0,
        });

        let firings = engine.evaluate();
        assert_eq!(firings.len(), 1);
        assert_eq!(firings[0].rule_name, "Filter Rule");
    }

    #[test]
    fn rule_does_not_fire_when_condition_unmet() {
        let mut engine = MemoryRuleEngine::new();
        // No experiment_gate fact set
        engine.register_rule(MemoryRule {
            id: "r1".into(),
            name: "Filter Rule".into(),
            description: "test".into(),
            conditions: vec![Condition {
                fact_key: "experiment_gate".into(),
                matcher: Matcher::Exists,
                context: None,
            }],
            actions: vec![],
            priority: 10,
            active: true,
            source: RuleSource::Manual,
            last_fired_ms: None,
            fire_count: 0,
        });

        let firings = engine.evaluate();
        assert!(firings.is_empty());
    }

    #[test]
    fn add_fact_action_works() {
        let mut engine = MemoryRuleEngine::new();
        engine.register_rule(MemoryRule {
            id: "r1".into(),
            name: "Add Rule".into(),
            description: "test".into(),
            conditions: vec![],
            actions: vec![Action {
                action_type: ActionType::AddFact,
                params: HashMap::from([
                    ("key".into(), "new_key".into()),
                    ("value".into(), "new_val".into()),
                ]),
            }],
            priority: 1,
            active: true,
            source: RuleSource::Manual,
            last_fired_ms: None,
            fire_count: 0,
        });

        engine.evaluate();
        assert_eq!(engine.get_fact("new_key"), Some("new_val"));
    }

    #[test]
    fn priority_order_matters() {
        let mut engine = MemoryRuleEngine::new();
        engine.set_fact("x", "1");

        // Low priority rule
        engine.register_rule(MemoryRule {
            id: "low".into(),
            name: "Low".into(),
            description: "test".into(),
            conditions: vec![],
            actions: vec![Action {
                action_type: ActionType::AddFact,
                params: HashMap::from([
                    ("key".into(), "first".into()),
                    ("value".into(), "low".into()),
                ]),
            }],
            priority: 1,
            active: true,
            source: RuleSource::Manual,
            last_fired_ms: None,
            fire_count: 0,
        });

        // High priority rule
        engine.register_rule(MemoryRule {
            id: "high".into(),
            name: "High".into(),
            description: "test".into(),
            conditions: vec![],
            actions: vec![Action {
                action_type: ActionType::AddFact,
                params: HashMap::from([
                    ("key".into(), "first".into()),
                    ("value".into(), "high".into()),
                ]),
            }],
            priority: 10,
            active: true,
            source: RuleSource::Manual,
            last_fired_ms: None,
            fire_count: 0,
        });

        let firings = engine.evaluate();
        // Higher priority fires first, regardless of registration order. Both
        // rules write the same fact key, so asserting on firing order (rather
        // than the final fact value, which last-write-wins would leave equal
        // to whichever rule fires *last*) is what actually distinguishes
        // priority-based ordering from plain registration order.
        assert_eq!(firings.len(), 2);
        assert_eq!(firings[0].rule_id, "high");
        assert_eq!(firings[1].rule_id, "low");
    }
}
