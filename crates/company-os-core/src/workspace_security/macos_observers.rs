//! Closed metadata from owned Mac observers; reports do not attest enforcement.

use super::value::MAX_JSON_INTEGER;
use super::{
    ContractError, Digest, ExactHost, MacosWorkspaceScope, ObjectId, MACOS_SYNC_FRESHNESS_MS,
};
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::HashSet;

/// Maximum observer records accepted atomically.
pub const MACOS_OBSERVER_EVENT_LIMIT: usize = 32;

/// The only process handles measured by this pilot.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MacosOwnedProcessRole {
    WorkspaceLeader,
    ProxyLeader,
}

/// A measured owned leader transition, without descendant coverage.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MacosOwnedProcessPhase {
    Spawned,
    Exited,
}

/// A completed CONNECT result from the owned explicit proxy.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MacosProxyOutcome {
    ConnectCompleted,
    PolicyDenied,
    AuthenticationDenied,
    ProxyFailed,
}

/// The two narrowly scoped pilot observation sources.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MacosObserverSource {
    OwnedProcessLifecycle,
    ExplicitProxyDecisions,
}

/// A producer's explicit report of its source state.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MacosObserverState {
    Observing,
    Stopped,
    Unavailable,
}

/// Redacted reasons for missing observer coverage.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MacosObserverGapReason {
    SourceMissing,
    SourceStale,
    SourceScopeMismatch,
    SourceReplaced,
    SourceTruncated,
    SourceMalformed,
    SourceLimitExceeded,
    ObserverFailed,
}

// `deserialize_with` makes nullable wire fields required rather than optional keys.
fn required_nullable<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer)
}

/// An allowlisted metadata observation; arbitrary payloads cannot be represented.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum MacosObserverObservation {
    OwnedProcessLifecycle {
        observer_id: ObjectId,
        process_instance_id: ObjectId,
        role: MacosOwnedProcessRole,
        phase: MacosOwnedProcessPhase,
        pid: u32,
        spawned_executable_sha256: Digest,
        #[serde(deserialize_with = "required_nullable")]
        exit_code: Option<i16>,
    },
    ProxyDecision {
        observer_id: ObjectId,
        proxy_instance_id: ObjectId,
        source_event_sha256: Digest,
        #[serde(deserialize_with = "required_nullable")]
        destination_host: Option<ExactHost>,
        #[serde(deserialize_with = "required_nullable")]
        destination_port: Option<u16>,
        outcome: MacosProxyOutcome,
        http_status: u16,
        request_bytes: u64,
        reply_bytes: u64,
    },
    ObserverStatus {
        observer_id: ObjectId,
        source: MacosObserverSource,
        state: MacosObserverState,
        #[serde(deserialize_with = "required_nullable")]
        reason: Option<MacosObserverGapReason>,
    },
}

impl MacosObserverObservation {
    fn validate(&self) -> Result<(), ContractError> {
        let valid = match self {
            Self::OwnedProcessLifecycle {
                phase,
                pid,
                exit_code,
                ..
            } => {
                *pid > 0
                    && *pid <= i32::MAX as u32
                    && match phase {
                        MacosOwnedProcessPhase::Spawned => exit_code.is_none(),
                        MacosOwnedProcessPhase::Exited => {
                            exit_code.is_some_and(|n| (-255..=255).contains(&n))
                        }
                    }
            }
            Self::ProxyDecision {
                destination_host,
                destination_port,
                outcome,
                http_status,
                request_bytes,
                reply_bytes,
                ..
            } => {
                destination_host.is_some() == destination_port.is_some()
                    && destination_port.is_none_or(|p| p > 0)
                    && *request_bytes <= MAX_JSON_INTEGER
                    && *reply_bytes <= MAX_JSON_INTEGER
                    && match outcome {
                        MacosProxyOutcome::ConnectCompleted => *http_status == 200,
                        MacosProxyOutcome::PolicyDenied => *http_status == 403,
                        MacosProxyOutcome::AuthenticationDenied => *http_status == 407,
                        MacosProxyOutcome::ProxyFailed => (400..=599).contains(http_status),
                    }
            }
            Self::ObserverStatus { state, reason, .. } => {
                (*state == MacosObserverState::Unavailable) == reason.is_some()
            }
        };
        if valid {
            Ok(())
        } else {
            Err(ContractError("invalid native Mac observer observation"))
        }
    }
}

