# `web.run` batched search — wire contract

Date: 2026-07-19
Bead: `hsm-nanocodex-web-search-verticals-aua`
Derived from: nanocodex `crates/nanocodex-tools/src/web_search/` (Apache-2.0), pinned against an
operator-reimplemented `/v1/alpha/search`-style endpoint.

Status: **draft for confirmation.** Sections 1–5 are read off the upstream client, so they describe
what a client _sends and expects_. Section 7 lists what only your endpoint can confirm.

## 1. Transport

- `POST <endpoint>` — single JSON body, single JSON response.
- `Authorization: Bearer <api_key>`.
- `User-Agent` pinned to a build-identifying string.
- Retry: at most **2 attempts**, retrying **only** on transport failure or HTTP 5xx. Never retry 4xx.
- Deadline **45s** per call. Response body capped at **1 MiB**. Error bodies previewed to **4 KiB**.

## 2. Request envelope

```jsonc
{
  "id": "<session id>", // stable across turns of one session
  "model": "<model id>",
  "input": [/* ResponseItem[] — OPTIONAL, see §6.1 */],
  "commands": {/* §3 */},
  "settings": { "allowed_callers": ["direct"], "external_web_access": true },
  "max_output_tokens": 12345,
}
```

`input` carries recent conversation so the backend can resolve context-dependent queries
("who won _that_ game"). Upstream sends the last ~2 user turns plus token-truncated assistant text
with ids stripped. **In Company OS this is third-party egress of conversation content — see §6.1.**

## 3. Commands

All fields optional, but **at least one operation is required**. Every struct is
`deny_unknown_fields`, so the model-facing JSON Schema _is_ the validated wire schema.

| Field             | Type                      | Meaning                                               |
| ----------------- | ------------------------- | ----------------------------------------------------- |
| `search_query`    | `SearchQuery[]`           | Web search                                            |
| `image_query`     | `SearchQuery[]`           | Image search                                          |
| `open`            | `{ref_id, lineno?}[]`     | Open a result by ref id or URL, optionally at a line  |
| `click`           | `{ref_id, id}[]`          | Follow a numbered link inside a previously opened ref |
| `find`            | `{ref_id, pattern}[]`     | Find a text pattern within a ref                      |
| `finance`         | `FinanceOperation[]`      | Quotes                                                |
| `weather`         | `WeatherOperation[]`      | Forecasts                                             |
| `sports`          | `SportsOperation[]`       | Schedules / standings                                 |
| `time`            | `TimeOperation[]`         | Time for UTC offsets                                  |
| `response_length` | `short \| medium \| long` | Output budget hint                                    |

### SearchQuery

```jsonc
{ "q": "…", "recency": 7, "domains": ["example.com"] } // recency = days; both optional
```

### FinanceOperation

```jsonc
{ "ticker": "AAPL", "type": "equity", "market": "USA" }
```

`type` ∈ `equity | fund | crypto | index`. `market` is ISO-3166 **alpha-3**, or `"OTC"`, or `""` for
cryptocurrency. Optional.

### WeatherOperation

```jsonc
{ "location": "Country, Area, City", "start": "2026-07-19", "duration": 7 }
```

`start` defaults to today, `duration` to 7 days.

### SportsOperation

```jsonc
{
  "fn": "standings",
  "league": "nfl",
  "team": "SF",
  "opponent": "SEA",
  "date_from": "2026-09-01",
  "date_to": "2026-09-30",
  "num_games": 5,
  "locale": "en-US",
}
```

`fn` ∈ `schedule | standings`. **`league` is a closed enum**, not a free string:
`nba | wnba | nfl | nhl | mlb | epl | ncaamb | ncaawb | ipl` (`deny_unknown_fields`, so an
unsupported league is rejected at decode rather than forwarded). `team`/`opponent` use the 3–4
letter broadcast alias.

**Wire-only field:** the serialized form injects `"tool": "sports"` that the _model-facing_ schema
omits. Keep backend routing hidden from the model; pin it with a test equivalent to upstream's
`sports_tool_is_wire_only`.

## 4. Response

```jsonc
{
  "output": "…", // REQUIRED. Rendered text with inline citation markers
  "results": [/* opaque */], // optional; surfaced as tool metadata
  "encrypted_output": "…", // optional; currently ignored by the client
}
```

## 5. Client-side policy (implement in our tool, not the backend)

1. **Validation before dispatch.** At most **4** `search_query` entries; if **>3**, require
   `response_length` of `medium` or `long`. Reject a commands object with no operations.
