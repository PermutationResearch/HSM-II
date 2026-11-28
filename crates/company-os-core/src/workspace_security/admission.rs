use super::{
    ContainerBinding, Digest, EnforcementRevision, ExecutionGrant, ExecutionIdentity, ObjectId,
    SecurityPolicy,
};
use std::fmt;

/// Store-derived human approval of this exact invocation and source snapshot.
/// This type deliberately has no Deserialize implementation.
#[derive(Clone, Debug)]
pub struct ApprovedTool {
    pub receipt_id: ObjectId,
    pub identity: ExecutionIdentity,
    pub tool_call_digest: Digest,
    pub source_snapshot_digest: Digest,
    pub valid_until_ms: u64,
}

/// Host-owned readiness report. Freshness alone does not authenticate its source.
#[derive(Clone, Debug)]
pub struct AppliedState {
    pub company_id: ObjectId,
    pub workspace_id: ObjectId,
    pub host_id: ObjectId,
    pub policy_digest: Digest,
    pub enforcement: EnforcementRevision,
    pub reported_at_ms: u64,
    pub firewall_ready: bool,
    pub proxy_ready: bool,
    pub observer_ready: bool,
    pub collector_ready: bool,
}

/// Authoritative inputs supplied by a future authenticated storage boundary.
/// Never construct this from the request/grant, or treat this API as a receipt.
/// Capacity is a snapshot: integration must atomically reserve it before spawn.
#[derive(Clone, Debug)]
pub struct TrustedContext {
    pub identity: ExecutionIdentity,
    pub policy_digest: Digest,
    pub image_digest: Digest,
    pub tool_call_digest: Digest,
    pub source_snapshot_digest: Digest,
    pub binding: ContainerBinding,
    pub approval: Option<ApprovedTool>,
    pub applied: Option<AppliedState>,
    pub workspace_enabled: bool,
    pub revoked: bool,
    pub active_execution: Option<ObjectId>,
}

/// Stable local refusal reasons for the eventual boundary to turn into receipts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum AdmissionRefusal {
    WorkspaceDisabled,
    Revoked,
    CapacityOccupied,
    IdentityMismatch,
    PolicyMismatch,
    ImageMismatch,
    InvocationMismatch,
    BindingMismatch,
    GrantNotCurrent,
    DurationExceeded,
    ApprovalMissing,
    ApprovalMismatch,
    ApprovalExpired,
    AppliedStateMissing,
    AppliedStateMismatch,
    AppliedStateStale,
    EnforcementNotReady,
}

impl AdmissionRefusal {
    /// Stable reason code; no caller input or credential is echoed.
    pub const fn code(self) -> &'static str {
        match self {
            Self::WorkspaceDisabled => "workspace_disabled",
            Self::Revoked => "revoked",
            Self::CapacityOccupied => "capacity_occupied",
            Self::IdentityMismatch => "identity_mismatch",
            Self::PolicyMismatch => "policy_mismatch",
            Self::ImageMismatch => "image_mismatch",
            Self::InvocationMismatch => "invocation_mismatch",
            Self::BindingMismatch => "binding_mismatch",
            Self::GrantNotCurrent => "grant_not_current",
            Self::DurationExceeded => "duration_exceeded",
            Self::ApprovalMissing => "approval_missing",
            Self::ApprovalMismatch => "approval_mismatch",
            Self::ApprovalExpired => "approval_expired",
            Self::AppliedStateMissing => "applied_state_missing",
            Self::AppliedStateMismatch => "applied_state_mismatch",
            Self::AppliedStateStale => "applied_state_stale",
            Self::EnforcementNotReady => "enforcement_not_ready",
        }
    }
}

impl fmt::Display for AdmissionRefusal {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.code())
    }
}

impl std::error::Error for AdmissionRefusal {}

/// A decision only. It neither reserves capacity nor authorizes execution alone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ValidatedExecution {
    identity: ExecutionIdentity,
    policy_digest: Digest,
    expires_at_ms: u64,
}

impl ValidatedExecution {
    pub fn identity(&self) -> &ExecutionIdentity {
        &self.identity
    }
    pub fn policy_digest(&self) -> &Digest {
        &self.policy_digest
    }
    pub fn expires_at_ms(&self) -> u64 {
        self.expires_at_ms
    }
}

/// Validate an inert grant against trusted facts, using an injected clock.
///
/// # Errors
/// Returns a typed refusal on any mismatch, missing approval, expired/revoked
/// grant, occupied capacity, stale report, or absent enforcement readiness.
pub fn validate_admission(
    policy: &SecurityPolicy,
    grant: &ExecutionGrant,
    trusted: &TrustedContext,
    now_ms: u64,
) -> Result<ValidatedExecution, AdmissionRefusal> {
    use AdmissionRefusal as R;
    let policy = &policy.0;
    let request = &grant.0;
    if !trusted.workspace_enabled {
        return Err(R::WorkspaceDisabled);
    }
    if trusted.revoked {
        return Err(R::Revoked);
    }
    if trusted.active_execution.is_some() {
        return Err(R::CapacityOccupied);
    }
    if request.identity != trusted.identity
        || policy.company_id != trusted.identity.company_id
        || policy.workspace_id != trusted.identity.workspace_id
    {
        return Err(R::IdentityMismatch);
    }
    let digest = SecurityPolicy(policy.clone())
        .digest()
        .map_err(|_| R::PolicyMismatch)?;
    if request.policy_digest != digest || trusted.policy_digest != digest {
        return Err(R::PolicyMismatch);
    }
    if request.image_digest != policy.image_digest || trusted.image_digest != policy.image_digest {
        return Err(R::ImageMismatch);
    }
    if request.tool_call_digest != trusted.tool_call_digest
        || request.source_snapshot_digest != trusted.source_snapshot_digest
    {
        return Err(R::InvocationMismatch);
    }
    if request.binding != trusted.binding {
        return Err(R::BindingMismatch);
    }
    if now_ms < request.issued_at_ms || now_ms >= request.expires_at_ms {
        return Err(R::GrantNotCurrent);
    }
    if request.expires_at_ms - request.issued_at_ms > u64::from(policy.max_execution_ms) {
        return Err(R::DurationExceeded);
    }
    let approval = trusted.approval.as_ref().ok_or(R::ApprovalMissing)?;
    if approval.receipt_id != request.approval_receipt_id
        || approval.identity != trusted.identity
        || approval.tool_call_digest != trusted.tool_call_digest
        || approval.source_snapshot_digest != trusted.source_snapshot_digest
    {
        return Err(R::ApprovalMismatch);
    }
    if now_ms >= approval.valid_until_ms || request.expires_at_ms > approval.valid_until_ms {
        return Err(R::ApprovalExpired);
    }
    let applied = trusted.applied.as_ref().ok_or(R::AppliedStateMissing)?;
    if applied.company_id != trusted.identity.company_id
        || applied.workspace_id != trusted.identity.workspace_id
        || applied.host_id != trusted.binding.host_id
        || applied.policy_digest != digest
        || applied.enforcement != policy.enforcement
    {
        return Err(R::AppliedStateMismatch);
    }
    if !matches!(now_ms.checked_sub(applied.reported_at_ms), Some(0..=14_999)) {
        return Err(R::AppliedStateStale);
    }
    if !(applied.firewall_ready
        && applied.proxy_ready
        && applied.observer_ready
        && applied.collector_ready)
    {
        return Err(R::EnforcementNotReady);
    }
    Ok(ValidatedExecution {
        identity: trusted.identity.clone(),
        policy_digest: digest,
        expires_at_ms: request.expires_at_ms,
    })
}
