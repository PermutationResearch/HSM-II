//! Closed property questions and documentary observations, never payment authority.

use crate::CompileContext;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// The only supported property evidence vocabulary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PropertyModel {
    /// Asserted documentary property observations, not current operational truth.
    #[serde(rename = "company_os.property_evidence.v1")]
    V1,
}

/// An admitted tenant/source and a closed property question.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PropertyCompileRequest {
    /// Authority supplied by the runtime, never inferred from documents.
    pub context: CompileContext,
    /// Exact snapshot, building and documentary question.
    pub query: PropertyQuery,
}

/// Every input is fixed in the immutable definition, including the whole question.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PropertyQuery {
    /// Exact closed model discriminator.
    pub model: PropertyModel,
    /// Immutable company_business_source_snapshots.id.
    pub snapshot_id: Uuid,
    /// Explicit building namespace; observations never inherit a building.
    pub building_key: String,
    /// Supported documentary question or an explicit refused action/count.
    pub question: PropertyQuestion,
}

/// Supplier-local invoice identity, independent of document or payment identity.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InvoiceId {
    /// Explicit supplier namespace, not a fuzzy vendor-name match.
    pub supplier_key: String,
    /// Exact invoice identifier within that supplier namespace.
    pub invoice_number: String,
}

/// Bounded historical questions; current counts and payment actions are refused.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum PropertyQuestion {
    /// Reconcile explicitly selected invoice faces and supplier acknowledgments.
    SelectedInvoiceReconciliation { invoices: Vec<InvoiceId> },
    /// Compare invoice revisions with separately reported settlement amounts.
    InvoicePaymentReview { invoice: InvoiceId },
    /// Check a requested subset against cited actual annex observations.
    HeatingAnnexCoverage {
        annex_key: String,
        units: Vec<String>,
    },
    /// Return dated channel/status observations through an explicit historical date.
    DatedIntercomObservations {
        units: Vec<String>,
        through_date: String,
    },
    /// Return unit/broker associations and distinct insurer claim namespaces.
    IncidentAssociations { units: Vec<String> },
    /// Documentary history does not establish a current pending inventory.
    CurrentPendingCount,
    /// Incident references do not establish current open insurer claims.
    CurrentOpenClaimCount,
    /// The compiler never proposes or executes payment/reapproval.
    PaymentAction { invoice: InvoiceId },
}

impl PropertyQuestion {
    /// Existing data-use scopes required by this documentary question.
    pub fn policy_scopes(&self) -> Vec<&'static str> {
        if matches!(
            self,
            Self::SelectedInvoiceReconciliation { .. }
                | Self::InvoicePaymentReview { .. }
                | Self::PaymentAction { .. }
        ) {
            vec!["analysis", "metric", "invoice", "supplier"]
        } else {
            vec!["analysis", "metric"]
        }
    }
}

/// Asserted source document role, without a claim of independently verified bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DocumentKind {
    Invoice,
    PaymentAcknowledgment,
    IntercomMessage,
    BrokerMessage,
    InsurerMessage,
    HeatingAnnex,
}

/// A document is explicitly attributed to one building and an exact digest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PropertyDocument {
    pub document_id: String,
    pub building_key: String,
    pub digest: String,
    /// ISO calendar date of the documentary source.
    pub document_date: String,
    pub kind: DocumentKind,
}

/// Every observation points to a declared document, digest, locator and date.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Citation {
    pub document_id: String,
    pub digest: String,
    /// Page, message section or other exact source locator.
    pub locator: String,
    /// ISO calendar date when the cited observation was recorded.
    pub observed_on: String,
}

/// Invoice face amounts are never overwritten by payment acknowledgments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InvoiceRevision {
    pub observation_id: String,
    pub building_key: String,
    pub invoice: InvoiceId,
    /// Explicit revision order within one invoice and building.
    pub revision: u32,
    pub invoice_date: String,
    pub face_total: String,
    /// None means the currency is unverified; no regional inference is permitted.
    pub currency: Option<String>,
    pub citation: Citation,
}

/// Supplier/platform-reported method, not bank or physical cash verification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PaymentMethod {
    DirectDeposit,
    Cash,
    OtherReported,
    Unspecified,
}

