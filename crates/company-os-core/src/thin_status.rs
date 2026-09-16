//! The thin degraded status protocol (bead hsm-doctrine-thin-status-protocol-b60z).
//!
//! Fat and thin are two renderings of ONE contract. The fat form is the
//! registered JSON (`hsm.company_os.thin_status.v1`); the thin form is a
//! fixed-order, tagged-line wire text for degraded conditions — long
//! context, failing tools, a drifting model — where nested JSON is exactly
//! what stops parsing reliably. Everything expressible thin maps losslessly
//! onto the fat form and back; thin is a rendering, never a second contract.
//!
//! Format (order is fixed; omitted optional lines are skipped, never
//! reordered — omit lines, don't delete them from the contract):
//!
//! ```text
//! A=executing            ack rung (required, first)
//! R=tool_timeout         reason code (optional)
//! E=task_events:42       evidence pointer (optional)
//! N=retry_once           next action (optional)
//! I1=first item          indexed repeats (optional, dense from 1)
//! I2=second item
//! ```
//!
//! The parser is strict and fails closed: unknown tags, out-of-order lines,
//! duplicates, sparse item numbering (`I1`,`I3`), or control characters in a
//! value all refuse rather than guess — a degraded channel is precisely
//! where a lenient parser silently invents meaning.
//!
//! The harness — never the model — decides when to drop to thin:
//! [`DegradedSignals::should_drop_to_thin`] evaluates the documented
//! thresholds and the caller logs the returned reason with the switch.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::ack::AckLevel;

/// Schema identity of the fat rendering.
pub const THIN_STATUS_SCHEMA: &str = "hsm.company_os.thin_status.v1";

/// Most indexed items a thin status may carry.
pub const THIN_MAX_ITEMS: usize = 16;
/// Longest single value (any line's right-hand side), in bytes.
pub const THIN_VALUE_MAX_BYTES: usize = 200;

/// Consecutive tool failures at which the harness drops to thin.
pub const DROP_TOOL_FAILURE_STREAK: u32 = 3;
/// Fraction of the context budget in use at which the harness drops to thin.
pub const DROP_CONTEXT_BUDGET_RATIO: f64 = 0.85;
/// Consecutive fat-output parse failures at which the harness drops to thin.
pub const DROP_PARSE_FAILURE_STREAK: u32 = 2;

/// One status message, independent of rendering.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThinStatus {
    pub ack: AckLevel,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_action: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<String>,
}

/// Why a thin message was refused. Fail closed: a refused message is a
/// parse failure the caller can count toward its own degraded signals.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ThinRejection {
    Empty,
    /// First line must be the ack rung.
    MissingAck,
    UnknownAck(String),
    UnknownTag(String),
    DuplicateTag(String),
    /// A tag appeared after a tag that must follow it.
    OutOfOrder(String),
    /// Items must be `I1..In` with no gaps.
    SparseItems {
        expected: usize,
        got: String,
    },
    TooManyItems {
        limit: usize,
    },
    ValueTooLong {
        tag: String,
        limit: usize,
    },
    /// Values are single-line printable text.
    ValueNotPrintable(String),
    MalformedLine(String),
}

impl std::fmt::Display for ThinRejection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Empty => write!(f, "thin status is empty"),
            Self::MissingAck => write!(f, "thin status must start with A=<ack rung>"),
            Self::UnknownAck(raw) => write!(f, "unknown ack rung {raw:?}"),
            Self::UnknownTag(tag) => write!(f, "unknown line tag {tag:?}"),
            Self::DuplicateTag(tag) => write!(f, "duplicate line tag {tag:?}"),
            Self::OutOfOrder(tag) => write!(f, "line tag {tag:?} out of fixed order"),
            Self::SparseItems { expected, got } => {
                write!(
                    f,
                    "item lines must be dense: expected I{expected}, got {got:?}"
                )
            }
            Self::TooManyItems { limit } => write!(f, "at most {limit} item lines"),
            Self::ValueTooLong { tag, limit } => {
                write!(f, "value for {tag:?} exceeds {limit} bytes")
            }
            Self::ValueNotPrintable(tag) => {
                write!(f, "value for {tag:?} contains control characters")
            }
            Self::MalformedLine(line) => write!(f, "malformed line {line:?}"),
        }
    }
}

