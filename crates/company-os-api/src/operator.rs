//! Harness-neutral operator vocabulary for Company OS run surfaces.
//!
//! This is a contract, not an execution engine.  Every verb names the
//! operator intent that a service, API, MCP adapter, or Console may render;
//! the disposition says exactly how much of that intent is currently backed
//! by the canonical Company OS ledger.  In particular, recognizing a verb
//! does not grant authority or imply that an unsupported control succeeded.

use serde::{Deserialize, Serialize};

pub const OPERATOR_VOCABULARY_SCHEMA: &str = "hsm.company_os.operator_vocabulary.v1";
pub const OPERATOR_VOCABULARY_VERSION: u16 = 1;
pub const OPERATOR_UTILITIES_SCHEMA: &str = "hsm.company_os.operator_utilities.v1";
pub const OPERATOR_UTILITIES_VERSION: u16 = 1;

/// Stable read-oriented utility names shared by the CLI, MCP server, and
/// Console. Each entry points at an existing canonical Company OS surface;
/// the descriptor is intentionally not a second data projection.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OperatorUtility {
    Doctor,
    Status,
    Usage,
    Cost,
    Mcp,
    Context,
    Stats,
    Canary,
}

impl OperatorUtility {
    pub const ALL: [Self; 8] = [
        Self::Doctor,
        Self::Status,
        Self::Usage,
        Self::Cost,
        Self::Mcp,
        Self::Context,
        Self::Stats,
        Self::Canary,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Doctor => "doctor",
            Self::Status => "status",
            Self::Usage => "usage",
            Self::Cost => "cost",
            Self::Mcp => "mcp",
            Self::Context => "context",
            Self::Stats => "stats",
            Self::Canary => "canary",
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct OperatorUtilityContract {
    pub utility: OperatorUtility,
    pub disposition: OperatorDisposition,
    pub route: &'static str,
    pub evidence: &'static str,
    pub reason: &'static str,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct OperatorUtilities {
    pub schema: &'static str,
    pub version: u16,
    pub utilities: Vec<OperatorUtilityContract>,
}

pub fn operator_utilities() -> OperatorUtilities {
    use OperatorDisposition::{Governed, ReadOnly};
    let entries = [
        (
            OperatorUtility::Doctor,
            ReadOnly,
            "/api/company/health",
            "health",
            "bounded service, database, and worker health",
        ),
        (
            OperatorUtility::Status,
            ReadOnly,
            "/api/company/health",
            "health",
            "service status and supervision state",
        ),
        (
            OperatorUtility::Usage,
            ReadOnly,
            "/api/company/companies/:company_id/models/status",
            "run_execution_events",
            "token usage from immutable run receipts",
        ),
        (
            OperatorUtility::Cost,
            ReadOnly,
            "/api/company/companies/:company_id/models/status",
            "run_execution_events",
            "provider-reported cost from immutable run receipts",
        ),
        (
            OperatorUtility::Mcp,
            ReadOnly,
            "/api/company/companies/:company_id/agent-runs/:run_id/control",
            "runtime_control",
            "typed MCP lifecycle status projection",
        ),
        (
            OperatorUtility::Context,
            ReadOnly,
            "/api/company/companies/:company_id/agent-runs/:run_id/control",
            "runtime_control",
            "bounded context accounting projection",
        ),
        (
            OperatorUtility::Stats,
            ReadOnly,
            "/api/console/stats",
            "console_stats",
            "aggregate operator dashboard counters",
        ),
        (
            OperatorUtility::Canary,
            Governed,
            "/api/company/companies/:company_id/operator/canary",
            "governance_events",
            "deliberately drive governance deny-paths and receipt each observed refusal",
        ),
    ];
    OperatorUtilities {
        schema: OPERATOR_UTILITIES_SCHEMA,
        version: OPERATOR_UTILITIES_VERSION,
        utilities: entries
            .into_iter()
            .map(
                |(utility, disposition, route, evidence, reason)| OperatorUtilityContract {
                    utility,
                    disposition,
                    route,
                    evidence,
                    reason,
                },
            )
            .collect(),
    }
}

/// Stable operator-facing verbs inspired by the Smithers control vocabulary.
///
/// The enum deliberately contains the full vocabulary even when a verb is
/// currently unsupported.  That lets every surface return the same honest
/// refusal instead of inventing a provider-specific spelling.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OperatorVerb {
    Ps,
    Inspect,
    What,
    Why,
    Pause,
    Resume,
    Signal,
    Steer,
    Attach,
    Timeline,
    Diff,
    Rewind,
    Fork,
    Replay,
}

impl OperatorVerb {
    pub const ALL: [Self; 14] = [
        Self::Ps,
        Self::Inspect,
        Self::What,
        Self::Why,
        Self::Pause,
        Self::Resume,
        Self::Signal,
        Self::Steer,
        Self::Attach,
        Self::Timeline,
        Self::Diff,
        Self::Rewind,
        Self::Fork,
        Self::Replay,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ps => "ps",
            Self::Inspect => "inspect",
            Self::What => "what",
            Self::Why => "why",
            Self::Pause => "pause",
            Self::Resume => "resume",
            Self::Signal => "signal",
            Self::Steer => "steer",
            Self::Attach => "attach",
            Self::Timeline => "timeline",
            Self::Diff => "diff",
            Self::Rewind => "rewind",
            Self::Fork => "fork",
            Self::Replay => "replay",
        }
    }

