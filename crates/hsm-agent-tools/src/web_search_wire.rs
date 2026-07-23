//! Batched multi-vertical web-search wire core — bead
//! `hsm-nanocodex-web-search-verticals-aua`, first slice.
//!
//! ## Provenance (Apache-2.0 §4)
//!
//! Derived from nanocodex `crates/nanocodex-tools/src/web_search/wire.rs` and
//! the `request_token_budget`/`has_semantic_error` helpers of its `mod.rs`,
//! pinned at commit `81386c9885c96c91fba235d634e391b198e660f1`
//! (<https://github.com/gakonst/nanocodex>, `MIT OR Apache-2.0`,
//! Copyright (c) 2026 Nanocodex Contributors). Vendored reference source
//! lives at `third_party/nanocodex/`; see its `PROVENANCE.md`.
//!
//! **Modifications from upstream:**
//! - **Sans-transport, sans-history.** Upstream's handler posts the envelope
//!   with the recent conversation (`input: &[ResponseItem]`) so the provider
//!   can resolve context-dependent queries. That is third-party egress of
//!   conversation content; in multi-tenant Company OS it must be gated by
//!   per-company consent, redaction, and an audit receipt, so this slice
//!   OMITS the `input` field entirely — the envelope carries only the typed
//!   commands. The HTTP transport, retry policy, and any consent-gated
//!   context channel land in a later, policy-bound slice.
//! - Types are `pub` (upstream `pub(super)`): the governed embedder composes
//!   validation, fan-out, budgeting, and verification itself.
//! - The citation delimiters (U+E200/U+E201/U+E202) are written as escapes so
//!   the invariant is visible in review rather than as invisible bytes.
//!
//! Ported faithfully: the full command surface (search/image queries with
//! per-query `recency`/`domains`, ref-based `open`/`click`/`find`,
//! finance/weather/sports/time verticals, `response_length`);
//! `deny_unknown_fields` everywhere so the model-facing schema IS the
//! validated wire schema; the sports `tool:"sports"` wire-only injection; the
//! 4-query batch limit with the medium/long requirement above 3; sports
//! fan-out preserving `response_length`; per-request token budgeting; the
//! citation-count anti-omission check; and the semantic-error detector.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize, Serializer};
use serde_json::Value;

/// Citation reference delimiters used by the search provider's output format.
const CITE_OPEN: char = '\u{E200}';
const CITE_CLOSE: char = '\u{E201}';
const CITE_SEP: char = '\u{E202}';

/// The batched request envelope. Deliberately has NO conversation `input`
/// field — see the module docs' egress posture.
#[derive(Serialize)]
pub struct SearchRequest<'a> {
    pub id: &'a str,
    pub model: &'a str,
    pub commands: &'a SearchCommands,
    pub settings: SearchSettings,
    pub max_output_tokens: u64,
}

#[derive(Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SearchCommands {
    /// Query the internet search engine for a given list of queries.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub search_query: Option<Vec<SearchQuery>>,
    /// Query the image search engine for a given list of queries.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image_query: Option<Vec<SearchQuery>>,
    /// Open pages by reference id or URL.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub open: Option<Vec<OpenOperation>>,
    /// Open links from previously opened pages.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub click: Option<Vec<ClickOperation>>,
    /// Find text patterns in pages.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub find: Option<Vec<FindOperation>>,
    /// Look up prices for the given stock symbols.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub finance: Option<Vec<FinanceOperation>>,
    /// Look up weather forecasts.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub weather: Option<Vec<WeatherOperation>>,
    /// Look up sports schedules and standings.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sports: Option<Vec<SportsOperation>>,
    /// Get time for the given UTC offsets.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub time: Option<Vec<TimeOperation>>,
    /// Set the length of the response to be returned.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub response_length: Option<SearchResponseLength>,
}

impl SearchCommands {
    /// Upstream's batch policy: at least one operation; at most 4 search
    /// queries; more than 3 queries requires a medium/long response length.
    ///
    /// # Errors
    ///
    /// A model-facing message describing the violated batch policy.
    pub fn validate(&self) -> Result<(), String> {
        if !self.has_operations() {
            return Err("web.run requires at least one operation".to_owned());
        }

        let query_count = self.search_query.as_ref().map_or(0, Vec::len);
        if query_count > 4 {
            return Err(format!(
                "web.run accepts at most 4 search queries per call; got {query_count}"
            ));
        }
        if query_count > 3
            && !matches!(
                self.response_length,
                Some(SearchResponseLength::Medium | SearchResponseLength::Long)
            )
        {
            return Err(
                "web.run requires response_length medium or long when sending 4 search queries"
                    .to_owned(),
            );
        }
        Ok(())
    }

    /// The backend takes one sports operation per request: split extras into
    /// their own requests, preserving `response_length`.
    #[must_use]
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