fn check_value(tag: &str, value: &str) -> Result<(), ThinRejection> {
    if value.len() > THIN_VALUE_MAX_BYTES {
        return Err(ThinRejection::ValueTooLong {
            tag: tag.to_string(),
            limit: THIN_VALUE_MAX_BYTES,
        });
    }
    if value.chars().any(char::is_control) {
        return Err(ThinRejection::ValueNotPrintable(tag.to_string()));
    }
    Ok(())
}

impl ThinStatus {
    /// Builds a status, applying the same bounds the parser enforces so a
    /// value that cannot round-trip is refused at construction.
    pub fn new(
        ack: AckLevel,
        reason_code: Option<&str>,
        evidence: Option<&str>,
        next_action: Option<&str>,
        items: &[&str],
    ) -> Result<Self, ThinRejection> {
        let clean = |tag: &str, raw: Option<&str>| -> Result<Option<String>, ThinRejection> {
            match raw.map(str::trim).filter(|value| !value.is_empty()) {
                None => Ok(None),
                Some(value) => {
                    check_value(tag, value)?;
                    Ok(Some(value.to_string()))
                }
            }
        };
        if items.len() > THIN_MAX_ITEMS {
            return Err(ThinRejection::TooManyItems {
                limit: THIN_MAX_ITEMS,
            });
        }
        let mut cleaned_items = Vec::with_capacity(items.len());
        for (index, item) in items.iter().enumerate() {
            let item = item.trim();
            check_value(&format!("I{}", index + 1), item)?;
            cleaned_items.push(item.to_string());
        }
        Ok(Self {
            ack,
            reason_code: clean("R", reason_code)?,
            evidence: clean("E", evidence)?,
            next_action: clean("N", next_action)?,
            items: cleaned_items,
        })
    }

    /// The thin wire rendering: fixed order, omitted lines skipped.
    pub fn render_thin(&self) -> String {
        let mut out = format!("A={}", self.ack.slug());
        if let Some(reason) = &self.reason_code {
            out.push_str(&format!("\nR={reason}"));
        }
        if let Some(evidence) = &self.evidence {
            out.push_str(&format!("\nE={evidence}"));
        }
        if let Some(next_action) = &self.next_action {
            out.push_str(&format!("\nN={next_action}"));
        }
        for (index, item) in self.items.iter().enumerate() {
            out.push_str(&format!("\nI{}={item}", index + 1));
        }
        out
    }

    /// Strict inverse of [`ThinStatus::render_thin`].
    #[allow(clippy::excessive_nesting, reason = "bounded tagged-text parser")]
    pub fn parse_thin(text: &str) -> Result<Self, ThinRejection> {
        // Order rank per tag; items all share the final rank and must be dense.
        fn rank(tag: &str) -> Option<u8> {
            match tag {
                "A" => Some(0),
                "R" => Some(1),
                "E" => Some(2),
                "N" => Some(3),
                _ if tag.starts_with('I') => Some(4),
                _ => None,
            }
        }
        let mut ack = None;
        let mut reason_code = None;
        let mut evidence = None;
        let mut next_action = None;
        let mut items: Vec<String> = Vec::new();
        let mut last_rank = -1i16;
        let mut seen_first = false;
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let Some((tag, value)) = line.split_once('=') else {
                return Err(ThinRejection::MalformedLine(line.to_string()));
            };
            let tag = tag.trim();
            let value = value.trim();
            let Some(tag_rank) = rank(tag) else {
                return Err(ThinRejection::UnknownTag(tag.to_string()));
            };
            if !seen_first && tag != "A" {
                return Err(ThinRejection::MissingAck);
            }
            seen_first = true;
            if tag_rank != 4 {
                if i16::from(tag_rank) <= last_rank {
                    return Err(if i16::from(tag_rank) == last_rank {
                        ThinRejection::DuplicateTag(tag.to_string())
                    } else {
                        ThinRejection::OutOfOrder(tag.to_string())
                    });
                }
                last_rank = i16::from(tag_rank);
            } else {
                let expected = items.len() + 1;
                if tag != format!("I{expected}") {
                    return Err(ThinRejection::SparseItems {
                        expected,
                        got: tag.to_string(),
                    });
                }
                if items.len() == THIN_MAX_ITEMS {
                    return Err(ThinRejection::TooManyItems {
                        limit: THIN_MAX_ITEMS,
                    });
                }
                last_rank = 4;
            }
            check_value(tag, value)?;
            match tag {
                "A" => {
                    ack = Some(
                        AckLevel::parse(value)
                            .ok_or_else(|| ThinRejection::UnknownAck(value.to_string()))?,
                    );
                }
                "R" => reason_code = Some(value.to_string()),
                "E" => evidence = Some(value.to_string()),
                "N" => next_action = Some(value.to_string()),
                _ => items.push(value.to_string()),
            }
        }
        let Some(ack) = ack else {
            return Err(if seen_first {
                ThinRejection::MissingAck
            } else {
                ThinRejection::Empty
            });
        };
        Ok(Self {
            ack,
            reason_code,
            evidence,
            next_action,
            items,
        })
    }

    /// The fat rendering: the registered ledger payload.
    pub fn to_fat_json(&self) -> Value {
        let mut value = serde_json::to_value(self).expect("thin status serializes");
        value["schema"] = json!(THIN_STATUS_SCHEMA);
        value
    }

    /// Inverse of [`ThinStatus::to_fat_json`]; refuses a wrong or missing
    /// schema so a fat payload from another vocabulary cannot masquerade.
    pub fn from_fat_json(mut value: Value) -> Result<Self, String> {
        match value.get("schema").and_then(Value::as_str) {
            Some(THIN_STATUS_SCHEMA) => {}
            other => return Err(format!("expected {THIN_STATUS_SCHEMA}, got {other:?}")),
        }
        if let Some(map) = value.as_object_mut() {
            map.remove("schema");
        }
        serde_json::from_value(value).map_err(|error| error.to_string())
    }
}

