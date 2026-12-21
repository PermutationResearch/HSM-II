//! Complete documentary answers. No field is silently discarded during reconciliation.

use super::model::{
    BrokerStatement, HeatingAnnex, IncidentAssociation, InsurerClaim, IntercomObservation,
    InvoiceId, InvoiceRevision, PaymentAcknowledgment, PaymentAcknowledgmentStatus,
};
use serde::{Deserialize, Serialize};

/// Supported answer family, distinct from explicitly refused current-state queries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnswerKind {
    SelectedInvoiceReconciliation,
    InvoicePaymentReview,
    HeatingAnnexCoverage,
    DatedIntercomObservations,
    IncidentAssociations,
}

/// Explicit limits retained in the canonical answer and human gold comparison.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Refusal {
    AmountDifferenceCauseNotEstablished,
    BankSettlementNotVerified,
    CurrencyUnverified,
    CurrentOpenClaimCountNotEstablished,
    CurrentPendingCountNotEstablished,
    NoFreshPayableInferred,
    PayerAuthorityNotEstablished,
    PaymentNotEstablished,
    PhysicalCashNotVerified,
    VendorWideBalanceNotEstablished,
}

/// Totals for one explicitly verified currency, never across unknown units.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CurrencyTotal {
    pub currency: String,
    pub invoice_face_total: String,
    /// None if any selected invoice in this currency lacks an acknowledgment.
    pub acknowledged_payment_total: Option<String>,
    /// None if any corresponding acknowledgment omits a numeric invoice balance.
    pub reported_invoice_balance_total: Option<String>,
}

/// Why a payment's currency is known or remains unverified.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CurrencyBasis {
    AcknowledgmentExplicit,
    LinkedInvoiceFace,
    Unverified,
}

/// Comparison of two reported numbers, with monetary alignment stated separately.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PaymentComparison {
    pub invoice: InvoiceId,
    pub invoice_revision: u32,
    pub payment_observation_id: String,
    pub face_total: String,
    pub payment_amount: String,
    /// Reported numeric payment amount minus latest invoice face, without rounding.
    pub numeric_amount_difference: String,
    pub effective_payment_currency: Option<String>,
    pub payment_currency_basis: CurrencyBasis,
    /// Present only when invoice face and payment units are explicitly aligned.
    pub difference_currency: Option<String>,
    pub reported_status: PaymentAcknowledgmentStatus,
    pub reported_invoice_balance: Option<String>,
}

/// Whole bounded answer. Arrays not relevant to this family are explicitly empty.
///
/// The source observations retain dates, channels, aspects, statuses and citations.
/// Reference counts are historical documentary identifiers, never current open inventory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PropertyAnswer {
    pub kind: AnswerKind,
    pub building_key: String,
    pub invoice_revisions: Vec<InvoiceRevision>,
    pub payment_acknowledgments: Vec<PaymentAcknowledgment>,
    pub intercom_observations: Vec<IntercomObservation>,
    pub incident_associations: Vec<IncidentAssociation>,
    pub insurer_claims: Vec<InsurerClaim>,
    pub broker_statements: Vec<BrokerStatement>,
    pub heating_annexes: Vec<HeatingAnnex>,
    pub currency_totals: Vec<CurrencyTotal>,
    pub payment_comparisons: Vec<PaymentComparison>,
    pub matched_unit_count: Option<u32>,
    pub broker_incident_reference_count: Option<u32>,
    pub insurer_claim_reference_count: Option<u32>,
    pub annex_distinct_unit_count: Option<u32>,
    pub refusals: Vec<Refusal>,
}
