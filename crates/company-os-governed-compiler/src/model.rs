//! Closed, versioned business vocabulary. No executable expression comes from a request.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// The initial domain model, reviewed as code and still requiring operator approval for use.
pub const MODEL_VERSION: &str = "company_os.recorded_orders.v1";

/// Supported measures at one stored order per row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Metric {
    /// Number of stored orders, including orders with missing amounts.
    OrderCount,
    /// Sum of stored amounts in the requested currency, with no status exclusions.
    RecordedAmountTotal,
    /// Sum divided by order count; incomplete monetary data is refused.
    RecordedAmountAverage,
}

impl Metric {
    pub(crate) fn key(self) -> &'static str {
        match self {
            Self::OrderCount => "order_count",
            Self::RecordedAmountTotal => "recorded_amount_total",
            Self::RecordedAmountAverage => "recorded_amount_average",
        }
    }

    pub(crate) fn expression(self) -> &'static str {
        match self {
            Self::OrderCount => "COUNT(*)",
            Self::RecordedAmountTotal => "SUM(amount)",
            Self::RecordedAmountAverage => "SUM(amount) / NULLIF(COUNT(*), 0)",
        }
    }

    pub(crate) fn requires_amount(self) -> bool {
        self != Self::OrderCount
    }
}

/// Supported grouping dimensions. Product attribution has no defined order-line source.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Dimension {
    /// Current customer source-record segment in the same tenant/source; unmatched values stay null.
    CustomerSegment,
    /// Stored status, without interpreting provider-specific status vocabulary.
    OrderStatus,
    /// UTC calendar day of ingestion, not the date the customer placed the order.
    RecordedDay,
}

impl Dimension {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::CustomerSegment => "customer_segment",
            Self::OrderStatus => "order_status",
            Self::RecordedDay => "recorded_day",
        }
    }

    pub(crate) fn expression(self) -> &'static str {
        match self {
            Self::CustomerSegment => "c.segment",
            Self::OrderStatus => "o.status",
            Self::RecordedDay => "(o.created_at AT TIME ZONE 'UTC')::date::text",
        }
    }
}

/// Describe the exact model available to a caller, including its business limitations.
pub fn describe_model() -> Value {
    json!({
        "version": MODEL_VERSION,
        "semantic_manifest": crate::semantic_manifest(),
        "model_digest": crate::semantic_manifest_digest(),
        "measurement_codec": "plain decimal strings, exact lexical normalization without financial rounding",
        "grain": "one stored company_orders.id; one non-null source per request",
        "time": "company_orders.created_at is ingestion time; UTC half-open intervals",
        "metrics": [
            {"key": "order_count", "expression": Metric::OrderCount.expression(), "unit": "orders"},
            {"key": "recorded_amount_total", "expression": Metric::RecordedAmountTotal.expression(), "unit": "requested currency"},
            {"key": "recorded_amount_average", "expression": Metric::RecordedAmountAverage.expression(), "unit": "requested currency per order"}
        ],
        "dimensions": ["customer_segment", "order_status", "recorded_day"],
        "relationships": [{
            "key": "orders.customer_same_source",
            "from": "company_orders",
            "to": "company_customer_source_records",
            "keys": ["company_id", "source_id", "customer_external_id = external_id"],
            "cardinality": "many_to_one",
            "join": "left",
            "uniqueness": "checked in the generated query; duplicates make as_of null"
        }],
        "limits": {"dimensions": 2, "groups": 500},
        "limitations": [
            "Draft candidates only; this compiler grants no execution authority.",
            "All statuses included unless an exact status filter is supplied.",
            "Amounts are stored double precision values converted individually to numeric; original accounting precision cannot be recovered.",
            "Customer segments are current per-source values, not historical dimension snapshots.",
            "No currency conversion, revenue recognition, product allocation, or cross-source identity matching."
        ]
    })
}
