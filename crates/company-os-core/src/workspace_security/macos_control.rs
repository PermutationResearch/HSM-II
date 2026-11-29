//! Inert native Mac configuration and redacted observations, never execution authority.

use super::value::MAX_JSON_INTEGER;
use super::{ContractError, Digest, ExactHost, ObjectId, WorkspaceBaselineReceiptV1};
use serde::{Deserialize, Serialize};

/// Maximum age of a report considered recently reported, in milliseconds.
pub const MACOS_SYNC_FRESHNESS_MS: u64 = 15_000;

/// Native host scope. Parsing identities does not authenticate their ownership.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MacosWorkspaceScope {
    pub company_id: ObjectId,
    pub workspace_id: ObjectId,
    pub host_id: ObjectId,
}

/// Desired artifact identities; absent reviewed profile/proxy pins remain unknown.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MacosArtifactPins {
    pub artifact_sha256: Digest,
    pub profile_sha256: Option<Digest>,
    pub proxy_sha256: Option<Digest>,
}

impl MacosArtifactPins {
    fn complete(&self) -> bool {
        self.profile_sha256.is_some() && self.proxy_sha256.is_some()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum DesiredSchema {
    #[serde(rename = "company_os.macos_workspace_desired_policy.v1")]
    V1,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct DesiredWire {
    schema: DesiredSchema,
    scope: MacosWorkspaceScope,
    revision_id: ObjectId,
    allowed_https_hosts: Vec<ExactHost>,
    https_port: u16,
    pins: MacosArtifactPins,
}

/// Immutable desired configuration. It installs nothing and carries no grant.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "DesiredWire")]
pub struct MacosDesiredPolicyV1(DesiredWire);

impl TryFrom<DesiredWire> for MacosDesiredPolicyV1 {
    type Error = ContractError;

    fn try_from(wire: DesiredWire) -> Result<Self, Self::Error> {
        if wire.https_port != 443 {
            return Err(ContractError("native Mac policy requires https 443"));
        }
        if wire.allowed_https_hosts.is_empty() || wire.allowed_https_hosts.len() > 64 {
            return Err(ContractError("policy requires one to 64 exact hosts"));
        }
        let mut hosts = wire.allowed_https_hosts.clone();
        hosts.sort();
        hosts.dedup();
        if hosts.len() != wire.allowed_https_hosts.len() {
            return Err(ContractError("duplicate policy host"));
        }
        Ok(Self(wire))
    }
}

impl MacosDesiredPolicyV1 {
    /// Hash compact typed JSON with sorted hosts and fixed struct field order.
    ///
    /// # Errors
    /// Returns an error if the typed configuration cannot be encoded.
    pub fn digest(&self) -> Result<Digest, ContractError> {
        let mut wire = self.0.clone();
        wire.allowed_https_hosts.sort();
        let bytes = serde_json::to_vec(&wire)
            .map_err(|_| ContractError("native Mac policy encoding failed"))?;
        Ok(Digest::of(&bytes))
    }

    /// Borrow the desired company, workspace and host identities.
    pub fn scope(&self) -> &MacosWorkspaceScope {
        &self.0.scope
    }

    /// Return the immutable revision identity.
    pub fn revision_id(&self) -> ObjectId {
        self.0.revision_id
    }

    /// Borrow the desired pins, including explicit unknown profile/proxy pins.
    pub fn pins(&self) -> &MacosArtifactPins {
        &self.0.pins
    }

    /// Borrow the exact HTTPS host allowlist.
    pub fn allowed_https_hosts(&self) -> &[ExactHost] {
        &self.0.allowed_https_hosts
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum AckSchema {
    #[serde(rename = "company_os.macos_workspace_sync_ack.v1")]
    V1,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct AckWire {
    schema: AckSchema,
    scope: MacosWorkspaceScope,
    revision_id: ObjectId,
    policy_sha256: Digest,
    pins: MacosArtifactPins,
    reported_at_ms: u64,
}

/// Untrusted reported configuration, distinct from authenticated host provenance.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "AckWire")]
pub struct MacosSyncAcknowledgementV1(AckWire);

impl TryFrom<AckWire> for MacosSyncAcknowledgementV1 {
    type Error = ContractError;

    fn try_from(wire: AckWire) -> Result<Self, Self::Error> {
        timestamp(wire.reported_at_ms)?;
        Ok(Self(wire))
    }
}

impl MacosSyncAcknowledgementV1 {
    /// Borrow the untrusted reported host scope.
    pub fn scope(&self) -> &MacosWorkspaceScope {
        &self.0.scope
    }

    /// Return the reported desired revision identity.
    pub fn revision_id(&self) -> ObjectId {
        self.0.revision_id
    }

    /// Borrow the reported policy digest.
    pub fn policy_digest(&self) -> &Digest {
        &self.0.policy_sha256
    }

    /// Borrow the independently unverified observed artifact pins.
    pub fn pins(&self) -> &MacosArtifactPins {
        &self.0.pins
    }

    /// Return the observation time supplied by the host.
    pub fn reported_at_ms(&self) -> u64 {
        self.0.reported_at_ms
    }
}

/// A report bound to a separately authenticated native host by a trusted caller.
///
/// This type intentionally does not implement `Deserialize`. The constructor
/// checks scope and times, but does not authenticate a host. Eventual ingress
/// must obtain authenticated scope independently from the request body.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuthenticatedMacosAcknowledgement {
    acknowledgement: MacosSyncAcknowledgementV1,
    received_at_ms: u64,
}

impl AuthenticatedMacosAcknowledgement {
    /// Bind a parsed report to scope obtained through separate authentication.
    ///
    /// # Errors
    /// Refuses different scope, invalid receipt time, or a future-dated report.
    pub fn from_authenticated_host(
        acknowledgement: MacosSyncAcknowledgementV1,
        authenticated_scope: &MacosWorkspaceScope,
        received_at_ms: u64,
    ) -> Result<Self, ContractError> {
        timestamp(received_at_ms)?;
        if acknowledgement.0.scope != *authenticated_scope {
            return Err(ContractError("native Mac acknowledgement scope mismatch"));
        }
        if acknowledgement.0.reported_at_ms > received_at_ms {
            return Err(ContractError("native Mac acknowledgement is future dated"));
        }
        Ok(Self {
            acknowledgement,
            received_at_ms,
        })
    }
}

/// Assessment of a report, never readiness, enforcement attestation, or a grant.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MacosSyncStatus {
    NotConnected,
    Mismatch,
    Stale,
    Reported,
}

/// Compare desired configuration with an authenticated report using supplied time.
///
/// Unknown reviewed pins cannot match. A recent matching report means only
/// `reported`; this function cannot activate runtime integration or pass a gate.
///
/// # Errors
/// Refuses invalid current time, a future receipt, or encoding failure.
pub fn assess_macos_sync(
    desired: &MacosDesiredPolicyV1,
    acknowledgement: Option<&AuthenticatedMacosAcknowledgement>,
    now_ms: u64,
) -> Result<MacosSyncStatus, ContractError> {
    timestamp(now_ms)?;
    let Some(authenticated) = acknowledgement else {
        return Ok(MacosSyncStatus::NotConnected);
    };
    if authenticated.received_at_ms > now_ms {
        return Err(ContractError(
            "native Mac acknowledgement receipt is future dated",
        ));
    }
    let ack = &authenticated.acknowledgement.0;
    if desired.0.scope != ack.scope
        || desired.0.revision_id != ack.revision_id
        || !desired.0.pins.complete()
        || desired.0.pins != ack.pins
        || desired.digest()? != ack.policy_sha256
    {
        return Ok(MacosSyncStatus::Mismatch);
    }
    if now_ms - ack.reported_at_ms > MACOS_SYNC_FRESHNESS_MS {
        return Ok(MacosSyncStatus::Stale);
    }
    Ok(MacosSyncStatus::Reported)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum ObservationSchema {
    #[serde(rename = "company_os.macos_workspace_security_observation.v1")]
    V1,
}

/// Closed reasons for unavailable observation; no free-form diagnostic payload.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MacosObservationGapReason {
    AwaitingAuthenticatedHost,
    CollectorDisconnected,
    EvidenceUnavailable,
}

/// Redacted diagnostic evidence or an explicit observation gap.
///
/// Receipt parsing checks consistency, not origin. Only canonical persistence
/// can establish that a server diagnostic occurred for these identities.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum MacosObservation {
    ServerDiagnostic { receipt: WorkspaceBaselineReceiptV1 },
    ObservationGap { reason: MacosObservationGapReason },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ObservationWire {
    schema: ObservationSchema,
    event_id: ObjectId,
    scope: MacosWorkspaceScope,
    observed_at_ms: u64,
    observation: MacosObservation,
}

/// Bounded native Mac evidence. No arbitrary metadata, paths, commands, or secrets.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "ObservationWire")]
pub struct MacosSecurityObservationV1(ObservationWire);

impl TryFrom<ObservationWire> for MacosSecurityObservationV1 {
    type Error = ContractError;

    fn try_from(wire: ObservationWire) -> Result<Self, Self::Error> {
        timestamp(wire.observed_at_ms)?;
        if let MacosObservation::ServerDiagnostic { receipt } = &wire.observation {
            if receipt.company_id() != wire.scope.company_id.as_uuid() {
                return Err(ContractError(
                    "native Mac observation receipt scope mismatch",
                ));
            }
        }
        Ok(Self(wire))
    }
}

impl MacosSecurityObservationV1 {
    /// Return the deduplication identity, not an origin attestation.
    pub fn event_id(&self) -> ObjectId {
        self.0.event_id
    }

    /// Borrow the native host scope.
    pub fn scope(&self) -> &MacosWorkspaceScope {
        &self.0.scope
    }

    /// Return the observation time supplied by the producer.
    pub fn observed_at_ms(&self) -> u64 {
        self.0.observed_at_ms
    }

    /// Borrow the bounded diagnostic receipt or gap reason.
    pub fn observation(&self) -> &MacosObservation {
        &self.0.observation
    }
}

fn timestamp(value: u64) -> Result<(), ContractError> {
    if value == 0 || value > MAX_JSON_INTEGER {
        return Err(ContractError("invalid native Mac timestamp"));
    }
    Ok(())
}
