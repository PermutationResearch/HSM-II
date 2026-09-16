use super::*;

impl WorkflowBudgets {
    pub fn max_tokens(&self) -> Option<u64> {
        self.max_tokens
    }
    pub fn max_spend_micros(&self) -> Option<u64> {
        self.max_spend_micros
    }
    pub fn max_duration_seconds(&self) -> Option<u64> {
        self.max_duration_seconds
    }
    pub fn max_parallelism(&self) -> Option<u32> {
        self.max_parallelism
    }
}

impl NodeExecutionPolicy {
    pub(super) fn is_empty(&self) -> bool {
        self == &Self::default()
    }
    pub fn profile(&self) -> Option<&str> {
        self.profile.as_deref()
    }
    pub fn output(&self) -> Option<&str> {
        self.output.as_deref()
    }
    pub fn when(&self) -> Option<&str> {
        self.when.as_deref()
    }
    pub fn capabilities(&self) -> &[String] {
        &self.capabilities
    }
    pub fn tools(&self) -> &[String] {
        &self.tools
    }
    pub fn sandbox(&self) -> Option<&str> {
        self.sandbox.as_deref()
    }
    pub fn egress(&self) -> Option<&str> {
        self.egress.as_deref()
    }
    pub fn context_budget_tokens(&self) -> Option<u64> {
        self.context_budget_tokens
    }
    pub fn token_budget(&self) -> Option<u64> {
        self.token_budget
    }
    pub fn adapter_classes(&self) -> &[String] {
        &self.adapter_classes
    }
    pub fn fallback(&self) -> Option<&str> {
        self.fallback.as_deref()
    }
    pub fn handbook_knowledge(&self) -> Option<&str> {
        self.handbook_knowledge.as_deref()
    }
}
