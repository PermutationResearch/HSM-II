//! Code-defined semantic declarations and byte-pinned repository evidence for human review.

use crate::{Metric, MODEL_VERSION};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Version of the semantic snapshot representation, independent of the business vocabulary.
pub const SEMANTIC_MANIFEST_VERSION: &str = "company_os.semantic_manifest.v1";

/// Role of a definition in the compiler's closed business vocabulary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DefinitionKind {
    /// A stored fact population.
    Entity,
    /// An aggregation at the declared fact grain.
    Metric,
    /// A grouping attribute.
    Dimension,
    /// A compiler-owned join law.
    Relationship,
    /// A required population constraint.
    Constraint,
}

/// Meaning of a definition's unit before a request binds a specific currency.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SemanticUnit {
    /// A stored order record.
    Order,
    /// Count of orders.
    Orders,
    /// The request's one currency, without conversion.
    RequestedCurrency,
    /// The request's currency divided by stored order count.
    RequestedCurrencyPerOrder,
    /// A text or null grouping value.
    Text,
    /// A UTC calendar day of ingestion.
    UtcDate,
    /// A population or relationship law with no numeric unit.
    NotApplicable,
}

/// Kind of repository source whose exact bytes support a semantic declaration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EvidenceKind {
    /// Database schema and migration law.
    Migration,
    /// Connector ingestion behavior.
    Ingestion,
    /// The compiler's emitted calculation or result codec.
    Compiler,
}

/// Exact repository bytes inspected when building the current semantic snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceEvidence {
    /// Stable reference used by definitions in this snapshot.
    pub key: String,
    /// Repository-relative path, not a machine-specific checkout path.
    pub path: String,
    /// SHA-256 of the complete source file's bytes at compilation.
    pub sha256: String,
    /// Role of the source.
    pub kind: EvidenceKind,
    /// Tables or functions relevant to review within the pinned file.
    pub locator: String,
}

/// Equality required by the one supported customer relationship.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RelationshipKey {
    /// Fact-side column.
    pub from: String,
    /// Dimension-side column.
    pub to: String,
}

/// The one supported, source-scoped customer join law.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SemanticRelationship {
    /// Stored fact table.
    pub from: String,
    /// Current per-source mirror, not the canonical profile's compatibility fields.
    pub to: String,
    /// Tenant, source and external identity must all agree.
    pub keys: Vec<RelationshipKey>,
    /// Supported cardinality, checked by the compiler's SQL at execution.
    pub cardinality: String,
    /// Left join preserves unmatched facts.
    pub join: String,
    /// Explicit refusal when duplicate non-null external keys exist in scope.
    pub ambiguity_rule: String,
}

/// A reviewable declaration whose semantics are implemented by this compiler's code.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SemanticDefinition {
    /// Stable business vocabulary key.
    pub key: String,
    /// Exact business model version.
    pub version: String,
    /// Role within the model.
    pub kind: DefinitionKind,
    /// Fact grain that must be preserved.
    pub grain: String,
    /// Unit before currency binding.
    pub unit: SemanticUnit,
    /// Meaning and interpretation limits.
    pub meaning: String,
    /// Compiler-owned formula, never supplied as executable input by a caller.
    pub formula: Option<String>,
    /// The relationship law, present only on the relationship declaration.
    pub relationship: Option<SemanticRelationship>,
    /// Keys into the snapshot's byte-pinned evidence list.
    pub evidence: Vec<String>,
}

/// An immutable semantic snapshot for review; it contains no certification or authority flag.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SemanticManifest {
    /// Serialization contract version.
    pub manifest_version: String,
    /// Business vocabulary version; source pins distinguish implementation revisions.
    pub model_version: String,
    /// The complete, deterministically ordered built-in declaration set.
    pub definitions: Vec<SemanticDefinition>,
    /// Exact repository source hashes, not live accounting evidence or training data.
    pub evidence: Vec<SourceEvidence>,
    /// Limits that remain true even after exact result encoding.
    pub limitations: Vec<String>,
}

fn source(
    key: &str,
    path: &str,
    kind: EvidenceKind,
    locator: &str,
    bytes: &[u8],
) -> SourceEvidence {
    SourceEvidence {
        key: key.into(),
        path: path.into(),
        kind,
        locator: locator.into(),
        sha256: format!("sha256:{:x}", Sha256::digest(bytes)),
    }
}

fn definition(
    key: &str,
    kind: DefinitionKind,
    unit: SemanticUnit,
    meaning: &str,
    formula: Option<&str>,
    evidence: &[&str],
) -> SemanticDefinition {
    SemanticDefinition {
        key: key.into(),
        version: MODEL_VERSION.into(),
        kind,
        grain: "one stored company_orders.id".into(),
        unit,
        meaning: meaning.into(),
        formula: formula.map(str::to_string),
        relationship: None,
        evidence: evidence.iter().map(|key| (*key).into()).collect(),
    }
}

