//! Closed frontend schema. Complete answer leaves cannot hide evidence or refusals.

use serde_json::{json, Value};

/// GraphQL input vocabulary; output scalars preserve the complete governed response.
pub const SDL: &str = r#"scalar StructuredEvidence
scalar GovernedMeasurements
schema { query: Query }
type Query {
  propertyEvidence(input: PropertyEvidenceInput!): PropertyEvidenceResult!
  boundPropertyEvidence(input: BoundPropertyEvidenceInput!): PropertyEvidenceResult!
  recordedOrders(input: RecordedOrdersInput!): RecordedOrdersResult!
}
type PropertyEvidenceResult { answer: StructuredEvidence! }
type RecordedOrdersResult { measurements: GovernedMeasurements! }
input RecordedOrdersInput {
  metric: Metric!
  currency: String!
  recorded_from: String!
  recorded_to: String!
  dimensions: [Dimension!]
  status: String
}
enum Metric { order_count recorded_amount_total recorded_amount_average }
enum Dimension { customer_segment order_status recorded_day }
input PropertyEvidenceInput {
  snapshot_id: String!
  building_key: String!
  question: PropertyQuestionInput!
}
input BoundPropertyEvidenceInput {
  snapshot_id: String!
  building_key: String!
  question: PropertyQuestionInput!
  freshness: SnapshotFreshnessInput!
}
input SnapshotFreshnessInput { mode: SnapshotFreshnessMode! max_age_seconds: Int }
enum SnapshotFreshnessMode { historical_snapshot recent_snapshot }
input InvoiceIdentityInput { supplier_key: String! invoice_number: String! }
input PropertyQuestionInput {
  kind: PropertyQuestionKind!
  invoices: [InvoiceIdentityInput!]
  invoice: InvoiceIdentityInput
  annex_key: String
  units: [String!]
  through_date: String
}
enum PropertyQuestionKind {
  selected_invoice_reconciliation invoice_payment_review heating_annex_coverage
  dated_intercom_observations incident_associations current_pending_count
  current_open_claim_count payment_action
}
"#;

/// Strict JSON envelope schema for model-facing compile requests.
pub fn query_schema() -> Value {
    json!({"type":"object","properties":{
        "language":{"type":"string","enum":["graphql"]},
        "document":{"type":"string","minLength":1,"maxLength":32768,"description":"One complete query only. Property example: query($input:PropertyEvidenceInput!){propertyEvidence(input:$input){answer}}. Orders example: query($input:RecordedOrdersInput!){recordedOrders(input:$input){measurements}}. Retained-byte example: query($input:BoundPropertyEvidenceInput!){boundPropertyEvidence(input:$input){answer}}. Bound input adds mandatory freshness mode; recent_snapshot max_age_seconds is a bounded Int. Input field names and enum values use the existing snake_case JSON vocabulary; property input excludes model. Aliases, directives, fragments and partial answer selections are refused."},
        "variables":{"type":"object","maxProperties":32},
        "operation_name":{"type":["string","null"]}
    },"required":["language","document"],"additionalProperties":false})
}
