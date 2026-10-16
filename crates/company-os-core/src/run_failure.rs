//! Why an agent run ended badly, recorded on the run and routed to the
//! papercut ledger.
//!
//! A host settles its run by status. Before this record, a run could end in
//! `error` with nothing but a summary such as "desktop ACP session ended", so
//! the ledger counted failures it could not explain. Now every transition into
//! `error` carries a failure: the code the host reported, or
//! [`UNREPORTED_CODE`] stated by the server, so a silent host is itself a
//! visible, countable failure. A `cancelled` run carries one only when a reason
//! was given; an operator's plain cancel is not a failure.
//!
//! The same lane, status and code always produce the same papercut summary,
//! which is the ledger's fingerprint input, so repeats aggregate into one
//! recurring papercut instead of one row per run. The detail varies per run
//! and goes to the papercut's latest context instead.

use serde::Deserialize;
use serde_json::{json, Map, Value};

/// Key of the failure object inside `agent_runs.meta`. Only the server writes
/// it; a client meta patch that names it is stripped.
pub const FAILURE_META_KEY: &str = "failure";
pub const RUN_FAILURE_SCHEMA: &str = "hsm.agent_run_failure.v1";
/// Recorded when a run ends in `error` and its host reported no reason.
pub const UNREPORTED_CODE: &str = "host_reason_unreported";

const CODE_MAX_CHARS: usize = 64;
const DETAIL_MAX_CHARS: usize = 500;
const LANE_MAX_CHARS: usize = 100;

/// The `failure` object a host may send with a terminal status.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ReportedFailure {
    /// A stable machine code, such as `acp.stop_refusal`.
    pub code: String,
    /// Free text for this occurrence. The caller redacts secrets first.
    #[serde(default)]
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reporter {
    /// The run's host said why.
    Host,
    /// The server established it: a reconciler, or a host that said nothing.
    Server,
}

impl Reporter {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Host => "host",
            Self::Server => "server",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunFailure {
    pub code: String,
    pub detail: Option<String>,
    pub reported_by: Reporter,
}

/// What to append to the papercut ledger for one failed run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PapercutDraft {
    pub summary: String,
    pub context: Option<String>,
    pub category: &'static str,
    pub severity: &'static str,
}

impl RunFailure {
    /// Validate a host-reported failure. The code is trimmed and lowercased and
    /// must match `[a-z][a-z0-9_.-]{0,63}`; the detail is collapsed to one line
    /// and cut to 500 characters.
    pub fn reported(input: &ReportedFailure) -> Result<Self, &'static str> {
        let code = input.code.trim().to_ascii_lowercase();
        let mut chars = code.chars();
        let valid = chars.next().is_some_and(|first| first.is_ascii_lowercase())
            && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "_.-".contains(c))
            && code.chars().count() <= CODE_MAX_CHARS;
        if !valid {
            return Err("failure.code must match [a-z][a-z0-9_.-]{0,63}");
        }
        Ok(Self {
            code,
            detail: input.detail.as_deref().and_then(one_line),
            reported_by: Reporter::Host,
        })
    }

    /// A failure the server established, under one of its own codes.
    #[must_use]
    pub fn server(code: &str, detail: Option<&str>) -> Self {
        Self {
            code: code.to_owned(),
            detail: detail.and_then(one_line),
            reported_by: Reporter::Server,
        }
    }

    /// `{"failure": {...}}`, to merge into the run's `meta`.
    #[must_use]
    pub fn to_meta(&self) -> Value {
        let mut failure = Map::new();
        failure.insert("schema".into(), json!(RUN_FAILURE_SCHEMA));
        failure.insert("code".into(), json!(self.code));
        if let Some(detail) = &self.detail {
            failure.insert("detail".into(), json!(detail));
        }
        failure.insert("reported_by".into(), json!(self.reported_by.as_str()));
        json!({ FAILURE_META_KEY: failure })
    }

    /// The papercut for this failure on `external_system` ending in `status`.
    #[must_use]
    pub fn papercut(&self, external_system: &str, status: &str) -> PapercutDraft {
        let lane = bounded(external_system.trim(), LANE_MAX_CHARS);
        let (category, severity) = match status {
            "cancelled" => ("dead-end", "low"),
            _ => ("broken-tool", "medium"),
        };
        PapercutDraft {
            summary: format!("{lane} run ended {status}: {}", self.code),
            context: self.detail.clone(),
            category,
            severity,
        }
    }
}

/// The failure to record when a run moves into `status`: an `error` always
/// has one, a `cancelled` run only when a reason was reported, any other status
/// none.
#[must_use]
pub fn failure_for_transition(status: &str, reported: Option<RunFailure>) -> Option<RunFailure> {
    match status {
        "error" => Some(reported.unwrap_or_else(|| RunFailure::server(UNREPORTED_CODE, None))),
        "cancelled" => reported,
        _ => None,
    }
}

/// Whitespace collapsed to single spaces and cut to the detail bound; `None`
/// when nothing is left.
fn one_line(text: &str) -> Option<String> {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    (!line.is_empty()).then(|| bounded(&line, DETAIL_MAX_CHARS))
}

/// At most `limit` characters, ending in `…` when cut.
fn bounded(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_owned();
    }
    let mut cut: String = text.chars().take(limit - 1).collect();
    cut.push('…');
    cut
}
