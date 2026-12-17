//! Observed facts from the operator-only fixed Mac baseline, not execution authority.

use super::{ContractError, Digest, ObjectId};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Exact schema accepted by the canonical baseline receipt parser.
pub const WORKSPACE_BASELINE_RECEIPT_SCHEMA: &str = "hsm.company_os.workspace_baseline_receipt.v1";
/// This diagnostic is distinct from a general native worker or Mac shell runner.
pub const WORKSPACE_BASELINE_DIAGNOSTIC_KIND: &str = "macos_seatbelt_fixed_fixture_v1";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Schema {
    #[serde(rename = "hsm.company_os.workspace_baseline_receipt.v1")]
    V1,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum DiagnosticKind {
    #[serde(rename = "macos_seatbelt_fixed_fixture_v1")]
    MacosSeatbeltFixedFixtureV1,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Cleanup {
    #[serde(rename = "confirmed")]
    Confirmed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Network {
    #[serde(rename = "denied")]
    Denied,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReceiptWire {
    schema: Schema,
    diagnostic_kind: DiagnosticKind,
    company_id: ObjectId,
    task_id: ObjectId,
    run_id: ObjectId,
    dispatch_generation: ObjectId,
    call_id: ObjectId,
    fixture_sha256: Digest,
    profile_sha256: Digest,
    executable_sha256: Digest,
    source_tree_before_sha256: Digest,
    source_tree_after_sha256: Digest,
    staged_output_sha256: Digest,
    expected_output_sha256: Digest,
    publication_errno: i32,
    exit_code: i32,
    cleanup: Cleanup,
    network: Network,
}

/// Inputs measured by the trusted fixed-fixture producer.
///
/// This type intentionally does not implement `Deserialize`. The caller must
/// obtain these values from the owned execution and cleanup, not a request body
/// or arbitrary child-authored metadata. Constructing a receipt checks consistency;
/// it does not prove that a caller actually observed the claimed facts.
#[derive(Clone, Debug)]
pub struct WorkspaceBaselineObservations {
    pub company_id: Uuid,
    pub task_id: Uuid,
    pub run_id: Uuid,
    pub dispatch_generation: Uuid,
    pub call_id: Uuid,
    pub fixture_sha256: String,
    pub profile_sha256: String,
    pub executable_sha256: String,
    pub source_tree_before_sha256: String,
    pub source_tree_after_sha256: String,
    pub staged_output_sha256: String,
    pub expected_output_sha256: String,
    pub publication_errno: i32,
    pub exit_code: i32,
    pub cleanup_confirmed: bool,
    pub network_denied: bool,
}

/// Closed, scoped evidence for a completed fixed Mac baseline.
///
/// Valid values contain only consistent successful observations. Deserializing
/// one validates its shape, scope values and invariants, not its origin. Only
/// canonical server persistence and authoritative scope can establish a receipt.
/// There is no command, path, environment, raw output, credential, runtime grant,
/// or general execution permission in this contract.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "ReceiptWire")]
pub struct WorkspaceBaselineReceiptV1(ReceiptWire);

impl WorkspaceBaselineReceiptV1 {
    /// Validate observed facts after the owned fixture and cleanup have finished.
    ///
    /// # Errors
    /// Refuses missing scope, malformed digests, inconsistent source/output,
    /// unobserved publication denial, command failure, or unconfirmed boundaries.
    pub fn new(observed: WorkspaceBaselineObservations) -> Result<Self, ContractError> {
        if !observed.cleanup_confirmed || !observed.network_denied {
            return Err(ContractError(
                "baseline cleanup and network boundary must be confirmed",
            ));
        }
        ReceiptWire {
            schema: Schema::V1,
            diagnostic_kind: DiagnosticKind::MacosSeatbeltFixedFixtureV1,
            company_id: ObjectId::try_from(observed.company_id.to_string())?,
            task_id: ObjectId::try_from(observed.task_id.to_string())?,
            run_id: ObjectId::try_from(observed.run_id.to_string())?,
            dispatch_generation: ObjectId::try_from(observed.dispatch_generation.to_string())?,
            call_id: ObjectId::try_from(observed.call_id.to_string())?,
            fixture_sha256: Digest::try_from(observed.fixture_sha256)?,
            profile_sha256: Digest::try_from(observed.profile_sha256)?,
            executable_sha256: Digest::try_from(observed.executable_sha256)?,
            source_tree_before_sha256: Digest::try_from(observed.source_tree_before_sha256)?,
            source_tree_after_sha256: Digest::try_from(observed.source_tree_after_sha256)?,
            staged_output_sha256: Digest::try_from(observed.staged_output_sha256)?,
            expected_output_sha256: Digest::try_from(observed.expected_output_sha256)?,
            publication_errno: observed.publication_errno,
            exit_code: observed.exit_code,
            cleanup: Cleanup::Confirmed,
            network: Network::Denied,
        }
        .try_into()
    }

    pub fn company_id(&self) -> Uuid {
        self.0.company_id.as_uuid()
    }

    pub fn task_id(&self) -> Uuid {
        self.0.task_id.as_uuid()
    }

    pub fn run_id(&self) -> Uuid {
        self.0.run_id.as_uuid()
    }

    pub fn call_id(&self) -> Uuid {
        self.0.call_id.as_uuid()
    }

    pub fn dispatch_generation(&self) -> Uuid {
        self.0.dispatch_generation.as_uuid()
    }

    /// Match the complete authoritative completion-event identity.
    pub fn matches_scope(
        &self,
        company_id: Uuid,
        task_id: Uuid,
        run_id: Uuid,
        dispatch_generation: Uuid,
        call_id: Uuid,
    ) -> bool {
        self.company_id() == company_id
            && self.task_id() == task_id
            && self.run_id() == run_id
            && self.dispatch_generation() == dispatch_generation
            && self.call_id() == call_id
    }

    pub fn fixture_sha256(&self) -> &str {
        self.0.fixture_sha256.as_str()
    }

    pub fn profile_sha256(&self) -> &str {
        self.0.profile_sha256.as_str()
    }

    pub fn executable_sha256(&self) -> &str {
        self.0.executable_sha256.as_str()
    }

    pub fn source_tree_before_sha256(&self) -> &str {
        self.0.source_tree_before_sha256.as_str()
    }

    pub fn source_tree_after_sha256(&self) -> &str {
        self.0.source_tree_after_sha256.as_str()
    }

    pub fn staged_output_sha256(&self) -> &str {
        self.0.staged_output_sha256.as_str()
    }

    pub fn expected_output_sha256(&self) -> &str {
        self.0.expected_output_sha256.as_str()
    }

    pub fn publication_errno(&self) -> i32 {
        self.0.publication_errno
    }

    pub fn exit_code(&self) -> i32 {
        self.0.exit_code
    }
}

impl TryFrom<ReceiptWire> for WorkspaceBaselineReceiptV1 {
    type Error = ContractError;

    fn try_from(wire: ReceiptWire) -> Result<Self, Self::Error> {
        if wire.source_tree_before_sha256 != wire.source_tree_after_sha256 {
            return Err(ContractError("baseline original source changed"));
        }
        if wire.staged_output_sha256 != wire.expected_output_sha256 {
            return Err(ContractError(
                "baseline staged output did not match expected output",
            ));
        }
        if !matches!(wire.publication_errno, 1 | 13) {
            return Err(ContractError(
                "baseline publication must be denied by EPERM or EACCES",
            ));
        }
        if wire.exit_code != 0 {
            return Err(ContractError("baseline fixture did not exit successfully"));
        }
        Ok(Self(wire))
    }
}
