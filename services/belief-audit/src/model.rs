//! Versioned receipt types and validation, compatible with the original v2 log.

use chrono::{DateTime, Datelike, SecondsFormat, Utc};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::time::SystemTime;

use crate::{Error, Result};

/// Receipt and projection format shared with existing v2 archives.
pub const VERSION: &str = "belief-audit.v2";

pub(crate) const DIMENSIONS: [&str; 5] = [
    "problem",
    "urgency",
    "budget_owner",
    "alternative",
    "willingness_to_pay",
];
const SOURCES: [&str; 7] = [
    "sales_call",
    "email",
    "crm_note",
    "stripe",
    "support_ticket",
    "churn_note",
    "x_reply",
];
const SIGNALS: [&str; 9] = [
    "statement",
    "compliment",
    "problem_observed",
    "dated_next_step",
    "second_call_booked",
    "budget_owner_introduced",
    "alternative_in_use",
    "explicit_rejection",
    "renewal_lapsed",
];

/// Identity of one customer's demand hypothesis stream.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scope {
    pub company_id: String,
    pub workflow_id: String,
    pub workflow_version: String,
    pub customer_id: String,
}

impl Scope {
    /// Refuse empty stream identifiers.
    pub fn validate(&self) -> Result<()> {
        for (value, field) in [
            (&self.company_id, "company_id"),
            (&self.workflow_id, "workflow_id"),
            (&self.workflow_version, "workflow_version"),
            (&self.customer_id, "customer_id"),
        ] {
            nonempty(value, field)?;
        }
        Ok(())
    }
}

/// An operator-attested observation from exported customer history.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HistoryItem {
    pub source_type: String,
    pub source_id: String,
    pub evidence_ref: String,
    pub occurred_at: String,
    pub dimension: String,
    pub claim: String,
    pub excerpt: String,
    pub signal: String,
    pub stance: String,
    #[serde(default)]
    pub supersedes_id: Option<String>,
}

/// An explicitly imported commercial receipt, separate from history statements.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommercialItem {
    pub source_id: String,
    pub evidence_ref: String,
    pub occurred_at: String,
    pub kind: String,
    pub source_authority: String,
    pub confidence: String,
    #[serde(default)]
    pub supersedes_id: Option<String>,
}

/// The two evidence families stored in the same append-only log.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "item", rename_all = "snake_case")]
pub enum Event {
    History(HistoryItem),
    Commercial(CommercialItem),
}

impl Event {
    pub(crate) fn normalize(&mut self, now: DateTime<Utc>) -> Result<()> {
        let occurred = utc_text(self.validate_at(now)?);
        match self {
            Self::History(item) => item.occurred_at = occurred,
            Self::Commercial(item) => item.occurred_at = occurred,
        }
        Ok(())
    }

    fn validate_at(&self, now: DateTime<Utc>) -> Result<DateTime<Utc>> {
        let occurred = parse_time(self.occurred_at())?;
        if occurred > now {
            return Err(Error::invalid("occurred_at cannot be in the future"));
        }
        if let Some(id) = self.supersedes_id() {
            nonempty(id, "supersedes_id")?;
        }
        match self {
            Self::History(item) => {
                for (value, field) in [
                    (&item.source_type, "source_type"),
                    (&item.source_id, "source_id"),
                    (&item.evidence_ref, "evidence_ref"),
                    (&item.dimension, "dimension"),
                    (&item.claim, "claim"),
                    (&item.excerpt, "excerpt"),
                    (&item.signal, "signal"),
                    (&item.stance, "stance"),
                ] {
                    nonempty(value, field)?;
                }
                if !SOURCES.contains(&item.source_type.as_str())
                    || !DIMENSIONS.contains(&item.dimension.as_str())
                {
                    return Err(Error::invalid(
                        "unsupported history source_type or dimension",
                    ));
                }
                if !SIGNALS.contains(&item.signal.as_str())
                    || !matches!(item.stance.as_str(), "supports" | "opposes")
                {
                    return Err(Error::invalid("unsupported signal or stance"));
                }
                let dimension = match item.signal.as_str() {
                    "problem_observed" => Some("problem"),
                    "dated_next_step" | "second_call_booked" => Some("urgency"),
                    "budget_owner_introduced" => Some("budget_owner"),
                    "alternative_in_use" => Some("alternative"),
                    _ => None,
                };
                if dimension.is_some_and(|expected| item.dimension != expected) {
                    return Err(Error::invalid("signal does not match its dimension"));
                }
                if matches!(
                    item.signal.as_str(),
                    "explicit_rejection" | "renewal_lapsed"
                ) && item.stance != "opposes"
                {
                    return Err(Error::invalid(
                        "rejection and lapse must oppose the hypothesis",
                    ));
                }
            }
            Self::Commercial(item) => {
                for (value, field) in [
                    (&item.source_id, "source_id"),
                    (&item.evidence_ref, "evidence_ref"),
                    (&item.kind, "kind"),
                    (&item.source_authority, "source_authority"),
                    (&item.confidence, "confidence"),
                ] {
                    nonempty(value, field)?;
                }
                if !matches!(
                    item.kind.as_str(),
                    "paid_pilot_accepted"
                        | "payment_received"
                        | "contract_signed"
                        | "renewal"
                        | "expansion"
                        | "explicit_rejection"
                        | "internal_value_estimate"
                        | "llm_score"
                ) {
                    return Err(Error::invalid("unsupported commercial evidence kind"));
                }
                if !matches!(
                    item.source_authority.as_str(),
                    "paid_pilot_contract"
                        | "payment_receipt"
                        | "signed_contract"
                        | "crm_stage"
                        | "renewal_record"
                        | "expansion_record"
                        | "customer_rejection"
                        | "internal_estimate"
                        | "llm_claim"
                ) {
                    return Err(Error::invalid("unsupported commercial source authority"));
                }
                if !matches!(
                    item.confidence.as_str(),
                    "verified" | "high" | "medium" | "low" | "unknown"
                ) {
                    return Err(Error::invalid("unsupported commercial confidence"));
                }
            }
        }
        Ok(occurred)
    }