    /// Anti-omission verification: every requested specialized vertical must
    /// produce at least as many citations of its kind as operations sent. A
    /// silent omission becomes an explicit error instead of a confident wrong
    /// answer.
    #[must_use]
    pub fn missing_specialized_results(&self, output: &str) -> Vec<&'static str> {
        let expected = [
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
        ];
        expected
            .into_iter()
            .filter_map(|(name, count, reference_kind)| {
                (reference_count(output, reference_kind) < count).then_some(name)
            })
            .collect()
    }

    fn has_operations(&self) -> bool {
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
        .into_iter()
        .any(|count| count > 0)
    }
}

/// Counts citation references of `kind` inside the provider's delimited
/// citation spans (`\u{E200}cite\u{E202}…\u{E201}`).
fn reference_count(output: &str, kind: &str) -> usize {
    let open = format!("{CITE_OPEN}cite{CITE_SEP}");
    output
        .split(open.as_str())
        .skip(1)
        .filter_map(|item| item.split(CITE_CLOSE).next())
        .flat_map(|reference| reference.split(CITE_SEP))
        .filter(|reference| reference.contains(kind))
        .count()
}

/// Divides a total output-token budget across fanned-out requests, earlier
/// requests receiving the remainder, with a floor of one token.
#[must_use]
pub fn request_token_budget(total: usize, index: usize, request_count: usize) -> u64 {
    let base = total / request_count;
    let remainder = total % request_count;
    u64::try_from(base + usize::from(index < remainder))
        .unwrap_or(u64::MAX)
        .max(1)
}