/// Why the harness dropped to the thin protocol.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DropReason {
    ConsecutiveToolFailures,
    ContextBudgetPressure,
    FatParseFailures,
}

impl DropReason {
    pub fn slug(self) -> &'static str {
        match self {
            Self::ConsecutiveToolFailures => "consecutive_tool_failures",
            Self::ContextBudgetPressure => "context_budget_pressure",
            Self::FatParseFailures => "fat_parse_failures",
        }
    }
}

/// The degraded-condition observations the HARNESS holds. The model never
/// decides its own protocol; the caller evaluates these and logs the switch.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DegradedSignals {
    pub consecutive_tool_failures: u32,
    pub context_bytes_used: Option<u64>,
    pub context_bytes_budget: Option<u64>,
    pub fat_parse_failures: u32,
}

impl DegradedSignals {
    /// Whether the harness should drop to thin, and why. Reasons are checked
    /// in severity order; the first match wins so the logged trigger is
    /// deterministic.
    pub fn should_drop_to_thin(&self) -> Option<DropReason> {
        if self.consecutive_tool_failures >= DROP_TOOL_FAILURE_STREAK {
            return Some(DropReason::ConsecutiveToolFailures);
        }
        if self.fat_parse_failures >= DROP_PARSE_FAILURE_STREAK {
            return Some(DropReason::FatParseFailures);
        }
        if let (Some(used), Some(budget)) = (self.context_bytes_used, self.context_bytes_budget) {
            if budget > 0 && (used as f64) / (budget as f64) >= DROP_CONTEXT_BUDGET_RATIO {
                return Some(DropReason::ContextBudgetPressure);
            }
        }
        None
    }

