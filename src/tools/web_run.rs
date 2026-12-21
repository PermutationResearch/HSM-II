//! Batched multi-vertical web search — typed wire contract and client policy.
//!
//! ## Provenance (Apache-2.0 §4)
//!
//! Derived from nanocodex `crates/nanocodex-tools/src/web_search/`, pinned at
//! commit `81386c9885c96c91fba235d634e391b198e660f1`
//! (<https://github.com/gakonst/nanocodex>, `MIT OR Apache-2.0`,
//! Copyright (c) 2026 Nanocodex Contributors). Vendored reference source lives at
//! `third_party/nanocodex/`; see its `PROVENANCE.md`.
//!
//! **Modifications from upstream:**
//! - `input` (conversation egress) is `Option` and omitted by default, gated on
//!   per-company consent — upstream always sends recent turns (contract §6.1).
//! - `SportsOperation::league` is a closed [`SportsLeague`] enum rather than a
//!   free string, so an unsupported league is rejected at decode.
//! - Company OS doc comments, error text, and tests are first-party.
//! - `reference_count` is a byte-exact port of upstream's citation counter.
//!
//! Implements `docs/company-os/WEB_RUN_SEARCH_CONTRACT.md`: one `web.run` call
//! carries any mix of search/image queries, reference navigation, and the
//! finance/weather/sports/time verticals, instead of one query per call.
//!
//! Scope of this module is deliberately narrow: the wire types plus the policy
//! that belongs on the client rather than the backend — request validation,
//! per-sports-operation fan-out, token budgeting across fanned-out requests, and
//! citation-count verification. It performs no I/O. Registry wiring and the
//! model-facing JSON Schema arrive with the `#[tool]` macro work
//! (`hsm-nanocodex-tool-macro-fpv`); `schemars` is intentionally not a
//! dependency yet.
//!
//! Company OS deltas that are NOT optional (contract §6): conversation egress
//! via `input` is off by default and gated on per-company consent, redaction and
//! an audit receipt; the model-supplied `domains` allowlist is untrusted and must
//! be re-enforced server-side. Both are enforced by the caller, not here — this
//! module never populates `input`.

use serde::{Deserialize, Serialize, Serializer};
use serde_json::Value;

/// Maximum `search_query` entries accepted in one call.
const MAX_SEARCH_QUERIES: usize = 4;
/// Above this many queries the backend requires a larger response budget.
const QUERIES_REQUIRING_LONGER_RESPONSE: usize = 3;

#[derive(Debug, Serialize)]
pub struct SearchRequest<'a> {
    pub id: &'a str,
    pub model: &'a str,
    /// Recent conversation for context-dependent queries. Left `None` unless the
    /// company has consented to conversation egress (contract §6.1).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input: Option<&'a [Value]>,
    pub commands: &'a SearchCommands,
    pub settings: SearchSettings,
    pub max_output_tokens: u64,
}

#[derive(Debug, Serialize)]
pub struct SearchSettings {
    pub allowed_callers: [&'static str; 1],
    pub external_web_access: bool,
}

impl Default for SearchSettings {
    fn default() -> Self {
        Self {
            allowed_callers: ["direct"],
            external_web_access: true,
        }
    }
}

#[derive(Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SearchCommands {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub search_query: Option<Vec<SearchQuery>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image_query: Option<Vec<SearchQuery>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub open: Option<Vec<OpenOperation>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub click: Option<Vec<ClickOperation>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub find: Option<Vec<FindOperation>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub finance: Option<Vec<FinanceOperation>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub weather: Option<Vec<WeatherOperation>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sports: Option<Vec<SportsOperation>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub time: Option<Vec<TimeOperation>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub response_length: Option<SearchResponseLength>,
}

impl SearchCommands {
    fn operation_counts(&self) -> [usize; 9] {
        [
            self.search_query.as_ref().map_or(0, Vec::len),
            self.image_query.as_ref().map_or(0, Vec::len),
            self.open.as_ref().map_or(0, Vec::len),
            self.click.as_ref().map_or(0, Vec::len),
            self.find.as_ref().map_or(0, Vec::len),
            self.finance.as_ref().map_or(0, Vec::len),
            self.weather.as_ref().map_or(0, Vec::len),
            self.sports.as_ref().map_or(0, Vec::len),
            self.time.as_ref().map_or(0, Vec::len),
        ]
    }

    pub fn has_operations(&self) -> bool {
        self.operation_counts().into_iter().any(|count| count > 0)
    }

