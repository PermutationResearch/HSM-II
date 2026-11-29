//! Closed host reports; authenticated transport does not make them enforcement evidence.

use super::value::MAX_JSON_INTEGER;
use super::{ContractError, Digest, MacosWorkspaceScope, ObjectId};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// Maximum number of redacted observations accepted in one atomic upload.
pub const MACOS_HOST_EVENT_LIMIT: usize = 32;

/// Explicit limits of the pilot's host observations.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MacosHostGapReason {
    ProcessObservationUnavailable,
    ProxyObservationUnavailable,
    PolicyFetchFailed,
    ArtifactReadFailed,
    UploadFailed,
}

/// Host-only observations cannot carry canonical server diagnostic receipts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum MacosHostObservation {
    CollectorHeartbeat {},
    PolicyCached {
        revision_id: ObjectId,
        policy_sha256: Digest,
    },
    ObservationGap {
        reason: MacosHostGapReason,
    },
}

/// One immutable, redacted report, with a producer-owned deduplication identity.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MacosHostEvent {
    pub event_id: ObjectId,
    pub observed_at_ms: u64,
    pub observation: MacosHostObservation,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Schema {
    #[serde(rename = "company_os.macos_workspace_host_events.v1")]
    V1,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Wire {
    schema: Schema,
    scope: MacosWorkspaceScope,
    events: Vec<MacosHostEvent>,
}

/// An untrusted host batch. Scope must be checked against independent authentication.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "Wire")]
pub struct MacosHostEventsV1(Wire);

impl TryFrom<Wire> for MacosHostEventsV1 {
    type Error = ContractError;

    fn try_from(wire: Wire) -> Result<Self, Self::Error> {
        if wire.events.is_empty() || wire.events.len() > MACOS_HOST_EVENT_LIMIT {
            return Err(ContractError("invalid native Mac host event count"));
        }
        let mut seen = HashSet::new();
        for event in &wire.events {
            if event.observed_at_ms == 0 || event.observed_at_ms > MAX_JSON_INTEGER {
                return Err(ContractError("invalid native Mac host event timestamp"));
            }
            if !seen.insert(event.event_id.as_uuid()) {
                return Err(ContractError("duplicate native Mac host event identity"));
            }
        }
        Ok(Self(wire))
    }
}

impl MacosHostEventsV1 {
    /// Borrow the independently unverified report scope.
    pub fn scope(&self) -> &MacosWorkspaceScope {
        &self.0.scope
    }

    /// Borrow the bounded event list.
    pub fn events(&self) -> &[MacosHostEvent] {
        &self.0.events
    }

    /// Validate scope and observation times at authenticated ingress.
    ///
    /// # Errors
    /// Refuses scope mismatch, invalid server time, or future-dated events.
    pub fn validate_authenticated(
        &self,
        authenticated_scope: &MacosWorkspaceScope,
        received_at_ms: u64,
    ) -> Result<(), ContractError> {
        if received_at_ms == 0 || received_at_ms > MAX_JSON_INTEGER {
            return Err(ContractError("invalid native Mac host receipt timestamp"));
        }
        if self.0.scope != *authenticated_scope {
            return Err(ContractError("native Mac host event scope mismatch"));
        }
        if self
            .0
            .events
            .iter()
            .any(|event| event.observed_at_ms > received_at_ms)
        {
            return Err(ContractError("native Mac host event is future dated"));
        }
        Ok(())
    }
}