    pub(crate) fn occurred_at(&self) -> &str {
        match self {
            Self::History(item) => &item.occurred_at,
            Self::Commercial(item) => &item.occurred_at,
        }
    }

    pub(crate) fn supersedes_id(&self) -> Option<&str> {
        match self {
            Self::History(item) => item.supersedes_id.as_deref(),
            Self::Commercial(item) => item.supersedes_id.as_deref(),
        }
    }

    pub(crate) fn kind(&self) -> &'static str {
        match self {
            Self::History(_) => "history",
            Self::Commercial(_) => "commercial",
        }
    }

    pub(crate) fn source_key(&self, scope: &Scope) -> Result<String> {
        match self {
            Self::History(item) => digest_value(json!([
                scope,
                "history",
                item.source_id,
                item.source_type,
                item.dimension
            ])),
            Self::Commercial(item) => digest_value(json!([
                scope,
                "commercial",
                item.source_id,
                item.source_authority
            ])),
        }
    }
}

/// A stable receipt whose identity and knowledge time survive export and restore.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Record {
    pub id: String,
    pub version: String,
    pub scope: Scope,
    #[serde(flatten)]
    pub event: Event,
    pub recorded_at: String,
    pub content_digest: String,
}

impl<'de> Deserialize<'de> for Record {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        // A flat wire object is intentional. serde's deny_unknown_fields cannot
        // be combined with flatten, so validate its envelope before the event.
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct WireRecord {
            id: String,
            version: String,
            scope: Scope,
            kind: String,
            item: Value,
            recorded_at: String,
            content_digest: String,
        }
        let wire = WireRecord::deserialize(deserializer)?;
        let event = match wire.kind.as_str() {
            "history" => {
                Event::History(serde_json::from_value(wire.item).map_err(serde::de::Error::custom)?)
            }
            "commercial" => Event::Commercial(
                serde_json::from_value(wire.item).map_err(serde::de::Error::custom)?,
            ),
            _ => return Err(serde::de::Error::custom("unsupported event kind")),
        };
        Ok(Self {
            id: wire.id,
            version: wire.version,
            scope: wire.scope,
            event,
            recorded_at: wire.recorded_at,
            content_digest: wire.content_digest,
        })
    }
}

impl Record {
    pub(crate) fn validate(&self, now: DateTime<Utc>) -> Result<()> {
        if self.version != VERSION {
            return Err(Error::conflict("unsupported or incomplete receipt record"));
        }
        nonempty(&self.id, "receipt ID")?;
        self.scope.validate()?;
        let recorded = parse_time(&self.recorded_at)?;
        if recorded > now {
            return Err(Error::conflict("receipt recording time cannot be future"));
        }
        let occurred = self.event.validate_at(recorded)?;
        if utc_text(occurred) != self.event.occurred_at() || self.digest()? != self.content_digest {
            return Err(Error::conflict("receipt integrity mismatch"));
        }
        Ok(())
    }

