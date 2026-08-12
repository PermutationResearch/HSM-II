//! Credential-free client helpers for the governed HSM extension lifecycle.
//!
//! This crate constructs and correlates transport-neutral envelopes. It cannot
//! mint capability tokens and intentionally has no database or credential API.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

pub const MAX_LIFECYCLE_FRAME_BYTES: usize = 256 * 1024;
pub const EXTENSION_CONTRACT_VERSION: &str = "hsm-extension/1";
pub const EXTENSION_LIFECYCLE_SCHEMA: &str = "hsm.extension.lifecycle.v1";
pub const EXTENSION_NEGOTIATION_SCHEMA: &str = "hsm.extension.negotiation.v1";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExtensionLifecycleMethod {
    Initialize,
    Negotiate,
    Invoke,
    Event,
    Cancel,
    Suspend,
    Resume,
    Health,
    Finalize,
    Shutdown,
}
impl ExtensionLifecycleMethod {
    const fn requires_invocation(self) -> bool {
        matches!(
            self,
            Self::Invoke
                | Self::Event
                | Self::Cancel
                | Self::Suspend
                | Self::Resume
                | Self::Finalize
        )
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionLifecycleRequest {
    pub schema: String,
    pub request_id: Uuid,
    pub method: ExtensionLifecycleMethod,
    pub extension_id: String,
    pub extension_version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invocation_id: Option<Uuid>,
    #[serde(default)]
    pub payload: Value,
}
impl ExtensionLifecycleRequest {
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.schema != EXTENSION_LIFECYCLE_SCHEMA
            || !is_identifier(&self.extension_id)
            || self.extension_version.trim().is_empty()
        {
            return Err("invalid lifecycle request");
        }
        if self.method.requires_invocation() && self.invocation_id.is_none() {
            return Err("invocation id is required");
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionLifecycleResponse {
    pub schema: String,
    pub request_id: Uuid,
    pub method: ExtensionLifecycleMethod,
    pub accepted: bool,
    #[serde(default)]
    pub terminal: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invocation_id: Option<Uuid>,
    #[serde(default)]
    pub payload: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<Value>,
}
impl ExtensionLifecycleResponse {
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.schema != EXTENSION_LIFECYCLE_SCHEMA || self.accepted == self.error.is_some() {
            return Err("invalid lifecycle response");
        }
        if self.method.requires_invocation() && self.invocation_id.is_none() {
            return Err("invocation id is required");
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionFeatureSet {
    pub streaming: bool,
    pub cancellation: bool,
    pub resumability: bool,
    pub dry_run: bool,
    pub idempotency: bool,
    pub artifact_upload: bool,
    pub prepare_commit_verify: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionNegotiationRequest {
    pub schema: String,
    pub protocol_versions: Vec<String>,
    pub transport: String,
    #[serde(default)]
    pub requested_capabilities: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionNegotiationResponse {
    pub schema: String,
    pub extension_id: String,
    pub extension_version: String,
    pub protocol_version: String,
    pub accepted: bool,
    #[serde(default)]
    pub capabilities: Vec<String>,
    pub features: ExtensionFeatureSet,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rejection_reason: Option<String>,
}
impl ExtensionNegotiationResponse {
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.schema != EXTENSION_NEGOTIATION_SCHEMA
            || !is_identifier(&self.extension_id)
            || self.extension_version.trim().is_empty()
            || self.protocol_version.trim().is_empty()
            || self.accepted == self.rejection_reason.is_some()
        {
            return Err("invalid negotiation response");
        }
        Ok(())
    }
}

fn is_identifier(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 256
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._:-".contains(&byte))
}

pub fn encode_frame(request: &ExtensionLifecycleRequest) -> Result<Vec<u8>, &'static str> {
    request
        .validate()
        .map_err(|_| "lifecycle request is invalid")?;
    let encoded =
        serde_json::to_vec(request).map_err(|_| "lifecycle request is not serializable")?;
    (encoded.len() <= MAX_LIFECYCLE_FRAME_BYTES)
        .then_some(encoded)
        .ok_or("lifecycle frame exceeds 256 KiB")
}

pub fn decode_frame(frame: &[u8]) -> Result<ExtensionLifecycleRequest, &'static str> {
    if frame.len() > MAX_LIFECYCLE_FRAME_BYTES {
        return Err("lifecycle frame exceeds 256 KiB");
    }
    let request: ExtensionLifecycleRequest =
        serde_json::from_slice(frame).map_err(|_| "lifecycle frame is not valid JSON")?;
    request
        .validate()
        .map_err(|_| "lifecycle request is invalid")?;
    Ok(request)
}

pub struct Session {
    transport: String,
    extension_id: String,
    extension_version: String,
    features: Option<ExtensionFeatureSet>,
    invocations: HashMap<Uuid, InvocationState>,
    pending_requests: HashMap<Uuid, PendingRequest>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum InvocationState {
    Pending,
    Active,
    SuspendPending,
    Suspended,
    ResumePending,
    CancelPending,
    FinalizePending,
    Cancelled,
    Finalized,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct PendingRequest {
    method: ExtensionLifecycleMethod,
    invocation_id: Option<Uuid>,
    rejected_state: Option<InvocationState>,
    accepted_state: Option<InvocationState>,
}

impl Session {
    #[must_use]
    pub fn new(
        transport: impl Into<String>,
        extension_id: impl Into<String>,
        extension_version: impl Into<String>,
    ) -> Self {
        Self {
            transport: transport.into(),
            extension_id: extension_id.into(),
            extension_version: extension_version.into(),
            features: None,
            invocations: HashMap::new(),
            pending_requests: HashMap::new(),
        }
    }

    #[must_use]
    pub fn negotiate(&mut self, requested_capabilities: Vec<String>) -> ExtensionLifecycleRequest {
        self.issue(
            ExtensionLifecycleMethod::Negotiate,
            None,
            serde_json::to_value(ExtensionNegotiationRequest {
                schema: EXTENSION_NEGOTIATION_SCHEMA.into(),
                protocol_versions: vec![EXTENSION_CONTRACT_VERSION.into()],
                transport: self.transport.clone(),
                requested_capabilities,
            })
            .expect("negotiation request is serializable"),
            None,
            None,
        )
    }

    pub fn invoke(
        &mut self,
        invocation_id: Uuid,
        payload: Value,
    ) -> Result<ExtensionLifecycleRequest, &'static str> {
        if self.features.is_none() {
            return Err("successful negotiation is required");
        }
        if self
            .invocations
            .insert(invocation_id, InvocationState::Pending)
            .is_some()
        {
            return Err("invocation id has already been used");
        }
        Ok(self.issue(
            ExtensionLifecycleMethod::Invoke,
            Some(invocation_id),
            payload,
            None,
            Some(InvocationState::Active),
        ))
    }

    pub fn cancel(
        &mut self,
        invocation_id: Uuid,
        payload: Value,
    ) -> Result<ExtensionLifecycleRequest, &'static str> {
        let Some(features) = &self.features else {
            return Err("successful negotiation is required");
        };
        if !features.cancellation {
            return Err("cancellation was not negotiated");
        }
        let Some(previous) = self.invocations.get(&invocation_id).copied() else {
            return Err("invocation is not active in this session");
        };
        if !matches!(
            previous,
            InvocationState::Active | InvocationState::Suspended
        ) {
            return Err("invocation is not active in this session");
        }
        self.invocations
            .insert(invocation_id, InvocationState::CancelPending);
        Ok(self.issue(
            ExtensionLifecycleMethod::Cancel,
            Some(invocation_id),
            payload,
            Some(previous),
            Some(InvocationState::Cancelled),
        ))
    }

    pub fn apply_response(
        &mut self,
        request: &ExtensionLifecycleRequest,
        response: &ExtensionLifecycleResponse,
    ) -> Result<(), &'static str> {
        if response.request_id != request.request_id {
            return Err("response request id does not correlate");
        }
        if response.method != request.method {
            return Err("response method does not correlate");
        }
        if response.invocation_id != request.invocation_id {
            return Err("response invocation id does not correlate");
        }
        response.validate().map_err(|_| "response is invalid")?;
        let pending = self
            .pending_requests
            .get(&request.request_id)
            .copied()
            .ok_or("request is not pending in this session")?;
        if pending.method != request.method || pending.invocation_id != request.invocation_id {
            return Err("request does not correlate with the pending session operation");
        }
        self.pending_requests.remove(&request.request_id);
        if request.method == ExtensionLifecycleMethod::Negotiate {
            let result = self.apply_negotiation_response(response);
            if result.is_err() {
                self.features = None;
                self.invocations.clear();
                self.pending_requests.clear();
            }
            return result;
        }
        if let Some(invocation_id) = pending.invocation_id {
            let next = if response.accepted {
                pending.accepted_state
            } else {
                pending.rejected_state
            };
            match next {
                Some(state) => {
                    self.invocations.insert(invocation_id, state);
                }
                None => {
                    self.invocations.remove(&invocation_id);
                }
            }
        }
        Ok(())
    }

    fn apply_negotiation_response(
        &mut self,
        response: &ExtensionLifecycleResponse,
    ) -> Result<(), &'static str> {
        if !response.accepted {
            self.features = None;
            self.invocations.clear();
            return Ok(());
        }
        let negotiation: ExtensionNegotiationResponse =
            serde_json::from_value(response.payload.clone())
                .map_err(|_| "negotiation response payload is invalid")?;
        negotiation
            .validate()
            .map_err(|_| "negotiation response payload is invalid")?;
        if negotiation.extension_id != self.extension_id
            || negotiation.extension_version != self.extension_version
            || negotiation.protocol_version != EXTENSION_CONTRACT_VERSION
        {
            return Err("negotiation response does not match this session");
        }
        if !negotiation.accepted {
            self.features = None;
            self.invocations.clear();
            return Ok(());
        }
        self.features = Some(negotiation.features);
        self.invocations.clear();
        self.pending_requests.clear();
        Ok(())
    }

    pub fn event(
        &mut self,
        invocation_id: Uuid,
        payload: Value,
    ) -> Result<ExtensionLifecycleRequest, &'static str> {
        let Some(features) = &self.features else {
            return Err("successful negotiation is required");
        };
        if !features.streaming {
            return Err("streaming was not negotiated");
        }
        if self.invocations.get(&invocation_id) != Some(&InvocationState::Active) {
            return Err("invocation is not active");
        }
        Ok(self.issue(
            ExtensionLifecycleMethod::Event,
            Some(invocation_id),
            payload,
            Some(InvocationState::Active),
            Some(InvocationState::Active),
        ))
    }

    pub fn suspend(
        &mut self,
        invocation_id: Uuid,
    ) -> Result<ExtensionLifecycleRequest, &'static str> {
        self.require_resumability()?;
        if self.invocations.get(&invocation_id) != Some(&InvocationState::Active) {
            return Err("invocation is not active");
        }
        self.invocations
            .insert(invocation_id, InvocationState::SuspendPending);
        Ok(self.issue(
            ExtensionLifecycleMethod::Suspend,
            Some(invocation_id),
            Value::Null,
            Some(InvocationState::Active),
            Some(InvocationState::Suspended),
        ))
    }

    pub fn resume(
        &mut self,
        invocation_id: Uuid,
    ) -> Result<ExtensionLifecycleRequest, &'static str> {
        self.require_resumability()?;
        if self.invocations.get(&invocation_id) != Some(&InvocationState::Suspended) {
            return Err("invocation is not suspended");
        }
        self.invocations
            .insert(invocation_id, InvocationState::ResumePending);
        Ok(self.issue(
            ExtensionLifecycleMethod::Resume,
            Some(invocation_id),
            Value::Null,
            Some(InvocationState::Suspended),
            Some(InvocationState::Active),
        ))
    }