/// Return the complete built-in model, including source hashes, for independent human review.
pub fn semantic_manifest() -> SemanticManifest {
    let mut definitions = vec![
        definition("recorded_orders", DefinitionKind::Entity, SemanticUnit::Order,
            "Stored orders from one company/source/currency within a UTC half-open ingestion period. All provider statuses are included unless an exact status binding is supplied.", None, &["business_schema", "ingestion", "sql_emitter"]),
        definition("order_count", DefinitionKind::Metric, SemanticUnit::Orders,
            "Count stored orders, including missing amounts; equal-valued orders remain distinct facts.", Some(Metric::OrderCount.expression()), &["business_schema", "ingestion", "model", "sql_emitter", "measurement_codec"]),
        definition("recorded_amount_total", DefinitionKind::Metric, SemanticUnit::RequestedCurrency,
            "Sum each stored finite float after individual text-to-numeric conversion. Missing/nonfinite amounts refuse publication. This is not recognized revenue.", Some(Metric::RecordedAmountTotal.expression()), &["business_schema", "ingestion", "model", "sql_emitter", "measurement_codec"]),
        definition("recorded_amount_average", DefinitionKind::Metric, SemanticUnit::RequestedCurrencyPerOrder,
            "Divide the stored numeric amount sum by stored order count, without a financial rounding rule. PostgreSQL numeric division determines represented precision.", Some(Metric::RecordedAmountAverage.expression()), &["business_schema", "ingestion", "model", "sql_emitter", "measurement_codec"]),
        definition("customer_segment", DefinitionKind::Dimension, SemanticUnit::Text,
            "Current segment on the same company's source mirror, not the historical segment or canonical profile. Unmatched facts retain a null segment.", Some("company_customer_source_records.segment"), &["customer_identity_law", "ingestion", "model", "sql_emitter"]),
        definition("order_status", DefinitionKind::Dimension, SemanticUnit::Text,
            "Stored provider status as text or null, with no business interpretation or implicit exclusion.", Some("company_orders.status"), &["business_schema", "ingestion", "model", "sql_emitter", "measurement_codec"]),
        definition("recorded_day", DefinitionKind::Dimension, SemanticUnit::UtcDate,
            "UTC calendar date of ingestion, not customer order placement time.", Some("(company_orders.created_at AT TIME ZONE 'UTC')::date::text"), &["business_schema", "ingestion", "model", "sql_emitter", "measurement_codec"]),
        definition("orders.customer_same_source", DefinitionKind::Relationship, SemanticUnit::NotApplicable,
            "Use per-source customer identity. Canonical company_customers.source_id/external_id are only primary-source compatibility fields and cannot define this join.", None, &["customer_identity_law", "ingestion", "sql_emitter"]),
        definition("orders.source_owned_by_company", DefinitionKind::Constraint, SemanticUnit::NotApplicable,
            "The selected company_business_sources.id must belong to the admitted company. Both company and source predicates apply to every fact/dimension scan; source identity alone is insufficient.", None, &["business_schema", "ingestion", "sql_emitter"]),
    ];
    definitions[7].relationship = Some(SemanticRelationship {
        from: "company_orders".into(), to: "company_customer_source_records".into(),
        keys: [("company_id", "company_id"), ("source_id", "source_id"), ("customer_external_id", "external_id")].map(|(from,to)| RelationshipKey { from: from.into(), to: to.into() }).into(),
        cardinality: "many_to_one".into(), join: "left".into(),
        ambiguity_rule: "Any duplicate external_id within the selected company/source invalidates as_of for every result row.".into(),
    });
    SemanticManifest {
        manifest_version: SEMANTIC_MANIFEST_VERSION.into(), model_version: MODEL_VERSION.into(), definitions,
        evidence: vec![
            source("business_schema", "migrations/20260706124500__company_business_data_layer.sql", EvidenceKind::Migration, "company_business_sources, company_orders", include_bytes!("../../../migrations/20260706124500__company_business_data_layer.sql")),
            source("customer_identity_law", "migrations/20260904070000__company_customer_source_records.sql", EvidenceKind::Migration, "per-source mirror identity and canonical compatibility fields", include_bytes!("../../../migrations/20260904070000__company_customer_source_records.sql")),
            source("ingestion", "src/company_os/business_data.rs", EvidenceKind::Ingestion, "ingest_orders, ingest_customers, resolve_canonical_customer", include_bytes!("../../../src/company_os/business_data.rs")),
            source("model", "crates/company-os-governed-compiler/src/model.rs", EvidenceKind::Compiler, "Metric, Dimension", include_bytes!("model.rs")),
            source("sql_emitter", "crates/company-os-governed-compiler/src/compile.rs", EvidenceKind::Compiler, "emit_sql, validate", include_bytes!("compile.rs")),
            source("measurement_codec", "crates/company-os-governed-compiler/src/measurement.rs", EvidenceKind::Compiler, "normalize_measurements, canonical_decimal", include_bytes!("measurement.rs")),
        ],
        limitations: vec![
            "Repository source pins describe code-defined behavior, not retained live source data, financial correctness, human approval or certification.".into(),
            "Orders store double precision amounts. Individual text-to-numeric conversion and lossless output cannot recover original accounting precision.".into(),
            "All metrics return PostgreSQL numeric/integer text. Normalization is lexical only: no floating-point conversion, tolerance, currency conversion or financial rounding.".into(),
            "Current customer segments are source-scoped, not historical dimension snapshots. Source freshness and human reconciliation remain runtime gates.".into(),
        ],
    }
}

/// Hash the full deterministic built-in snapshot, including byte-pinned repository evidence.
pub fn semantic_manifest_digest() -> String {
    // This concrete structure contains only infallibly serializable scalar/sequence fields.
    let bytes = serde_json::to_vec(&semantic_manifest()).expect("built-in manifest serializes");
    format!("sha256:{:x}", Sha256::digest(bytes))
}