    /// Parse the exact wire spelling. Unknown or provider-specific spellings
    /// are refused so adapters cannot silently broaden the command language.
    pub fn parse(raw: &str) -> Result<Self, OperatorVerbParseError> {
        let normalized = raw.trim().to_ascii_lowercase();
        Self::ALL
            .into_iter()
            .find(|verb| verb.as_str() == normalized)
            .ok_or_else(|| OperatorVerbParseError {
                supplied: raw.trim().to_owned(),
            })
    }
}

impl std::fmt::Display for OperatorVerb {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OperatorVerbParseError {
    pub supplied: String,
}

impl std::fmt::Display for OperatorVerbParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "unknown operator verb {:?}", self.supplied)
    }
}

impl std::error::Error for OperatorVerbParseError {}

/// Current authority/disposition of one operator intent.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OperatorDisposition {
    ReadOnly,
    Governed,
    PreviewOnly,
    Unsupported,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct OperatorVerbContract {
    pub verb: OperatorVerb,
    pub disposition: OperatorDisposition,
    /// Stable authority label for receipts and UI affordances. This is a
    /// description, never a credential or a permission grant.
    pub authority: &'static str,
    /// Canonical evidence family the surface must cite in its response.
    pub evidence: &'static str,
    pub reason: &'static str,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct OperatorVocabulary {
    pub schema: &'static str,
    pub version: u16,
    pub verbs: Vec<OperatorVerbContract>,
}

impl OperatorVocabulary {
    pub fn contract(&self, verb: OperatorVerb) -> Option<&OperatorVerbContract> {
        self.verbs.iter().find(|entry| entry.verb == verb)
    }
}