    pub fn finalize(
        &mut self,
        invocation_id: Uuid,
        payload: Value,
    ) -> Result<ExtensionLifecycleRequest, &'static str> {
        if !matches!(
            self.invocations.get(&invocation_id),
            Some(InvocationState::Active | InvocationState::Suspended)
        ) {
            return Err("invocation is not finalizable");
        }
        let previous = self.invocations[&invocation_id];
        self.invocations
            .insert(invocation_id, InvocationState::FinalizePending);
        Ok(self.issue(
            ExtensionLifecycleMethod::Finalize,
            Some(invocation_id),
            payload,
            Some(previous),
            Some(InvocationState::Finalized),
        ))
    }

    fn require_resumability(&self) -> Result<(), &'static str> {
        match &self.features {
            Some(features) if features.resumability => Ok(()),
            Some(_) => Err("resumability was not negotiated"),
            None => Err("successful negotiation is required"),
        }
    }

    fn issue(
        &mut self,
        method: ExtensionLifecycleMethod,
        invocation_id: Option<Uuid>,
        payload: Value,
        rejected_state: Option<InvocationState>,
        accepted_state: Option<InvocationState>,
    ) -> ExtensionLifecycleRequest {
        let request = ExtensionLifecycleRequest {
            schema: EXTENSION_LIFECYCLE_SCHEMA.into(),
            request_id: Uuid::new_v4(),
            method,
            extension_id: self.extension_id.clone(),
            extension_version: self.extension_version.clone(),
            invocation_id,
            payload,
        };
        self.pending_requests.insert(
            request.request_id,
            PendingRequest {
                method,
                invocation_id,
                rejected_state,
                accepted_state,
            },
        );
        request
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OutcomeEvidence {
    pub quality_millis: u64,
    pub cost_microunits: u64,
    pub latency_millis: u64,
    pub reliability_millis: u64,
    pub human_interventions: u64,
    pub completed_tasks: u64,
}

impl OutcomeEvidence {
    #[must_use]
    pub const fn new(
        quality_millis: u64,
        cost_microunits: u64,
        latency_millis: u64,
        reliability_millis: u64,
        human_interventions: u64,
        completed_tasks: u64,
    ) -> Self {
        Self {
            quality_millis,
            cost_microunits,
            latency_millis,
            reliability_millis,
            human_interventions,
            completed_tasks,
        }
    }

    #[must_use]
    pub fn compare(&self, candidate: &Self) -> ParetoVerdict {
        self.compare_with_minimum(candidate, 10)
    }

    #[must_use]
    pub fn compare_with_minimum(&self, candidate: &Self, minimum_tasks: u64) -> ParetoVerdict {
        if self.completed_tasks < minimum_tasks || candidate.completed_tasks < minimum_tasks {
            return ParetoVerdict::InsufficientEvidence;
        }
        let regression = candidate.quality_millis < self.quality_millis
            || candidate.reliability_millis < self.reliability_millis
            || candidate.cost_microunits > self.cost_microunits
            || candidate.latency_millis > self.latency_millis
            || candidate.human_interventions > self.human_interventions;
        if regression {
            return ParetoVerdict::RejectRegression;
        }
        let gain = candidate.quality_millis > self.quality_millis
            || candidate.reliability_millis > self.reliability_millis
            || candidate.cost_microunits < self.cost_microunits
            || candidate.latency_millis < self.latency_millis
            || candidate.human_interventions < self.human_interventions;
        if gain {
            ParetoVerdict::Promote
        } else {
            ParetoVerdict::NoGain
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParetoVerdict {
    Promote,
    NoGain,
    RejectRegression,
    InsufficientEvidence,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AttemptEvidence {
    context_digest: String,
    trajectory_digest: String,
    failure_digest: Option<String>,
    correction_digest: Option<String>,
    verifier_digest: String,
    spend_microunits: u64,
}

impl AttemptEvidence {
    pub fn new(
        context_digest: impl Into<String>,
        trajectory_digest: impl Into<String>,
        failure_digest: Option<&str>,
        correction_digest: Option<&str>,
        verifier_digest: impl Into<String>,
        spend_microunits: u64,
    ) -> Result<Self, &'static str> {
        let evidence = Self {
            context_digest: context_digest.into(),
            trajectory_digest: trajectory_digest.into(),
            failure_digest: failure_digest.map(str::to_owned),
            correction_digest: correction_digest.map(str::to_owned),
            verifier_digest: verifier_digest.into(),
            spend_microunits,
        };
        let valid = is_sha256(&evidence.context_digest)
            && is_sha256(&evidence.trajectory_digest)
            && evidence
                .failure_digest
                .as_ref()
                .is_none_or(|value| is_sha256(value))
            && evidence
                .correction_digest
                .as_ref()
                .is_none_or(|value| is_sha256(value))
            && is_sha256(&evidence.verifier_digest);
        valid
            .then_some(evidence)
            .ok_or("attempt evidence fields must be SHA-256 digests")
    }

    #[must_use]
    pub const fn spend_microunits(&self) -> u64 {
        self.spend_microunits
    }
}

fn is_sha256(value: &str) -> bool {
    value.strip_prefix("sha256:").is_some_and(|hex| {
        hex.len() == 64
            && hex
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    })
}