/// Provider errors embedded in an otherwise-successful output body.
#[must_use]
pub fn has_semantic_error(output: &str) -> bool {
    output.lines().any(|line| {
        let line = line.trim();
        line.starts_with("Error parsing function call:")
            || line.starts_with("Found no tool response.")
            || line == "Internal Error ()"
    })
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SearchQuery {
    /// Search query.
    pub q: String,
    /// Whether to filter by recency, as a number of recent days.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recency: Option<u64>,
    /// Whether to filter by a specific list of domains.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub domains: Option<Vec<String>>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OpenOperation {
    /// Reference id or URL to open.
    pub ref_id: String,
    /// Line number to position the page at.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lineno: Option<u64>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ClickOperation {
    /// Reference id containing the numbered link.
    pub ref_id: String,
    /// Numbered link id to open.
    pub id: u64,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FindOperation {
    /// Reference id or URL to search within.
    pub ref_id: String,
    /// Text pattern to find.
    pub pattern: String,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FinanceOperation {
    /// Ticker symbol to look up.
    pub ticker: String,
    /// Asset type to look up.
    pub r#type: FinanceAssetType,
    /// ISO 3166-1 alpha-3 country code, "OTC", or "" for cryptocurrency.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub market: Option<String>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum FinanceAssetType {
    Equity,
    Fund,
    Crypto,
    Index,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WeatherOperation {
    /// Location in "Country, Area, City" format.
    pub location: String,
    /// Start date in YYYY-MM-DD format. Defaults to today.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start: Option<String>,
    /// Number of days to return. Defaults to 7.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration: Option<u64>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SportsOperation {
    /// Sports function to call.
    pub r#fn: SportsFunction,
    /// League to look up.
    pub league: SportsLeague,
    /// Team to look up, using the common 3 or 4 letter alias used in broadcasts.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub team: Option<String>,
    /// Opponent to use with `team` when narrowing the lookup.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub opponent: Option<String>,
    /// Start date in YYYY-MM-DD format.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub date_from: Option<String>,
    /// End date in YYYY-MM-DD format.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub date_to: Option<String>,
    /// Number of games to return.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub num_games: Option<u64>,
    /// Locale for the lookup.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub locale: Option<String>,
}

// The model-facing schema omits `tool`; the wire injects `tool:"sports"` so
// backend routing stays hidden from the model (upstream
// `sports_tool_is_wire_only`).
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

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum SportsFunction {
    Schedule,
    Standings,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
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

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TimeOperation {
    /// UTC offset formatted like "+03:00".
    pub utc_offset: String,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum SearchResponseLength {
    Short,
    Medium,
    Long,
}

#[derive(Serialize)]
pub struct SearchSettings {
    pub allowed_callers: [&'static str; 1],
    pub external_web_access: bool,
}

#[derive(Deserialize)]
pub struct SearchResponse {
    #[serde(default, rename = "encrypted_output")]
    pub _encrypted_output: Option<String>,
    pub output: String,
    #[serde(default)]
    pub results: Option<Vec<Value>>,
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn sports_tool_is_wire_only() {
        let commands: SearchCommands = serde_json::from_value(json!({
            "sports": [{"fn": "standings", "league": "nfl"}]
        }))
        .expect("model-facing sports arguments should decode without a tool field");
        let encoded = serde_json::to_value(commands).expect("sports commands should encode");

        assert_eq!(encoded["sports"][0]["tool"], "sports");
        assert_eq!(encoded["sports"][0]["fn"], "standings");
    }

    #[test]
    fn rejects_unknown_and_removed_operations() {
        assert!(serde_json::from_value::<SearchCommands>(json!({"screenshot": []})).is_err());
        assert!(serde_json::from_value::<SearchCommands>(json!({
            "sports": [{"tool": "sports", "fn": "standings", "league": "nfl"}]
        }))
        .is_err());
    }

    #[test]
    fn validates_query_batch_limits() {
        let commands: SearchCommands = serde_json::from_value(json!({
            "search_query": [
                {"q": "one"},
                {"q": "two"},
                {"q": "three"},
                {"q": "four"}
            ]
        }))
        .expect("search commands should decode");
        assert!(commands.validate().is_err());

        let commands = SearchCommands {
            response_length: Some(SearchResponseLength::Medium),
            ..commands
        };
        assert!(commands.validate().is_ok());

        assert!(
            SearchCommands::default().validate().is_err(),
            "no operations"
        );
    }

    #[test]
    fn fans_out_sports_operations() {
        let commands: SearchCommands = serde_json::from_value(json!({
            "time": [{"utc_offset": "+00:00"}],
            "sports": [
                {"fn": "standings", "league": "nfl"},
                {"fn": "schedule", "league": "nba"}
            ],
            "response_length": "long"
        }))
        .expect("search commands should decode");
        let requests = commands.into_requests();

        assert_eq!(requests.len(), 2);
        assert_eq!(requests[0].sports.as_ref().map(Vec::len), Some(1));
        assert_eq!(requests[0].time.as_ref().map(Vec::len), Some(1));
        assert_eq!(requests[1].sports.as_ref().map(Vec::len), Some(1));
        assert!(requests[1].time.is_none());
        assert_eq!(
            requests[1].response_length,
            Some(SearchResponseLength::Long)
        );

        let encoded = serde_json::to_value(&requests).expect("requests should encode");
        assert_eq!(encoded[0]["sports"][0]["tool"], "sports");
        assert_eq!(encoded[1]["sports"][0]["tool"], "sports");
    }

    #[test]
    fn detects_silently_omitted_specialized_results() {
        let commands: SearchCommands = serde_json::from_value(json!({
            "finance": [{"ticker": "NOT-A-TICKER", "type": "equity"}],
            "time": [{"utc_offset": "+00:00"}]
        }))
        .expect("specialized commands should decode");

        let output = format!(
            "UTC time\n{}cite{}turn0time0{}",
            '\u{E200}', '\u{E202}', '\u{E201}'
        );
        assert_eq!(
            commands.missing_specialized_results(&output),
            vec!["finance"]
        );
    }

    #[test]
    fn citation_counting_matches_the_delimited_span_format() {
        let output = format!(
            "prices\n{o}cite{s}turn0finance0{s}turn0finance1{c} and {o}cite{s}turn0forecast0{c}",
            o = '\u{E200}',
            s = '\u{E202}',
            c = '\u{E201}',
        );
        assert_eq!(reference_count(&output, "finance"), 2);
        assert_eq!(reference_count(&output, "forecast"), 1);
        assert_eq!(reference_count(&output, "sports"), 0);
        // Text outside a citation span never counts.
        assert_eq!(reference_count("finance finance finance", "finance"), 0);
    }

    #[test]
    fn token_budget_divides_with_remainder_first_and_a_floor_of_one() {
        assert_eq!(request_token_budget(10, 0, 3), 4);
        assert_eq!(request_token_budget(10, 1, 3), 3);
        assert_eq!(request_token_budget(10, 2, 3), 3);
        assert_eq!(request_token_budget(0, 0, 2), 1, "floor of one token");
    }

    #[test]
    fn semantic_errors_embedded_in_output_are_detected() {
        assert!(has_semantic_error("ok\nError parsing function call: boom"));
        assert!(has_semantic_error("  Found no tool response."));
        assert!(has_semantic_error("Internal Error ()"));
        assert!(!has_semantic_error("all good\nno errors here"));
    }

    #[test]
    fn the_request_envelope_carries_no_conversation_input() {
        let commands: SearchCommands =
            serde_json::from_value(json!({"time": [{"utc_offset": "+00:00"}]})).unwrap();
        let request = SearchRequest {
            id: "req-1",
            model: "test-model",
            commands: &commands,
            settings: SearchSettings {
                allowed_callers: ["web.run"],
                external_web_access: true,
            },
            max_output_tokens: 512,
        };
        let encoded = serde_json::to_value(&request).unwrap();
        assert!(
            encoded.get("input").is_none(),
            "conversation egress is policy-gated and absent from this slice"
        );
        assert_eq!(encoded["commands"]["time"][0]["utc_offset"], "+00:00");
    }
}
