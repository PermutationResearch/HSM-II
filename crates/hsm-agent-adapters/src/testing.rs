//! Deterministic fakes for adapter contract and downstream composition tests.

use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex},
};

use async_trait::async_trait;

use crate::{
    canonical_input_digest, AdapterError, EffectClaim, EffectIntent, EffectLease, EffectReceipt,
    ExecutionAdapter, ExecutionRequest, ExecutionResult, GovernanceAdapter, GovernanceReceipt,
    GovernanceRequest, MemoryAdapter, MemoryItem, MemoryPage, MemoryQuery, PersistenceAdapter,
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
    Claimed(EffectLease),
    Dispatched(EffectLease),
    Complete(EffectReceipt),
}

type EffectKey = (String, String);
type EffectLedger = Arc<Mutex<HashMap<EffectKey, StoredEffect>>>;
type ReceiptLedger = Arc<Mutex<HashMap<String, GovernanceReceipt>>>;

#[derive(Clone, Default)]
pub struct FakePersistence {
    effects: EffectLedger,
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
            Some(StoredEffect::Claimed(lease) | StoredEffect::Dispatched(lease))
                if lease.scope == intent.scope
                    && lease.action == intent.action
                    && lease.input_digest == intent.input_digest =>
            {
                Ok(EffectClaim::ReconciliationRequired {
                    reason: "matching effect may already be in flight".into(),
                })
            }
            Some(StoredEffect::Claimed(_) | StoredEffect::Dispatched(_)) => {
                Ok(EffectClaim::ReconciliationRequired {
                    reason: "effect id is claimed with different input".into(),
                })
            }
            None => {
                let lease = EffectLease {
                    scope: intent.scope,
                    effect_id: intent.effect_id.clone(),
                    action: intent.action,
                    input_digest: intent.input_digest,
                    generation: 1,
                };
                effects.insert(key, StoredEffect::Claimed(lease.clone()));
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
            Some(StoredEffect::Dispatched(current)) if current == &lease => {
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
    issued_receipts: ReceiptLedger,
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
        if canonical_input_digest(&request.input) != request.input_digest {
            return Err(AdapterError::EvidenceMismatch(
                "governance payload does not match its input digest".into(),
            ));
        }
        let allowed = self
            .allowed_actions
            .lock()
            .expect("fake governance lock")
            .contains(&request.action);
        let mut issued = self
            .issued_receipts
            .lock()
            .expect("fake governance receipt lock");
        let receipt = GovernanceReceipt {
            receipt_id: format!("receipt:{}:{}", request.scope.session_id, issued.len() + 1),
            scope: request.scope,
            action: request.action,
            input_digest: request.input_digest,
            allowed,
            reason: if allowed {
                "allowed by fake policy".into()
            } else {
                "no allow rule".into()
            },
        };
        issued.insert(receipt.receipt_id.clone(), receipt.clone());
        Ok(receipt)
    }
}

#[derive(Clone, Default)]
pub struct FakeExecution {
    calls: Arc<Mutex<Vec<ExecutionRequest>>>,
    issued_receipts: Option<ReceiptLedger>,
    effects: Option<EffectLedger>,
}

impl FakeExecution {
    /// Binds execution to the exact fake governance and persistence issuers.
    #[must_use]
    pub fn bound(governance: &FakeGovernance, persistence: &FakePersistence) -> Self {
        Self {
            calls: Arc::default(),
            issued_receipts: Some(Arc::clone(&governance.issued_receipts)),
            effects: Some(Arc::clone(&persistence.effects)),
        }
    }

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
        if canonical_input_digest(&request.input) != request.input_digest {
            return Err(AdapterError::EvidenceMismatch(
                "execution payload does not match its input digest".into(),
            ));
        }
        let issued_receipts = self.issued_receipts.as_ref().ok_or_else(|| {
            AdapterError::Refused("fake execution is not bound to governance evidence".into())
        })?;
        let issued = issued_receipts
            .lock()
            .expect("fake governance receipt lock");
        if issued.get(&request.governance.receipt_id) != Some(&request.governance) {
            return Err(AdapterError::EvidenceMismatch(
                "governance receipt was not issued by the bound authority".into(),
            ));
        }
        drop(issued);
        let effects = self.effects.as_ref().ok_or_else(|| {
            AdapterError::Refused("fake execution is not bound to persistence evidence".into())
        })?;
        let mut effects = effects.lock().expect("fake persistence lock");
        let key = (
            request.lease.scope.authority_id.clone(),
            request.lease.effect_id.clone(),
        );
        match effects.get(&key) {
            Some(StoredEffect::Claimed(current)) if current == &request.lease => {
                effects.insert(key, StoredEffect::Dispatched(request.lease.clone()));
            }
            _ => {
                return Err(AdapterError::EvidenceMismatch(
                    "effect lease was not issued or was already dispatched".into(),
                ));
            }
        }
        drop(effects);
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