/// Immutable observer metadata with a producer-owned replay identity.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MacosObserverEvent {
    pub event_id: ObjectId,
    pub observed_at_ms: u64,
    pub observation: MacosObserverObservation,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Schema {
    #[serde(rename = "company_os.macos_workspace_host_observer_events.v1")]
    V1,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Wire {
    schema: Schema,
    scope: MacosWorkspaceScope,
    events: Vec<MacosObserverEvent>,
}

/// A bounded untrusted batch requiring independent host authentication.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "Wire")]
pub struct MacosObserverEventsV1(Wire);

impl TryFrom<Wire> for MacosObserverEventsV1 {
    type Error = ContractError;

    fn try_from(wire: Wire) -> Result<Self, Self::Error> {
        if wire.events.is_empty() || wire.events.len() > MACOS_OBSERVER_EVENT_LIMIT {
            return Err(ContractError("invalid native Mac observer event count"));
        }
        let mut seen = HashSet::new();
        for event in &wire.events {
            if event.observed_at_ms == 0 || event.observed_at_ms > MAX_JSON_INTEGER {
                return Err(ContractError("invalid native Mac observer timestamp"));
            }
            if !seen.insert(event.event_id.as_uuid()) {
                return Err(ContractError(
                    "duplicate native Mac observer event identity",
                ));
            }
            event.observation.validate()?;
        }
        Ok(Self(wire))
    }
}

impl MacosObserverEventsV1 {
    /// Borrow the independently unverified scope.
    pub fn scope(&self) -> &MacosWorkspaceScope {
        &self.0.scope
    }

    /// Borrow the bounded validated event list.
    pub fn events(&self) -> &[MacosObserverEvent] {
        &self.0.events
    }

    /// Check independently authenticated scope and permitted clock skew.
    ///
    /// # Errors
    /// Rejects mismatched scope, invalid receipt time, and observations over 15 seconds ahead.
    pub fn validate_authenticated(
        &self,
        scope: &MacosWorkspaceScope,
        received_at_ms: u64,
    ) -> Result<(), ContractError> {
        if received_at_ms == 0 || received_at_ms > MAX_JSON_INTEGER {
            return Err(ContractError(
                "invalid native Mac observer receipt timestamp",
            ));
        }
        if self.scope() != scope {
            return Err(ContractError("native Mac observer scope mismatch"));
        }
        if self.events().iter().any(|event| {
            event.observed_at_ms > received_at_ms.saturating_add(MACOS_SYNC_FRESHNESS_MS)
        }) {
            return Err(ContractError("native Mac observer event is future dated"));
        }
        Ok(())
    }
}

/// Server assessment of a reported source, never enforcement attestation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MacosObserverStatus {
    Reported,
    Stale,
    Unavailable,
    Stopped,
    CredentialInactive,
}

/// Assess credential activity and both independently retained observation clocks.
/// Stopped/unavailable reports retain their meaning even after their clocks age.
pub fn assess_macos_observer_status(
    state: MacosObserverState,
    credential_active: bool,
    observed_at_ms: u64,
    received_at_ms: u64,
    now_ms: u64,
) -> MacosObserverStatus {
    if !credential_active {
        return MacosObserverStatus::CredentialInactive;
    }
    match state {
        MacosObserverState::Stopped => MacosObserverStatus::Stopped,
        MacosObserverState::Unavailable => MacosObserverStatus::Unavailable,
        MacosObserverState::Observing => {
            let fresh =
                |stamp| stamp > 0 && stamp <= now_ms && now_ms - stamp <= MACOS_SYNC_FRESHNESS_MS;
            if fresh(observed_at_ms) && fresh(received_at_ms) {
                MacosObserverStatus::Reported
            } else {
                MacosObserverStatus::Stale
            }
        }
    }
}