    /// The loggable record of a switch decision: reason plus the observed
    /// signals that triggered it.
    pub fn drop_decision_json(&self, reason: DropReason) -> Value {
        json!({
            "schema": THIN_STATUS_SCHEMA,
            "event": "dropped_to_thin",
            "reason": reason.slug(),
            "signals": {
                "consecutive_tool_failures": self.consecutive_tool_failures,
                "context_bytes_used": self.context_bytes_used,
                "context_bytes_budget": self.context_bytes_budget,
                "fat_parse_failures": self.fat_parse_failures,
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn full_status() -> ThinStatus {
        ThinStatus::new(
            AckLevel::CannotExecute,
            Some("tool_timeout"),
            Some("task_events:42"),
            Some("retry_once"),
            &["probe connectivity", "check provider quota"],
        )
        .unwrap()
    }

    #[test]
    fn thin_render_parse_round_trips() {
        let status = full_status();
        let wire = status.render_thin();
        assert_eq!(
            wire,
            "A=cannot_execute\nR=tool_timeout\nE=task_events:42\nN=retry_once\nI1=probe connectivity\nI2=check provider quota"
        );
        assert_eq!(ThinStatus::parse_thin(&wire).unwrap(), status);

        // Minimal message: ack only.
        let minimal = ThinStatus::new(AckLevel::Executing, None, None, None, &[]).unwrap();
        assert_eq!(minimal.render_thin(), "A=executing");
        assert_eq!(ThinStatus::parse_thin("A=executing").unwrap(), minimal);
    }

    #[test]
    fn fat_and_thin_are_one_contract() {
        let status = full_status();
        let fat = status.to_fat_json();
        assert_eq!(fat["schema"], THIN_STATUS_SCHEMA);
        assert_eq!(ThinStatus::from_fat_json(fat.clone()).unwrap(), status);
        // thin -> struct -> fat -> struct -> thin, byte-identical.
        let reparsed = ThinStatus::from_fat_json(fat).unwrap();
        assert_eq!(reparsed.render_thin(), status.render_thin());

        let wrong_schema = json!({"schema": "hsm.other.v1", "ack": "executing"});
        assert!(ThinStatus::from_fat_json(wrong_schema).is_err());
    }

    #[test]
    fn parser_fails_closed_on_drift() {
        for (case, wire) in [
            ("empty", ""),
            ("prose", "everything is fine"),
            ("missing ack", "R=tool_timeout"),
            ("unknown tag", "A=executing\nX=surprise"),
            ("duplicate", "A=executing\nR=a\nR=b"),
            ("out of order", "A=executing\nN=retry\nR=late"),
            ("sparse items", "A=executing\nI1=a\nI3=c"),
            ("ad-hoc item", "A=executing\nI1.5=half"),
            ("unknown ack", "A=vibing"),
        ] {
            assert!(
                ThinStatus::parse_thin(wire).is_err(),
                "{case} must refuse: {wire:?}"
            );
        }
    }

    #[test]
    fn bounds_hold_in_both_directions() {
        let long = "x".repeat(THIN_VALUE_MAX_BYTES + 1);
        assert!(matches!(
            ThinStatus::new(AckLevel::Executing, Some(&long), None, None, &[]),
            Err(ThinRejection::ValueTooLong { .. })
        ));
        assert!(ThinStatus::parse_thin(&format!("A=executing\nR={long}")).is_err());

        let many: Vec<String> = (0..=THIN_MAX_ITEMS).map(|i| format!("item {i}")).collect();
        let refs: Vec<&str> = many.iter().map(String::as_str).collect();
        assert!(matches!(
            ThinStatus::new(AckLevel::Executing, None, None, None, &refs),
            Err(ThinRejection::TooManyItems { .. })
        ));
    }

    /// The acceptance simulation: a worker accumulates a tool-failure streak,
    /// the HARNESS decides to drop to thin (logged with its trigger), and the
    /// worker's thin-form status parses into the same typed structure the fat
    /// form yields.
    #[test]
    fn degraded_worker_drops_to_thin_and_round_trips() {
        let mut signals = DegradedSignals::default();
        for _ in 0..DROP_TOOL_FAILURE_STREAK {
            assert_eq!(signals.should_drop_to_thin(), None);
            signals.consecutive_tool_failures += 1;
        }
        let reason = signals.should_drop_to_thin().expect("streak must drop");
        assert_eq!(reason, DropReason::ConsecutiveToolFailures);
        let decision = signals.drop_decision_json(reason);
        assert_eq!(decision["reason"], "consecutive_tool_failures");
        assert_eq!(
            decision["signals"]["consecutive_tool_failures"],
            json!(DROP_TOOL_FAILURE_STREAK)
        );

        // The worker now emits thin; the harness parses it into the same
        // typed structure and can re-render the fat form losslessly.
        let emitted = "A=cannot_execute\nR=tool_timeout\nE=task_events:42\nN=retry_once";
        let parsed = ThinStatus::parse_thin(emitted).unwrap();
        assert_eq!(parsed.ack, AckLevel::CannotExecute);
        assert_eq!(
            ThinStatus::from_fat_json(parsed.to_fat_json()).unwrap(),
            parsed
        );
    }

    #[test]
    fn context_pressure_and_parse_failures_also_drop() {
        let context = DegradedSignals {
            context_bytes_used: Some(90),
            context_bytes_budget: Some(100),
            ..Default::default()
        };
        assert_eq!(
            context.should_drop_to_thin(),
            Some(DropReason::ContextBudgetPressure)
        );
        let parse = DegradedSignals {
            fat_parse_failures: DROP_PARSE_FAILURE_STREAK,
            ..Default::default()
        };
        assert_eq!(
            parse.should_drop_to_thin(),
            Some(DropReason::FatParseFailures)
        );
        let healthy = DegradedSignals {
            context_bytes_used: Some(10),
            context_bytes_budget: Some(100),
            ..Default::default()
        };
        assert_eq!(healthy.should_drop_to_thin(), None);
    }
}