/// Explicit reported payment status, not inferred from an amount or receipt existence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PaymentAcknowledgmentStatus {
    PaymentRecorded,
    InvoiceReportedPaid,
}

/// An acknowledgment is independent of invoice revision and payer authority.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PaymentAcknowledgment {
    pub observation_id: String,
    pub building_key: String,
    pub invoice: InvoiceId,
    pub acknowledged_on: String,
    pub reported_amount: String,
    pub currency: Option<String>,
    pub reported_method: PaymentMethod,
    pub status: PaymentAcknowledgmentStatus,
    /// Supplier-reported remaining balance for this invoice only, if stated.
    pub reported_invoice_balance: Option<String>,
    pub citation: Citation,
}

/// A reported intercom status is a dated observation, never a live ticket state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IntercomStatus {
    ReportedPending,
    DirectoryListed,
    ReportedMalfunctioning,
    PrerequisitesRequested,
    ReportedCompleted,
    AdditionalTenantAdditionsRequested,
    Unknown,
}

/// Separate intercom concerns are not collapsed into one ticket state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IntercomAspect {
    DirectoryListing,
    CallRouting,
    RegistrationPrerequisites,
    ManagementRegistration,
}

/// Documentary communication channel, without inferring a separate work item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IntercomChannel {
    Email,
    Telephone,
    Message,
    OtherRecorded,
}

/// Multiple dated reports may coexist for one unit and are returned independently.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IntercomObservation {
    pub observation_id: String,
    pub building_key: String,
    pub unit: String,
    pub status: IntercomStatus,
    pub channel: IntercomChannel,
    pub aspect: IntercomAspect,
    pub requested_count: Option<u32>,
    pub citation: Citation,
}

/// Broker incident identity is a distinct namespace from an insurer claim number.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BrokerIncidentId {
    pub broker_key: String,
    pub incident_reference: String,
}

/// One explicitly cited unit-to-broker-incident association.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IncidentAssociation {
    pub observation_id: String,
    pub building_key: String,
    pub unit: String,
    pub broker_incident: BrokerIncidentId,
    pub citation: Citation,
}

/// Insurer-local claim identity, never interchangeable with a broker reference.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InsurerClaimId {
    pub insurer_key: String,
    pub claim_number: String,
}

/// This model contains no supported insurer lifecycle evidence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClaimLifecycle {
    Unknown,
}

/// A separately cited insurer claim association with explicitly unknown lifecycle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InsurerClaim {
    pub observation_id: String,
    pub building_key: String,
    pub claim: InsurerClaimId,
    pub units: Vec<String>,
    /// Present only when documentary evidence explicitly links the namespaces.
    pub broker_incident: Option<BrokerIncidentId>,
    pub lifecycle: ClaimLifecycle,
    pub event_date: Option<String>,
    pub citation: Citation,
}

/// Broker statements are scoped to named incident references and an explicit date.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BrokerStatementStatus {
    NoFormalSubmissionAsOf,
    ConsolidationProposed,
}

/// A statement about exactly these broker files, never all insurer claims.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BrokerStatement {
    pub observation_id: String,
    pub building_key: String,
    pub broker_key: String,
    pub incident_references: Vec<String>,
    pub status: BrokerStatementStatus,
    pub as_of_date: String,
    pub citation: Citation,
}

/// An asserted actual annex document and its explicit unit coverage.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HeatingAnnex {
    pub observation_id: String,
    pub building_key: String,
    pub annex_key: String,
    pub units: Vec<String>,
    pub citation: Citation,
}

/// Strict asserted snapshot payload stored at manifest.property_evidence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PropertyEvidence {
    pub model: PropertyModel,
    pub documents: Vec<PropertyDocument>,
    #[serde(default)]
    pub invoice_revisions: Vec<InvoiceRevision>,
    #[serde(default)]
    pub payment_acknowledgments: Vec<PaymentAcknowledgment>,
    #[serde(default)]
    pub intercom_observations: Vec<IntercomObservation>,
    #[serde(default)]
    pub incident_associations: Vec<IncidentAssociation>,
    #[serde(default)]
    pub insurer_claims: Vec<InsurerClaim>,
    #[serde(default)]
    pub broker_statements: Vec<BrokerStatement>,
    #[serde(default)]
    pub heating_annexes: Vec<HeatingAnnex>,
}