    /// Reject a call the backend would refuse, before spending a round trip.
    pub fn validate(&self) -> Result<(), String> {
        if !self.has_operations() {
            return Err("web.run requires at least one operation".to_string());
        }
        let queries = self.search_query.as_ref().map_or(0, Vec::len);
        if queries > MAX_SEARCH_QUERIES {
            return Err(format!(
                "web.run accepts at most {MAX_SEARCH_QUERIES} search queries per call; got {queries}"
            ));
        }
        if queries > QUERIES_REQUIRING_LONGER_RESPONSE
            && !matches!(
                self.response_length,
                Some(SearchResponseLength::Medium | SearchResponseLength::Long)
            )
        {
            return Err(
                "web.run requires response_length medium or long when sending 4 search queries"
                    .to_string(),
            );
        }
        Ok(())
    }

    /// Split into the requests actually dispatched.
    ///
    /// The backend accepts a single `sports` operation per call, so any extra
    /// sports operations become their own requests, inheriting `response_length`
    /// and nothing else. Every other vertical batches normally.
    pub fn into_requests(mut self) -> Vec<Self> {
        let response_length = self.response_length;
        let mut sports = self.sports.take().unwrap_or_default().into_iter();
        self.sports = sports.next().map(|operation| vec![operation]);
        let mut requests = vec![self];
        requests.extend(sports.map(|operation| Self {
            sports: Some(vec![operation]),
            response_length,
            ..Default::default()
        }));
        requests
    }

    /// Verticals that were requested but produced no citation in `output`.
    ///
    /// A specialized lookup that silently returns nothing is worse than an
    /// error: the model reports a confident answer with no source. Turning the
    /// omission into an explicit failure is the point of this check.
    pub fn missing_specialized_results(&self, output: &str) -> Vec<&'static str> {
        [
            (
                "finance",
                self.finance.as_ref().map_or(0, Vec::len),
                "finance",
            ),
            (
                "weather",
                self.weather.as_ref().map_or(0, Vec::len),
                "forecast",
            ),
            ("sports", self.sports.as_ref().map_or(0, Vec::len), "sports"),
            ("time", self.time.as_ref().map_or(0, Vec::len), "time"),
        ]
        .into_iter()
        .filter(|(_, requested, _)| *requested > 0)
        .filter(|(_, requested, kind)| reference_count(output, kind) < *requested)
        .map(|(name, _, _)| name)
        .collect()
    }
}

/// Whether `output` is an API error the endpoint embedded in a 200 response.
///
/// The search backend reports some failures inside the rendered output rather
/// than through an HTTP status, so a transport-level success can still carry no
/// answer. Without this check the omission scan below runs against an error
/// string, finds no citations, and blames the verticals for an outage — or, when
/// no vertical was requested, the error text is handed to the model as if it
/// were a result. Both are the silent-wrong-answer failure this module exists to
/// prevent, so a semantic error is surfaced as a failure in its own right.
///
/// Byte-exact port of the upstream marker set (`third_party/nanocodex`
/// `crates/nanocodex-tools/src/web_search/mod.rs::has_semantic_error`, pinned
/// commit 81386c9885c96c91fba235d634e391b198e660f1).
pub fn has_semantic_error(output: &str) -> bool {
    output.lines().any(|line| {
        let line = line.trim();
        line.starts_with("Error parsing function call:")
            || line.starts_with("Found no tool response.")
            || line == "Internal Error ()"
    })
}

/// Count citation references of `kind` in rendered output.
///
/// This is a byte-exact port of the upstream renderer's counter: a citation is
/// `U+E200 "cite" U+E202 <payload> U+E201`, and references within one payload are
/// separated by `U+E202`. The `kind` marker (`finance`, `forecast`, `sports`,
/// `time`) appears inside the payload.
///
/// CONTRACT §7 item 4: still gated on confirming the operator endpoint renders
/// citations with these exact markers. If it does not, this undercounts and
/// [`SearchCommands::missing_specialized_results`] reports false omissions, so the
/// endpoint's marker syntax must be verified before the tool is enabled.
fn reference_count(output: &str, kind: &str) -> usize {
    output
        .split("\u{e200}cite\u{e202}")
        .skip(1)
        .filter_map(|item| item.split('\u{e201}').next())
        .flat_map(|reference| reference.split('\u{e202}'))
        .filter(|reference| reference.contains(kind))
        .count()
}

