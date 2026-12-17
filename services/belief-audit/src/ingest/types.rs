//! Raw source history and explicitly grounded extraction proposals.

use crate::model::{digest, now, parse_time, utc_text};
use crate::{Error, Record, Result, Scope};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

/// One decoded customer-history artifact, before any interpretation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RawDocument {
    pub source_type: String,
    pub source_id: String,
    pub evidence_ref: String,
    pub occurred_at: String,
    pub text: String,
    #[serde(default = "empty_metadata")]
    pub metadata: Value,
}

fn empty_metadata() -> Value {
    serde_json::json!({})
}

impl RawDocument {
    /// Validate and canonicalize occurrence time without interpreting the text.
    pub fn normalize(&mut self) -> Result<()> {
        for value in [
            &self.source_type,
            &self.source_id,
            &self.evidence_ref,
            &self.text,
        ] {
            if value.trim().is_empty() {
                return Err(Error::invalid("raw source fields must be nonempty"));
            }
        }
        if !matches!(
            self.source_type.as_str(),
            "sales_call"
                | "email"
                | "crm_note"
                | "stripe"
                | "support_ticket"
                | "churn_note"
                | "x_reply"
        ) {
            return Err(Error::invalid("unsupported raw source type"));
        }
        let occurred = parse_time(&self.occurred_at)?;
        if occurred > now() {
            return Err(Error::invalid("raw source occurrence cannot be future"));
        }
        if !self.metadata.is_object() {
            return Err(Error::invalid("raw metadata must be an object"));
        }
        self.occurred_at = utc_text(occurred);
        Ok(())
    }

    /// Content identity, including provenance and original decoded text.
    pub fn digest(&self) -> Result<String> {
        digest(self)
    }
}

/// Stable, user-editable hypothesis identity for each demand dimension.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Hypotheses(pub BTreeMap<String, String>);

impl Default for Hypotheses {
    fn default() -> Self {
        Self(
            [
                ("problem", "Customer experiences the workflow problem"),
                ("urgency", "Customer needs this workflow soon"),
                (
                    "budget_owner",
                    "Customer has an identified budget owner for this workflow",
                ),
                (
                    "alternative",
                    "Customer currently uses an alternative for this workflow",
                ),
                (
                    "willingness_to_pay",
                    "Customer is willing to pay for this workflow",
                ),
            ]
            .into_iter()
            .map(|(k, v)| (k.into(), v.into()))
            .collect(),
        )
    }
}

impl Hypotheses {
    pub fn validate(&self) -> Result<()> {
        if self.0.is_empty() {
            return Err(Error::invalid("at least one hypothesis is required"));
        }
        for (dimension, claim) in &self.0 {
            if !matches!(
                dimension.as_str(),
                "problem" | "urgency" | "budget_owner" | "alternative" | "willingness_to_pay"
            ) || claim.trim().is_empty()
            {
                return Err(Error::invalid(
                    "hypotheses require valid dimensions and nonempty claims",
                ));
            }
        }
        Ok(())
    }
}

/// An extraction proposal. It cannot express payment authority or verified acts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Candidate {
    pub dimension: String,
    pub stance: String,
    pub quote: String,
    #[serde(default)]
    pub compliment: bool,
    #[serde(default)]
    pub reason: String,
}

impl Candidate {
    /// Locate the exact quote in the retained source, returning UTF-8 byte offsets.
    pub fn ground(
        &self,
        document: &RawDocument,
        hypotheses: &Hypotheses,
    ) -> Result<(usize, usize)> {
        if !hypotheses.0.contains_key(&self.dimension)
            || !matches!(self.stance.as_str(), "supports" | "opposes")
            || self.quote.trim().is_empty()
        {
            return Err(Error::invalid(
                "extraction proposal has invalid dimension, stance or quote",
            ));
        }
        let start = document
            .text
            .find(&self.quote)
            .ok_or_else(|| Error::invalid("extraction quote is not present in its source"))?;
        Ok((start, start + self.quote.len()))
    }
}

/// An interchangeable deterministic or model-backed proposal producer.
pub trait Extractor {
    fn name(&self) -> &str;
    fn extract(&self, document: &RawDocument, hypotheses: &Hypotheses) -> Result<Vec<Candidate>>;
}

/// Immutable raw-source receipt retained alongside derived evidence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceReceipt {
    pub id: String,
    pub scope: Scope,
    pub document: RawDocument,
    pub content_digest: String,
    pub recorded_at: String,
}

/// Exact extraction result, version, quotes, and emitted evidence lineage.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExtractionReceipt {
    pub id: String,
    pub source_id: String,
    pub extractor: String,
    pub hypotheses: Hypotheses,
    pub candidates: Vec<Candidate>,
    pub evidence_ids: Vec<String>,
    pub recorded_at: String,
    /// Why the extractor was not offered this source; absent when it was.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skipped: Option<String>,
}

/// One complete ingestion result; raw sources with no claims still have receipts.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IngestResult {
    pub sources: Vec<SourceReceipt>,
    pub extractions: Vec<ExtractionReceipt>,
    pub evidence: Vec<Record>,
}

/// Portable recovery bundle retaining both raw and interpreted evidence.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Archive {
    pub format: String,
    pub evidence: Vec<Record>,
    pub sources: Vec<SourceReceipt>,
    pub extractions: Vec<ExtractionReceipt>,
}