2. **Fan-out.** Multiple `sports` operations are split into **one request each** (the backend takes a
   single sports op per call), preserving `response_length`. Other verticals batch normally.
3. **Token budgeting.** `max_output_tokens` is divided across fanned-out requests —
   `request_token_budget(total, index, count)`.
4. **Citation-count verification.** After each response, count citation references per vertical in
   `output` and report any vertical that was requested but produced **no** citations
   (`finance`→`finance`, `weather`→`forecast`, `sports`→`sports`, `time`→`time`). A silent omission
   must become an explicit tool error, never a confident wrong answer. Also detect API errors
   embedded in `output`.
5. **Aggregation.** Join per-request outputs; if any request failed or omitted a vertical, return an
   error that still includes the partial output.

## 6. Company OS deltas — required, not optional

### 6.1 Conversation egress is gated and OFF by default

Sending `input` ships user and assistant content to a third party. In a multi-tenant system this
requires: explicit **per-company consent**, **redaction before egress**, and a durable **audit
receipt** recording what left. Default to omitting `input` entirely; a search still works without it.

### 6.2 Domain allowlist is enforced server-side

`domains` arrives from the model and is therefore untrusted. Enforce the effective destination policy
in our tool against the company's authorized-destination configuration; never rely on the backend
honouring a model-supplied allowlist.

### 6.3 Provenance

Results feeding agent reasoning must carry provenance compatible with the existing evidence/receipt
model, so a downstream claim can be traced to a retrieved source.

### 6.4 Surface consolidation

Today there are four overlapping surfaces: `web_search.rs` (the shared SearXNG/Brave/Serper/DuckDuckGo
provider chain behind `web_search`), `company_web_search` (the same chain behind the Company OS search
gateway, with cache and evidence), `company_web_extract`, and `web_ingest`. This contract should supersede and unify them rather than become a fifth.

## 7. Confirm against your endpoint

1. Exact endpoint path and whether `id` must be a UUID or any stable string.
2. Is `model` interpreted, or accepted and ignored?
3. `settings.allowed_callers` — accepted values beyond `"direct"`.
4. Citation marker syntax in `output`. Confirmed against upstream source: a citation is
   `U+E200 "cite" U+E202 <payload> U+E201`, references within a payload separated by `U+E202`; our
   counter is a byte-exact port. **Confirm your reimplemented endpoint emits these same markers** —
   if it renders citations differently, §5.4 reports false omissions on every specialized call.
5. Whether your backend accepts >1 `sports` op per call — if so, §5.2 fan-out can be dropped.
6. Whether `encrypted_output` is populated, and if so what it is for.
7. Error shape for 4xx: is there a typed error body we should surface rather than a raw preview?
8. `results[]` element schema, if it is stable enough to type.

## 8. Rust wire types

Requires adding `schemars = "0.8"` (Company OS has `serde`/`serde_json`/`reqwest` but **not**
`schemars`). Types are `pub(crate)`; only the tool facade is public.

```rust
use schemars::JsonSchema;
use serde::{Deserialize, Serialize, Serializer};
use serde_json::Value;

#[derive(Serialize)]
pub(crate) struct SearchRequest<'a> {
    pub id: &'a str,
    pub model: &'a str,
    /// Omitted unless the company has consented to conversation egress (§6.1).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input: Option<&'a [Value]>,
    pub commands: &'a SearchCommands,
    pub settings: SearchSettings,
    pub max_output_tokens: u64,
}

#[derive(Serialize)]
pub(crate) struct SearchSettings {
    pub allowed_callers: [&'static str; 1],
    pub external_web_access: bool,
}

#[derive(Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct SearchCommands {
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

#[derive(Debug, Clone, Copy, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub(crate) enum SearchResponseLength { Short, Medium, Long }

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct SearchQuery {
    /// Search query.
    pub q: String,
    /// Filter by recency, in days.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recency: Option<u64>,
    /// Restrict to these domains. UNTRUSTED — re-check server-side (§6.2).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub domains: Option<Vec<String>>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct OpenOperation {
    pub ref_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lineno: Option<u64>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ClickOperation {
    pub ref_id: String,
    pub id: u64,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct FindOperation {
    pub ref_id: String,
    pub pattern: String,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct FinanceOperation {
    pub ticker: String,
    pub r#type: FinanceAssetType,
    /// ISO 3166-1 alpha-3, "OTC", or "" for cryptocurrency.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub market: Option<String>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub(crate) enum FinanceAssetType { Equity, Fund, Crypto, Index }

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct WeatherOperation {
    /// "Country, Area, City".
    pub location: String,
    /// YYYY-MM-DD; defaults to today.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start: Option<String>,
    /// Days to return; defaults to 7.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration: Option<u64>,
}

/// NOTE: `Serialize` is hand-written to inject the wire-only `tool` field that the
/// model-facing schema must NOT contain. Pin with a `sports_tool_is_wire_only` test.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct SportsOperation {
    pub r#fn: SportsFunction,
    pub league: SportsLeague,
    /// 3–4 letter broadcast alias.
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
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct Wire<'a> {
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
        Wire {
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

#[derive(Debug, Clone, Copy, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub(crate) enum SportsFunction { Schedule, Standings }

/// Closed set — an unknown league is rejected at decode, not forwarded verbatim.
#[derive(Debug, Clone, Copy, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub(crate) enum SportsLeague {
    Nba, Wnba, Nfl, Nhl, Mlb, Epl, Ncaamb, Ncaawb, Ipl,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct TimeOperation {
    /// UTC offset, e.g. "-05:00".
    pub utc_offset: String,
}

#[derive(Debug, Deserialize)]
pub(crate) struct SearchResponse {
    pub output: String,
    #[serde(default)]
    pub results: Option<Vec<Value>>,
    #[serde(default, rename = "encrypted_output")]
    pub _encrypted_output: Option<String>,
}
```