    pub(crate) fn refresh_digest(&mut self) -> Result<()> {
        self.content_digest = self.digest()?;
        Ok(())
    }

    fn digest(&self) -> Result<String> {
        let mut value = serde_json::to_value(self)?;
        if let Some(object) = value.as_object_mut() {
            object.remove("content_digest");
        }
        digest_value(value)
    }
}

pub(crate) fn now() -> DateTime<Utc> {
    SystemTime::now().into()
}

pub(crate) fn utc_text(value: DateTime<Utc>) -> String {
    value.to_rfc3339_opts(SecondsFormat::Micros, true)
}

pub(crate) fn parse_time(value: &str) -> Result<DateTime<Utc>> {
    let bytes = value.as_bytes();
    let invalid = || {
        Error::invalid("timestamps must be RFC3339 with timezone and at most microsecond precision")
    };
    if !value.is_ascii() || bytes.len() < 20 {
        return Err(invalid());
    }
    for index in [0, 1, 2, 3, 5, 6, 8, 9, 11, 12, 14, 15, 17, 18] {
        if !bytes[index].is_ascii_digit() {
            return Err(invalid());
        }
    }
    if bytes[4] != b'-'
        || bytes[7] != b'-'
        || bytes[10] != b'T'
        || bytes[13] != b':'
        || bytes[16] != b':'
        || &bytes[17..19] > b"59"
    {
        return Err(invalid());
    }
    let zone_start = if bytes.last() == Some(&b'Z') {
        bytes.len() - 1
    } else {
        if bytes.len() < 25 {
            return Err(invalid());
        }
        let start = bytes.len() - 6;
        if !matches!(bytes[start], b'+' | b'-')
            || bytes[start + 3] != b':'
            || ![start + 1, start + 2, start + 4, start + 5]
                .iter()
                .all(|&index| bytes[index].is_ascii_digit())
        {
            return Err(invalid());
        }
        start
    };
    if zone_start != 19
        && (!(21..=26).contains(&zone_start)
            || bytes[19] != b'.'
            || !bytes[20..zone_start].iter().all(u8::is_ascii_digit))
    {
        return Err(invalid());
    }
    let time = DateTime::parse_from_rfc3339(value)
        .map_err(|_| Error::invalid("invalid RFC3339 timestamp"))?
        .with_timezone(&Utc);
    if !(1..=9999).contains(&time.year()) {
        return Err(invalid());
    }
    Ok(time)
}

pub(crate) fn canonical<T: Serialize>(value: &T) -> Result<String> {
    let mut value = serde_json::to_value(value)?;
    // Host applications may enable serde_json/preserve_order through feature
    // unification. Canonical receipts must remain independent of that choice.
    value.sort_all_objects();
    Ok(serde_json::to_string(&value)?)
}

pub(crate) fn digest<T: Serialize>(value: &T) -> Result<String> {
    digest_value(serde_json::to_value(value)?)
}

pub(crate) fn digest_value(mut value: Value) -> Result<String> {
    // Consume an already constructed wire value instead of cloning the entire
    // receipt set through serde_json::to_value a second time.
    value.sort_all_objects();
    Ok(format!(
        "sha256:{:x}",
        Sha256::digest(serde_json::to_vec(&value)?)
    ))
}

fn nonempty(value: &str, field: &str) -> Result<()> {
    if value.trim().is_empty() {
        return Err(Error::invalid(format!("{field} must be a nonempty string")));
    }
    Ok(())
}

pub(crate) fn commercial_qualifies(item: &CommercialItem) -> bool {
    if !matches!(item.confidence.as_str(), "verified" | "high") {
        return false;
    }
    match item.kind.as_str() {
        "payment_received" => item.source_authority == "payment_receipt",
        "paid_pilot_accepted" => matches!(
            item.source_authority.as_str(),
            "paid_pilot_contract" | "payment_receipt"
        ),
        "contract_signed" => matches!(
            item.source_authority.as_str(),
            "signed_contract" | "crm_stage"
        ),
        "renewal" => matches!(
            item.source_authority.as_str(),
            "renewal_record" | "crm_stage"
        ),
        "expansion" => matches!(
            item.source_authority.as_str(),
            "expansion_record" | "crm_stage"
        ),
        "explicit_rejection" => matches!(
            item.source_authority.as_str(),
            "customer_rejection" | "crm_stage"
        ),
        _ => false,
    }
}
