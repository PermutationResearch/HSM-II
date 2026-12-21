//! Closed documentary property adapter over asserted immutable source snapshot facts.
//!
//! This module grants no access, current inventory truth, certification or payment authority.
//! Runtime callers load and validate evidence independently of the model-facing query body.

/// Retained-byte requirements and explicit snapshot intake freshness over unchanged facts.
pub mod bound;

mod answer;
mod compile;
mod manifest;
mod measurement;
mod model;
mod schema;
mod sql;
mod validate;

pub use answer::{
    AnswerKind, CurrencyBasis, CurrencyTotal, PaymentComparison, PropertyAnswer, Refusal,
};
pub use compile::{compile, compiled_contract, PropertyCompiledContract, PropertyDraftCandidate};
pub use manifest::{
    semantic_manifest, semantic_manifest_digest, PropertyDefinition, PropertySemanticManifest,
    PropertySourcePin, ANSWER_UNIT, COMPILER_VERSION, MODEL_VERSION,
};
pub use measurement::{normalize_rows, validate_measurement_set, PropertyMeasurementSet};
pub use model::{
    BrokerIncidentId, BrokerStatement, BrokerStatementStatus, Citation, ClaimLifecycle,
    DocumentKind, HeatingAnnex, IncidentAssociation, InsurerClaim, InsurerClaimId, IntercomAspect,
    IntercomChannel, IntercomObservation, IntercomStatus, InvoiceId, InvoiceRevision,
    PaymentAcknowledgment, PaymentAcknowledgmentStatus, PaymentMethod, PropertyCompileRequest,
    PropertyDocument, PropertyEvidence, PropertyModel, PropertyQuery, PropertyQuestion,
};
pub use schema::query_schema;
pub use validate::{validate_evidence, validate_evidence_for_query, validate_snapshot_for_query};