All types above are verified against the vendored upstream source at
`third_party/nanocodex/crates/nanocodex-tools/src/web_search/wire.rs` (pinned commit
`81386c9885c96c91fba235d634e391b198e660f1`); `TimeOperation.utc_offset` confirmed verbatim.

## 9. Supersession ledger — retiring the legacy web surfaces

The bead deliverable is _one_ coherent web surface, not five. This section records what
each existing surface does, what must be true before it can retire, and the ordering
constraint that governs the whole arc.

**Ordering constraint (load-bearing).** `company_web_run` is fail-closed: with no
`HSM_WEB_RUN_ENDPOINT` / `HSM_WEB_RUN_API_KEY` it serves no traffic at all. Retiring or
down-ranking the endpoint-independent tools before §7 pinning would leave the agent with
zero working web access. **Supersession follows §7; it does not precede it.** Guarded by
`web_run::tests::an_endpoint_independent_web_search_must_outlive_the_fail_closed_surface`,
which fails in CI if every endpoint-independent search tool is unregistered.

| surface               | what it is                                                                                                                                                                            | endpoint-independent | retire when                                                                                  |
| --------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | -------------------- | -------------------------------------------------------------------------------------------- |
| `web_search`          | `src/tools/web_search.rs`. One `query` + `num_results` over the SearXNG / Brave / Serper / DuckDuckGo provider chain; nothing recorded.                                               | yes                  | §7 pinned **and** `company_web_run` proven on the same queries. Retire it last.              |
| `company_web_search`  | `company_os_tools.rs` client of `company_os/web_search_gateway.rs`: the same provider chain with a per-company cache, immutable evidence and a receipt per search. No local fallback. | yes (provider chain) | §7 pinned. The provider chain it shares with `web_search` stays until both are retired.      |
| `company_web_extract` | `src/tools/company_web_extract.rs` (1136 LOC). Fetches and extracts readable content from URLs via Firecrawl or a bounded direct HTTP extract.                                        | yes                  | **Gap — do not assume coverage.** See below.                                                 |
| `company_web_run`     | The canonical governed surface: batched multi-vertical search, ref-based navigation, citation verification, egress gate.                                                              | **no**               | — it is the target                                                                           |
| `web_ingest`          | Not a search surface: the optional world-model ingestion hook (`HSM_WEB_INGEST=1`).                                                                                                   | n/a                  | never — it _consumes_ the others. Reconciled 2026-07-25 to recognise the Company OS surface. |

### Known capability gap: extraction

`company_web_extract` performs **our own** bounded fetch of an operator-supplied URL. The
nearest `company_web_run` equivalent is the `open` command, which resolves a `ref_id` from a
prior result _or_ a URL — but the fetch is then performed **by the search backend**, not by us.
These are not equivalent:

- different egress posture — the backend fetches, so our authorized-destination policy is no
  longer the thing performing the request;
- different failure and size semantics than our bounded direct HTTP extract;
- `open`-by-URL for a URL that appeared in no prior result is unconfirmed against the
  reimplemented endpoint (it is not among the §7 questions and should be added).

Treat extraction as **uncovered** until `open`-by-URL is confirmed and its egress posture is
reconciled with §6.2. `company_web_extract` therefore retires after search does, not with it.