/// Return the one surface-neutral contract shared by API/MCP/Console
/// adapters. The dispositions intentionally describe the current Phase 0–7
/// boundary rather than promising the future executor seam.
pub fn operator_vocabulary() -> OperatorVocabulary {
    use OperatorDisposition::{Governed, PreviewOnly, ReadOnly, Unsupported};

    let entries = [
        (
            OperatorVerb::Ps,
            ReadOnly,
            "run_read",
            "run_story",
            "list active and terminal run state",
        ),
        (
            OperatorVerb::Inspect,
            ReadOnly,
            "run_read",
            "run_story",
            "inspect bounded node and evidence detail",
        ),
        (
            OperatorVerb::What,
            ReadOnly,
            "run_read",
            "run_story",
            "explain the current run story state",
        ),
        (
            OperatorVerb::Why,
            ReadOnly,
            "run_read",
            "run_story",
            "show blockers and receipt-backed causes",
        ),
        (
            OperatorVerb::Pause,
            Unsupported,
            "none",
            "run_story",
            "no unified generic pause control is exposed",
        ),
        (
            OperatorVerb::Resume,
            PreviewOnly,
            "task_run_governance",
            "workflow_frame",
            "frame admission and wait polling exist, but no generic resume façade",
        ),
        (
            OperatorVerb::Signal,
            Unsupported,
            "none",
            "run_story",
            "signal predicates are not part of the admitted wait vocabulary",
        ),
        (
            OperatorVerb::Steer,
            Governed,
            "task_run_governance",
            "run_execution_events",
            "live steering is delivered only when the admitted worker can accept it",
        ),
        (
            OperatorVerb::Attach,
            Unsupported,
            "none",
            "run_story",
            "live attach is not a canonical product mutation",
        ),
        (
            OperatorVerb::Timeline,
            ReadOnly,
            "run_read",
            "workflow_frame",
            "read the ordered frame timeline",
        ),
        (
            OperatorVerb::Diff,
            ReadOnly,
            "run_read",
            "workflow_frame",
            "compare bounded frame and workspace evidence",
        ),
        (
            OperatorVerb::Rewind,
            PreviewOnly,
            "task_run_governance",
            "workflow_frame",
            "rewind is preview/checkpoint/lineage-only until successor execution settles",
        ),
        (
            OperatorVerb::Fork,
            PreviewOnly,
            "task_run_governance",
            "run_fork",
            "fork preparation is recoverable, but workspace/worker execution remains explicit",
        ),
        (
            OperatorVerb::Replay,
            PreviewOnly,
            "task_run_governance",
            "workflow_frame",
            "replay planning is available; effect execution remains governed",
        ),
    ];
    OperatorVocabulary {
        schema: OPERATOR_VOCABULARY_SCHEMA,
        version: OPERATOR_VOCABULARY_VERSION,
        verbs: entries
            .into_iter()
            .map(
                |(verb, disposition, authority, evidence, reason)| OperatorVerbContract {
                    verb,
                    disposition,
                    authority,
                    evidence,
                    reason,
                },
            )
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vocabulary_is_complete_unique_and_serializable() {
        let vocabulary = operator_vocabulary();
        assert_eq!(vocabulary.schema, OPERATOR_VOCABULARY_SCHEMA);
        assert_eq!(vocabulary.version, 1);
        assert_eq!(vocabulary.verbs.len(), OperatorVerb::ALL.len());
        for verb in OperatorVerb::ALL {
            assert!(vocabulary.contract(verb).is_some(), "missing {verb}");
        }
        let encoded = serde_json::to_value(&vocabulary).expect("operator vocabulary JSON");
        assert_eq!(encoded["verbs"].as_array().unwrap().len(), 14);
    }

    #[test]
    fn exact_wire_spellings_round_trip_and_unknown_values_fail_closed() {
        for verb in OperatorVerb::ALL {
            assert_eq!(OperatorVerb::parse(verb.as_str()).unwrap(), verb);
            assert_eq!(verb.to_string(), verb.as_str());
        }
        let error = OperatorVerb::parse("vendor_cli_ps").expect_err("provider verb refused");
        assert_eq!(error.supplied, "vendor_cli_ps");
    }

    #[test]
    fn unsupported_controls_are_explicit_and_steer_is_not_overclaimed() {
        let vocabulary = operator_vocabulary();
        assert_eq!(
            vocabulary
                .contract(OperatorVerb::Pause)
                .unwrap()
                .disposition,
            OperatorDisposition::Unsupported
        );
        assert_eq!(
            vocabulary
                .contract(OperatorVerb::Signal)
                .unwrap()
                .disposition,
            OperatorDisposition::Unsupported
        );
        assert_eq!(
            vocabulary
                .contract(OperatorVerb::Attach)
                .unwrap()
                .disposition,
            OperatorDisposition::Unsupported
        );
        assert_eq!(
            vocabulary
                .contract(OperatorVerb::Steer)
                .unwrap()
                .disposition,
            OperatorDisposition::Governed
        );
    }

    #[test]
    fn utility_contract_covers_the_frontier_operator_parity_names() {
        let utilities = operator_utilities();
        assert_eq!(utilities.schema, OPERATOR_UTILITIES_SCHEMA);
        assert_eq!(utilities.utilities.len(), OperatorUtility::ALL.len());
        for utility in OperatorUtility::ALL {
            assert!(utilities
                .utilities
                .iter()
                .any(|entry| entry.utility == utility));
        }
        let encoded = serde_json::to_value(utilities).expect("operator utility JSON");
        assert_eq!(encoded["utilities"].as_array().unwrap().len(), 8);
    }

    #[test]
    fn canary_is_the_only_governed_utility_and_reads_stay_read_only() {
        let utilities = operator_utilities();
        for entry in &utilities.utilities {
            let expected = if entry.utility == OperatorUtility::Canary {
                OperatorDisposition::Governed
            } else {
                OperatorDisposition::ReadOnly
            };
            assert_eq!(entry.disposition, expected, "utility {:?}", entry.utility);
        }
    }
}
