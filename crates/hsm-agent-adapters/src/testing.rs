//! Deterministic fakes for adapter contract and downstream composition tests.

use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex},
};

use async_trait::async_trait;

use crate::{
    AdapterError, EffectClaim, EffectIntent, EffectLease, EffectReceipt, ExecutionAdapter,
    ExecutionRequest, ExecutionResult, GovernanceAdapter, GovernanceReceipt, GovernanceRequest,
    MemoryAdapter, MemoryItem, MemoryPage, MemoryQuery, PersistenceAdapter,
};

#[derive(Clone, Default)]
pub struct FakeMemory {
    items: Arc<Mutex<Vec<MemoryItem>>>,
}

impl FakeMemory {
    #[must_use]
    pub fn new(items: Vec<MemoryItem>) -> Self {
        Self {
            items: Arc::new(Mutex::new(items)),
        }
    }
}

#[async_trait]
impl MemoryAdapter for FakeMemory {
    async fn search(&self, query: MemoryQuery) -> Result<MemoryPage, AdapterError> {
        let items = self.items.lock().expect("fake memory lock");
        let mut matching = items
            .iter()
            .filter(|item| {
                item.authority_id == query.scope.authority_id && item.text.contains(&query.query)
            })
            .cloned()
            .collect::<Vec<_>>();
        let truncated = matching.len() > query.limit;
        matching.truncate(query.limit);
        Ok(MemoryPage {
            items: matching,
            truncated,
        })
    }
}

#[derive(Clone, Debug)]
enum StoredEffect {
    InFlight(EffectLease),
    Complete(EffectReceipt),
}

#[derive(Clone, Default)]
pub struct FakePersistence {
    effects: Arc<Mutex<HashMap<(String, String), StoredEffect>>>,
}

#[async_trait]
impl PersistenceAdapter for FakePersistence {
    async fn claim(&self, intent: EffectIntent) -> Result<EffectClaim, AdapterError> {
        let mut effects = self.effects.lock().expect("fake persistence lock");
        let key = (intent.scope.authority_id.clone(), intent.effect_id.clone());
        match effects.get(&key) {
            Some(StoredEffect::Complete(receipt))
                if receipt.scope == intent.scope
                    && receipt.action == intent.action
                    && receipt.input_digest == intent.input_digest =>
            {
                Ok(EffectClaim::Replay {
                    receipt: receipt.clone(),
                })
            }
            Some(StoredEffect::Complete(_)) => Ok(EffectClaim::ReconciliationRequired {
                reason: "effect id was completed with different input".into(),
            }),
            Some(StoredEffect::InFlight(lease))
                if lease.scope == intent.scope
                    && lease.action == intent.action
                    && lease.input_digest == intent.input_digest =>
            {
                Ok(EffectClaim::ReconciliationRequired {
                    reason: "matching effect may already be in flight".into(),
                })
            }
            Some(StoredEffect::InFlight(_)) => Ok(EffectClaim::ReconciliationRequired {
                reason: "effect id is claimed with different input".into(),
            }),
            None => {
                let lease = EffectLease {
                    scope: intent.scope,
                    effect_id: intent.effect_id.clone(),
                    action: intent.action,
                    input_digest: intent.input_digest,
                    generation: 1,
                };
                effects.insert(key, StoredEffect::InFlight(lease.clone()));
                Ok(EffectClaim::Execute { lease })
            }
        }
    }

    async fn complete(
        &self,
        lease: EffectLease,
        receipt: EffectReceipt,
    ) -> Result<EffectReceipt, AdapterError> {
        if lease.scope != receipt.scope
            || lease.effect_id != receipt.effect_id
            || lease.action != receipt.action
            || lease.input_digest != receipt.input_digest
        {
            return Err(AdapterError::EvidenceMismatch(
                "lease and receipt identify different effects".into(),
            ));
        }
        let mut effects = self.effects.lock().expect("fake persistence lock");
        let key = (lease.scope.authority_id.clone(), lease.effect_id.clone());
        match effects.get(&key) {
            Some(StoredEffect::InFlight(current)) if current == &lease => {
                effects.insert(key, StoredEffect::Complete(receipt.clone()));
                Ok(receipt)
            }
            Some(StoredEffect::Complete(current)) if current == &receipt => Ok(receipt),
            _ => Err(AdapterError::EvidenceMismatch(
                "lease is stale, missing, or already settled differently".into(),
            )),
        }
    }
}

#[derive(Clone, Default)]
pub struct FakeGovernance {
    allowed_actions: Arc<Mutex<HashSet<String>>>,
}

impl FakeGovernance {
    pub fn allow(&self, action: impl Into<String>) {
        self.allowed_actions
            .lock()
            .expect("fake governance lock")
            .insert(action.into());
    }
}

#[async_trait]
impl GovernanceAdapter for FakeGovernance {
    async fn authorize(
        &self,
        request: GovernanceRequest,
    ) -> Result<GovernanceReceipt, AdapterError> {
        let allowed = self
            .allowed_actions
            .lock()
            .expect("fake governance lock")
            .contains(&request.action);
        Ok(GovernanceReceipt {
            receipt_id: format!(
                "receipt:{}:{}",
                request.scope.session_id, request.scope.turn
            ),
            scope: request.scope,
            action: request.action,
            input_digest: request.input_digest,
            allowed,
            reason: if allowed {
                "allowed by fake policy".into()
            } else {
                "no allow rule".into()
            },
        })
    }
}

#[derive(Clone, Default)]
pub struct FakeExecution {
    calls: Arc<Mutex<Vec<ExecutionRequest>>>,
}

impl FakeExecution {
    #[must_use]
    pub fn call_count(&self) -> usize {
        self.calls.lock().expect("fake execution lock").len()
    }
}

#[async_trait]
impl ExecutionAdapter for FakeExecution {
    async fn execute(&self, request: ExecutionRequest) -> Result<ExecutionResult, AdapterError> {
        if !request.governance.allowed {
            return Err(AdapterError::Refused(request.governance.reason.clone()));
        }
        if request.scope != request.governance.scope
            || request.scope != request.lease.scope
            || request.action != request.governance.action
            || request.action != request.lease.action
            || request.input_digest != request.governance.input_digest
            || request.input_digest != request.lease.input_digest
        {
            return Err(AdapterError::EvidenceMismatch(
                "execution request, governance receipt, and effect lease disagree".into(),
            ));
        }
        self.calls
            .lock()
            .expect("fake execution lock")
            .push(request.clone());
        Ok(ExecutionResult {
            output: request.input.to_string(),
            evidence_digest: format!("evidence:{}", request.input_digest),
            succeeded: true,
        })
    }
}