/// Divide a total output-token budget across fanned-out requests.
///
/// The remainder is given to the earliest requests so the sum is exactly
/// `total`, and every request receives at least one token.
pub fn request_token_budget(total: usize, index: usize, request_count: usize) -> u64 {
    if request_count == 0 {
        return 0;
    }
    let share = total / request_count;
    let remainder = total % request_count;
    let budget = share + usize::from(index < remainder);
    budget.max(1) as u64
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum SearchResponseLength {
    Short,
    Medium,
    Long,
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SearchQuery {
    /// Search query.
    pub q: String,
    /// Filter by recency, in days.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recency: Option<u64>,
    /// Restrict to these domains. UNTRUSTED: supplied by the model, so the
    /// caller must re-enforce authorized destinations server-side (§6.2).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub domains: Option<Vec<String>>,
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct OpenOperation {
    /// Reference id or URL to open.
    pub ref_id: String,
    /// Line number to position the page at.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lineno: Option<u64>,
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ClickOperation {
    /// Reference id containing the numbered link.
    pub ref_id: String,
    /// Numbered link to open.
    pub id: u64,
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct FindOperation {
    /// Reference id or URL to search within.
    pub ref_id: String,
    /// Text pattern to find.
    pub pattern: String,
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct FinanceOperation {
    /// Ticker symbol.
    pub ticker: String,
    pub r#type: FinanceAssetType,
    /// ISO 3166-1 alpha-3, "OTC", or "" for cryptocurrency.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub market: Option<String>,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum FinanceAssetType {
    Equity,
    Fund,
    Crypto,
    Index,
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct WeatherOperation {
    /// Location in "Country, Area, City" form.
    pub location: String,
    /// Start date YYYY-MM-DD; defaults to today.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start: Option<String>,
    /// Days to return; defaults to 7.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration: Option<u64>,
}

/// `Serialize` is hand-written so the wire form carries a `tool` discriminator
/// that the model-facing schema must not contain — backend routing stays hidden
/// from the model. Pinned by `sports_tool_is_wire_only`.
#[derive(Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SportsOperation {
    pub r#fn: SportsFunction,
    pub league: SportsLeague,
    /// Common 3-4 letter alias used in broadcasts.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub team: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub opponent: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub date_from: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub date_to: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub num_games: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub locale: Option<String>,
}

impl Serialize for SportsOperation {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        #[derive(Serialize)]
        struct SportsWireOperation<'a> {
            tool: &'static str,
            r#fn: &'a SportsFunction,
            league: &'a SportsLeague,
            #[serde(skip_serializing_if = "Option::is_none")]
            team: &'a Option<String>,
            #[serde(skip_serializing_if = "Option::is_none")]
            opponent: &'a Option<String>,
            #[serde(skip_serializing_if = "Option::is_none")]
            date_from: &'a Option<String>,
            #[serde(skip_serializing_if = "Option::is_none")]
            date_to: &'a Option<String>,
            #[serde(skip_serializing_if = "Option::is_none")]
            num_games: &'a Option<u64>,
            #[serde(skip_serializing_if = "Option::is_none")]
            locale: &'a Option<String>,
        }

        SportsWireOperation {
            tool: "sports",
            r#fn: &self.r#fn,
            league: &self.league,
            team: &self.team,
            opponent: &self.opponent,
            date_from: &self.date_from,
            date_to: &self.date_to,
            num_games: &self.num_games,
            locale: &self.locale,
        }
        .serialize(serializer)
    }
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum SportsFunction {
    Schedule,
    Standings,
}

/// Closed set of supported leagues. A closed enum (rather than a free string)
/// keeps the property that the model-facing schema is the validated wire schema:
/// an unknown league is rejected at decode time instead of forwarded verbatim.
#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum SportsLeague {
    Nba,
    Wnba,
    Nfl,
    Nhl,
    Mlb,
    Epl,
    Ncaamb,
    Ncaawb,
    Ipl,
}

/// CONTRACT §7 item 8 — the field name is inferred, not read from a live
/// response. Confirm before enabling the vertical.
#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct TimeOperation {
    /// UTC offset, for example "-05:00".
    pub utc_offset: String,
}

#[derive(Debug, Deserialize)]
pub struct SearchResponse {
    pub output: String,
    #[serde(default)]
    pub results: Option<Vec<Value>>,
    #[serde(default, rename = "encrypted_output")]
    pub encrypted_output: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Retirement-ordering guard for the four-web-surface reconciliation.
    ///
    /// `company_web_run` is fail-closed: with no `HSM_WEB_RUN_ENDPOINT` it
    /// serves no traffic at all. It therefore cannot supersede the legacy web
    /// tools until §7 endpoint pinning lands — retiring them first would leave
    /// the agent with ZERO working web access, and the failure would only show
    /// up as every web call erroring at runtime. Pinning the order here makes a
    /// premature supersession slice fail in CI instead.
    #[test]
    fn an_endpoint_independent_web_search_must_outlive_the_fail_closed_surface() {
        let mut registry = crate::tools::ToolRegistry::new();
        crate::tools::register_all_tools(&mut registry);
        let names: Vec<&str> = registry.list_tools().into_iter().map(|(n, _)| n).collect();

        assert!(
            names.contains(&"company_web_run"),
            "the canonical governed web surface must stay registered"
        );
        // web_search runs the SearXNG/Brave/Serper/DuckDuckGo provider chain
        // directly and company_web_search runs the same chain behind the
        // Company OS search gateway; neither needs HSM_WEB_RUN_ENDPOINT.
        assert!(
            ["web_search", "company_web_search"]
                .iter()
                .any(|tool| names.contains(tool)),
            "company_web_run is fail-closed without HSM_WEB_RUN_ENDPOINT, so retiring every \
             endpoint-independent web search tool before §7 endpoint pinning would leave no \
             working web access. Retire these only once the endpoint is configured and \
             reference_count()'s citation markers are pinned against it."
        );
    }

    fn query(q: &str) -> SearchQuery {
        SearchQuery {
            q: q.to_string(),
            recency: None,
            domains: None,
        }
    }

    fn sports(league: SportsLeague) -> SportsOperation {
        SportsOperation {
            r#fn: SportsFunction::Standings,
            league,
            team: None,
            opponent: None,
            date_from: None,
            date_to: None,
            num_games: None,
            locale: None,
        }
    }

    /// Render a citation in the exact upstream marker format:
    /// `U+E200 cite U+E202 <payload> U+E201`.
    fn cite(kind: &str) -> String {
        format!("prose \u{e200}cite\u{e202}{kind}:src-1\u{e201} more prose")
    }

    #[test]
    fn empty_commands_are_rejected() {
        let error = SearchCommands::default().validate().unwrap_err();
        assert!(error.contains("at least one operation"));
    }

    #[test]
    fn query_count_and_response_length_policy_is_enforced() {
        let five = SearchCommands {
            search_query: Some((0..5).map(|i| query(&i.to_string())).collect()),
            response_length: Some(SearchResponseLength::Long),
            ..Default::default()
        };
        assert!(five.validate().unwrap_err().contains("at most 4"));

        // Four queries need a larger response budget.
        let four_short = SearchCommands {
            search_query: Some((0..4).map(|i| query(&i.to_string())).collect()),
            response_length: Some(SearchResponseLength::Short),
            ..Default::default()
        };
        assert!(four_short
            .validate()
            .unwrap_err()
            .contains("medium or long"));

        let four_long = SearchCommands {
            search_query: Some((0..4).map(|i| query(&i.to_string())).collect()),
            response_length: Some(SearchResponseLength::Long),
            ..Default::default()
        };
        assert!(four_long.validate().is_ok());

        // Three is fine without one.
        let three = SearchCommands {
            search_query: Some((0..3).map(|i| query(&i.to_string())).collect()),
            ..Default::default()
        };
        assert!(three.validate().is_ok());
    }

    #[test]
    fn extra_sports_operations_fan_out_and_inherit_response_length() {
        let commands = SearchCommands {
            search_query: Some(vec![query("first")]),
            sports: Some(vec![
                sports(SportsLeague::Nfl),
                sports(SportsLeague::Nba),
                sports(SportsLeague::Nhl),
            ]),
            response_length: Some(SearchResponseLength::Medium),
            ..Default::default()
        };

        let requests = commands.into_requests();

        assert_eq!(requests.len(), 3);
        // The first request keeps the non-sports operations plus one sports op.
        assert_eq!(requests[0].sports.as_ref().unwrap().len(), 1);
        assert!(requests[0].search_query.is_some());
        // The overflow requests carry only their sports op and the length hint.
        for request in &requests[1..] {
            assert_eq!(request.sports.as_ref().unwrap().len(), 1);
            assert!(request.search_query.is_none());
            assert_eq!(request.response_length, Some(SearchResponseLength::Medium));
        }
    }

    #[test]
    fn single_sports_operation_does_not_fan_out() {
        let commands = SearchCommands {
            sports: Some(vec![sports(SportsLeague::Nfl)]),
            ..Default::default()
        };
        assert_eq!(commands.into_requests().len(), 1);
    }

    #[test]
    fn token_budget_is_split_exactly_and_never_zero() {
        let total = 10_usize;
        let budgets: Vec<u64> = (0..3).map(|i| request_token_budget(total, i, 3)).collect();
        assert_eq!(budgets.iter().sum::<u64>(), total as u64);
        // Remainder goes to the earliest requests.
        assert_eq!(budgets, vec![4, 3, 3]);
        // A tiny budget still leaves every request able to return something.
        assert_eq!(request_token_budget(1, 2, 3), 1);
    }

    #[test]
    fn requested_vertical_without_a_citation_is_reported_missing() {
        let commands = SearchCommands {
            finance: Some(vec![FinanceOperation {
                ticker: "AAPL".into(),
                r#type: FinanceAssetType::Equity,
                market: Some("USA".into()),
            }]),
            weather: Some(vec![WeatherOperation {
                location: "USA, CA, San Francisco".into(),
                start: None,
                duration: None,
            }]),
            ..Default::default()
        };

        // Only finance is cited; weather silently returned nothing.
        let missing = commands.missing_specialized_results(&cite("finance"));
        assert_eq!(missing, vec!["weather"]);

        // Both cited -> nothing missing.
        let output = format!("{}{}", cite("finance"), cite("forecast"));
        assert!(commands.missing_specialized_results(&output).is_empty());
    }

    #[test]
    fn api_errors_embedded_in_a_successful_body_are_detected() {
        // The endpoint reports some failures in the rendered output instead of
        // an HTTP status, so a 200 can still carry no answer.
        for output in [
            "Error parsing function call: unexpected token",
            "Found no tool response.",
            "Internal Error ()",
            "preamble\nInternal Error ()\ntrailer",
            "   Found no tool response.   ",
        ] {
            assert!(has_semantic_error(output), "must flag: {output:?}");
        }
    }

    #[test]
    fn ordinary_results_are_not_mistaken_for_api_errors() {
        // The markers are line-anchored; prose that merely mentions an error
        // is a legitimate search result and must stay verified.
        for output in [
            "",
            "Rust's Result type is used for error handling.",
            "An article titled \"Internal Error ()\" was published.",
            "No errors were found in the report.",
        ] {
            assert!(!has_semantic_error(output), "must not flag: {output:?}");
        }
    }

    #[test]
    fn verticals_that_were_not_requested_are_never_reported_missing() {
        let commands = SearchCommands {
            search_query: Some(vec![query("anything")]),
            ..Default::default()
        };
        assert!(commands
            .missing_specialized_results("no citations here")
            .is_empty());
    }

    #[test]
    fn sports_tool_is_wire_only() {
        let commands: SearchCommands =
            serde_json::from_str(r#"{"sports":[{"fn":"standings","league":"nfl"}]}"#)
                .expect("model-facing arguments decode without a tool field");
        let encoded = serde_json::to_value(&commands).expect("commands encode");
        assert_eq!(encoded["sports"][0]["tool"], "sports");
        assert_eq!(encoded["sports"][0]["fn"], "standings");
        assert_eq!(encoded["sports"][0]["league"], "nfl");
    }

    #[test]
    fn unknown_league_is_rejected_at_decode() {
        // A closed enum keeps the schema authoritative: an unsupported league is
        // refused rather than forwarded verbatim.
        assert!(
            serde_json::from_str::<SportsOperation>(r#"{"fn":"standings","league":"banana"}"#)
                .is_err()
        );
        assert!(
            serde_json::from_str::<SportsOperation>(r#"{"fn":"standings","league":"nfl"}"#).is_ok()
        );
    }

    #[test]
    fn unknown_fields_are_rejected_so_the_schema_is_the_wire_format() {
        assert!(serde_json::from_str::<SearchCommands>(r#"{"bogus":[]}"#).is_err());
        assert!(serde_json::from_str::<SearchQuery>(r#"{"q":"x","nope":1}"#).is_err());
    }

    #[test]
    fn request_omits_input_when_egress_is_not_consented() {
        let commands = SearchCommands {
            search_query: Some(vec![query("hello")]),
            ..Default::default()
        };
        let request = SearchRequest {
            id: "session-1",
            model: "test-model",
            input: None,
            commands: &commands,
            settings: SearchSettings::default(),
            max_output_tokens: 256,
        };
        let encoded = serde_json::to_value(&request).unwrap();
        assert!(
            encoded.get("input").is_none(),
            "conversation egress must be absent unless explicitly consented"
        );
        assert_eq!(encoded["settings"]["allowed_callers"][0], "direct");
        assert_eq!(encoded["settings"]["external_web_access"], true);
    }

    #[test]
    fn response_decodes_with_optional_fields_absent() {
        let response: SearchResponse = serde_json::from_str(r#"{"output":"text"}"#).unwrap();
        assert_eq!(response.output, "text");
        assert!(response.results.is_none());
        assert!(response.encrypted_output.is_none());
    }
}
