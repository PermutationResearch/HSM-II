//! Unified company search — one Postgres-answered query across the ledger.
//!
//! `GET /api/company/companies/{company_id}/search?q=...&kinds=...&limit=...`
//!
//! WHY THIS EXISTS. The console had a `/api/company-search` route that fanned
//! out to eight list endpoints and filtered them in JavaScript. Those endpoints
//! paginate — tasks at 100, agents and memory at 200 — so search could only
//! ever see the first page of each. On any company past that size it returned
//! an empty result that looked like "no matches" rather than "not looked at".
//! Matching moves into Postgres here, where the whole table is in scope and the
//! GIN indexes from `20260807130000` make it cheap.
//!
//! RANKING ACROSS KINDS. `ts_rank_cd` is not comparable between tables: a task
//! specification is far longer than an agent name, so raw ranks would sort every
//! agent below every task regardless of relevance. Each kind's scores are
//! therefore normalised against that kind's own best hit before the merge, which
//! makes "the best agent match" and "the best task match" comparable and leaves
//! ordering *within* a kind exactly as Postgres computed it.
//!
//! SCOPE. Every statement filters on `company_id` as its first predicate. There
//! is no cross-company path through this module, and the tests assert that.

use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    routing::get,
    Json, Router,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

use crate::console::ConsoleState;

use super::http_helpers::{db_err, no_db, verify_company};

mod supplemental;

type SearchRow = (
    Uuid,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    f32,
    Option<String>,
);

/// Shortest query we will run. One character matches so much of a real ledger
/// that the result is noise, and `plainto_tsquery` on a single letter is a
/// full-index scan for no benefit.
const MIN_QUERY_CHARS: usize = 2;
const DEFAULT_LIMIT: i64 = 24;
const MAX_LIMIT: i64 = 100;
/// Per-kind fetch depth before the cross-kind merge. Deliberately larger than
/// `MAX_LIMIT`: the merge normalises and re-sorts, so a kind whose top hits all
/// lose to another kind still needs enough candidates to be fairly represented.
/// A single-kind search at `MAX_LIMIT` must still be able to fill the page, so
/// this has to stay above `MAX_LIMIT`.
const PER_KIND_CANDIDATES: i64 = 200;

#[derive(Debug, Deserialize)]
pub struct SearchQuery {
    q: Option<String>,
    /// Comma-separated kind filter. Absent means every kind.
    kinds: Option<String>,
    limit: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SearchHit {
    pub id: String,
    pub kind: &'static str,
    pub title: String,
    pub subtitle: Option<String>,
    pub snippet: Option<String>,
    pub href: String,
    /// Normalised within its kind to [0, 1]. See the module header.
    pub score: f32,
    /// The `ts_rank_cd` Postgres actually returned, before normalisation.
    ///
    /// Kept because normalisation alone leaves every kind's best hit tied at
    /// 1.0, which would hand the top slot to whichever id sorts first — an
    /// arbitrary answer to "what matched best". Raw rank breaks that tie with
    /// the only absolute relevance signal available.
    pub raw_score: f32,
    pub updated_at: Option<String>,
}

/// The searchable kinds, each with the tsvector expression its GIN index was
/// built over.
///
/// The expression strings live here rather than inline in each query because
/// Postgres only uses an expression index when the query expression matches it
/// exactly. Keeping one copy per kind is what stops a whitespace edit in one of
/// six near-identical SQL blocks from silently turning a search into a
/// sequential scan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchKind {
    Task,
    Agent,
    Project,
    Goal,
    Memory,
    AgentRun,
    WorkspaceFile,
    Document,
    Activity,
    Comment,
    Connector,
}

impl SearchKind {
    pub const ALL: [SearchKind; 11] = [
        SearchKind::Task,
        SearchKind::Agent,
        SearchKind::Project,
        SearchKind::Goal,
        SearchKind::Memory,
        SearchKind::AgentRun,
        SearchKind::WorkspaceFile,
        SearchKind::Document,
        SearchKind::Activity,
        SearchKind::Comment,
        SearchKind::Connector,
    ];

    pub fn slug(self) -> &'static str {
        match self {
            SearchKind::Task => "task",
            SearchKind::Agent => "agent",
            SearchKind::Project => "project",
            SearchKind::Goal => "goal",
            SearchKind::Memory => "memory",
            SearchKind::AgentRun => "agent_run",
            SearchKind::WorkspaceFile => "workspace_file",
            SearchKind::Document => "document",
            SearchKind::Activity => "activity",
            SearchKind::Comment => "comment",
            SearchKind::Connector => "connector",
        }
    }

    pub fn parse(slug: &str) -> Option<SearchKind> {
        SearchKind::ALL
            .into_iter()
            .find(|kind| kind.slug() == slug.trim())
    }

    /// Must stay byte-identical to the matching index in
    /// `20260807130000__company_unified_search_indexes.sql`.
    fn tsvector_expr(self) -> &'static str {
        match self {
            SearchKind::Task => {
                "to_tsvector('english', coalesce(title, '') || ' ' || coalesce(specification, '') \
                 || ' ' || coalesce(status_reason, ''))"
            }
            SearchKind::Agent => {
                "to_tsvector('english', coalesce(name, '') || ' ' || coalesce(role, '') || ' ' \
                 || coalesce(title, '') || ' ' || coalesce(briefing, '') || ' ' \
                 || coalesce(capabilities, ''))"
            }
            SearchKind::Project | SearchKind::Goal => {
                "to_tsvector('english', coalesce(title, '') || ' ' || coalesce(description, ''))"
            }
            SearchKind::Memory => {
                // Migration 20260411100000 dropped and recreated
                // `idx_company_memory_fts` (the one 20260407100000 first built) with
                // `entity_type`/`entity_id` appended for faceted search. This must
                // track that later definition, not the superseded one, or the index
                // is not used and Memory search becomes a sequential scan.
                "to_tsvector('english', coalesce(title, '') || ' ' || coalesce(body, '') || ' ' \
                 || coalesce(summary_l1, '') || ' ' || coalesce(summary_l0, '') || ' ' \
                 || coalesce(entity_type, '') || ' ' || coalesce(entity_id, ''))"
            }
            SearchKind::AgentRun => {
                "to_tsvector('english', coalesce(summary, '') || ' ' || coalesce(external_run_id, ''))"
            }
            _ => unreachable!("supplemental sources use company-bounded literal matching"),
        }
    }

    fn is_supplemental(self) -> bool {
        matches!(
            self,
            SearchKind::WorkspaceFile
                | SearchKind::Document
                | SearchKind::Activity
                | SearchKind::Comment
                | SearchKind::Connector
        )
    }

    /// `(table, title_col, subtitle_col, snippet_col, updated_col)`.
    ///
    /// `updated_col` differs per table and two of them have no `updated_at` at
    /// all, which is why it is a full expression rather than a column name.
    fn projection(
        self,
    ) -> (
        &'static str,
        &'static str,
        &'static str,
        &'static str,
        &'static str,
    ) {
        match self {
            SearchKind::Task => (
                "tasks",
                "title",
                "state",
                "specification",
                "updated_at::text",
            ),
            SearchKind::Agent => (
                "company_agents",
                "name",
                "role",
                "briefing",
                "updated_at::text",
            ),
            SearchKind::Project => (
                "projects",
                "title",
                "status",
                "description",
                "updated_at::text",
            ),
            SearchKind::Goal => (
                "goals",
                "title",
                "status",
                "description",
                "updated_at::text",
            ),
            SearchKind::Memory => (
                "company_memory_entries",
                "title",
                "scope",
                // Redact the same way the Document supplemental source does:
                // `redacted_body` exists precisely to stand in for `body` once
                // `contains_pii` is set, and unified search must not be the one
                // path that still hands back the raw text.
                "CASE WHEN contains_pii THEN coalesce(redacted_body, '') ELSE coalesce(body, '') END",
                "updated_at::text",
            ),
            SearchKind::AgentRun => (
                "agent_runs",
                "external_run_id",
                "status",
                "summary",
                "NULL::text",
            ),
            _ => unreachable!("supplemental sources own their projections"),
        }
    }

    /// Where the console should navigate for a hit of this kind.
    fn href(self, id: &str, href_ref: Option<&str>) -> String {
        match self {
            SearchKind::Task => format!("/workspace/issues?task={id}"),
            SearchKind::Agent => format!("/workspace/agents/{id}"),
            SearchKind::Project => format!("/workspace/issues?project={id}"),
            SearchKind::Goal => format!("/workspace/intelligence?goal={id}"),
            SearchKind::Memory => format!("/workspace/graph?memory={id}"),
            SearchKind::AgentRun => format!("/workspace/runs/{id}"),
            SearchKind::WorkspaceFile => format!(
                "/workspace/files?focus={}",
                urlencoding::encode(href_ref.unwrap_or(id))
            ),
            SearchKind::Document => format!("/workspace/graph?artifact={id}"),
            SearchKind::Activity => format!("/workspace/intelligence?event={id}"),
            SearchKind::Comment => match href_ref.and_then(|value| value.strip_prefix("task:")) {
                Some(task_id) => format!("/workspace/issues?task={task_id}"),
                None => format!("/workspace/review?annotation={id}"),
            },
            SearchKind::Connector => format!("/workspace/credentials?connector={id}"),
        }
    }
}

/// Run one kind's search. Returns rows already ordered by rank, best first.
///
/// Bound parameters only — `company_id` and the query text never reach the SQL
/// as text. The interpolated fragments are the table name, column names and the
/// tsvector expression, all of which come from the `SearchKind` enum above and
/// can never carry caller input.
async fn search_one_kind(
    pool: &PgPool,
    company_id: Uuid,
    kind: SearchKind,
    q: &str,
) -> Result<Vec<SearchRow>, sqlx::Error> {
    if kind.is_supplemental() {
        return supplemental::search(pool, company_id, kind, q).await;
    }
    let (table, title, subtitle, snippet, updated) = kind.projection();
    let vector = kind.tsvector_expr();
    let sql = format!(
        r#"SELECT id,
                  coalesce({title}, '') AS title,
                  {subtitle}::text      AS subtitle,
                  left(coalesce({snippet}, ''), 280) AS snippet,
                  {updated}             AS updated_at,
                  ts_rank_cd({vector}, plainto_tsquery('english', $2)) AS score
             FROM {table}
            WHERE company_id = $1
              AND {vector} @@ plainto_tsquery('english', $2)
            ORDER BY score DESC, id
            LIMIT $3"#
    );
    let rows: Vec<(
        Uuid,
        String,
        Option<String>,
        Option<String>,
        Option<String>,
        f32,
    )> = sqlx::query_as(&sql)
        .bind(company_id)
        .bind(q)
        .bind(PER_KIND_CANDIDATES)
        .fetch_all(pool)
        .await?;
    Ok(rows
        .into_iter()
        .map(|(id, title, subtitle, snippet, updated_at, score)| {
            (id, title, subtitle, snippet, updated_at, score, None)
        })
        .collect())
}

/// Merge per-kind results into one ranked list.
///
/// Each kind is normalised against its own best score first — see the module
/// header for why raw `ts_rank_cd` cannot be compared across tables. A kind
/// whose best hit scores 0 contributes nothing rather than dividing by zero.
pub fn merge_ranked(mut per_kind: Vec<Vec<SearchHit>>, limit: usize) -> Vec<SearchHit> {
    let mut merged: Vec<SearchHit> = Vec::new();
    for hits in per_kind.iter_mut() {
        let best = hits.iter().map(|h| h.score).fold(0.0f32, f32::max);
        if best <= 0.0 {
            continue;
        }
        for hit in hits.drain(..) {
            merged.push(SearchHit {
                score: hit.score / best,
                raw_score: hit.score,
                ..hit
            });
        }
    }
    // Normalised score first, then raw rank, then id. The middle term matters:
    // without it every kind's best hit is exactly 1.0 and the lead result is
    // decided alphabetically. Id last so identical requests stay stable — a
    // search that reshuffles equal rows between refreshes reads as a bug even
    // when every row is correct.
    let by_desc = |a: f32, b: f32| b.partial_cmp(&a).unwrap_or(std::cmp::Ordering::Equal);
    merged.sort_by(|a, b| {
        by_desc(a.score, b.score)
            .then_with(|| by_desc(a.raw_score, b.raw_score))
            .then_with(|| a.id.cmp(&b.id))
    });
    merged.truncate(limit);
    merged
}

fn requested_kinds(raw: Option<&str>) -> Result<Vec<SearchKind>, String> {
    let Some(raw) = raw else {
        return Ok(SearchKind::ALL.to_vec());
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(SearchKind::ALL.to_vec());
    }
    let mut kinds = Vec::new();
    for token in trimmed.split(',') {
        let token = token.trim();
        if token.is_empty() {
            continue;
        }
        // An unknown kind is rejected rather than ignored. Silently dropping it
        // would return a confidently partial result for a filter the caller
        // believes is active.
        let kind = SearchKind::parse(token).ok_or_else(|| format!("unknown kind: {token}"))?;
        if !kinds.contains(&kind) {
            kinds.push(kind);
        }
    }
    if kinds.is_empty() {
        return Ok(SearchKind::ALL.to_vec());
    }
    Ok(kinds)
}

async fn company_search(
    State(state): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Query(query): Query<SearchQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(pool) = state.company_db.as_ref() else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;

    let q = query.q.unwrap_or_default().trim().to_string();
    let limit = query.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT) as usize;

    let kinds = requested_kinds(query.kinds.as_deref())
        .map_err(|message| (StatusCode::BAD_REQUEST, Json(json!({ "error": message }))))?;

    // Below the floor we answer honestly with an empty result and say why,
    // rather than running a scan whose output would be noise.
    if q.chars().count() < MIN_QUERY_CHARS {
        return Ok(Json(json!({
            "query": q,
            "company_id": company_id,
            "results": [],
            "kinds": kinds.iter().map(|k| k.slug()).collect::<Vec<_>>(),
            "truncated": false,
            "note": format!("query must be at least {MIN_QUERY_CHARS} characters"),
        })));
    }

    let mut per_kind = Vec::with_capacity(kinds.len());
    for kind in &kinds {
        // Sequential on purpose. Running every requested kind concurrently would
        // each take a pool connection — up to `SearchKind::ALL.len()` of them at
        // once — and this codebase has a documented history of bounded-pool
        // starvation when one request holds several at once. Each query is a
        // single indexed lookup; the latency is not where the cost is.
        let rows = search_one_kind(pool, company_id, *kind, &q)
            .await
            .map_err(|error| db_err("company search", error))?;
        per_kind.push(
            rows.into_iter()
                .map(
                    |(id, title, subtitle, snippet, updated_at, score, href_ref)| SearchHit {
                        href: kind.href(&id.to_string(), href_ref.as_deref()),
                        id: id.to_string(),
                        kind: kind.slug(),
                        title,
                        subtitle,
                        snippet,
                        score,
                        raw_score: score,
                        updated_at,
                    },
                )
                .collect::<Vec<_>>(),
        );
    }

    let total_candidates: usize = per_kind.iter().map(Vec::len).sum();
    // `total_candidates > results.len()` alone only catches a kind losing hits
    // in the merge. It says nothing about a kind whose real match count in the
    // table exceeds what its own SQL LIMIT fetched — with one kind requested
    // that ceiling can sit at or above the display limit, so that case must be
    // checked directly: a kind that came back exactly at its per-kind ceiling
    // may have more matches sitting unseen past it.
    let any_kind_capped_at_source = kinds.iter().zip(per_kind.iter()).any(|(kind, hits)| {
        let ceiling = if kind.is_supplemental() {
            supplemental::CANDIDATE_LIMIT
        } else {
            PER_KIND_CANDIDATES
        };
        hits.len() as i64 >= ceiling
    });
    let results = merge_ranked(per_kind, limit);
    Ok(Json(json!({
        "query": q,
        "company_id": company_id,
        "results": results,
        "kinds": kinds.iter().map(|k| k.slug()).collect::<Vec<_>>(),
        // Told plainly, because the alternative is an operator assuming a capped
        // list is the whole answer — the exact failure the console fan-out had.
        "truncated": total_candidates > results.len() || any_kind_capped_at_source,
    })))
}

pub fn router() -> Router<ConsoleState> {
    Router::new().route(
        "/api/company/companies/:company_id/search",
        get(company_search),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kind_round_trips_through_its_slug() {
        for kind in SearchKind::ALL {
            assert_eq!(SearchKind::parse(kind.slug()), Some(kind));
        }
    }

    #[test]
    fn an_unknown_kind_is_rejected_not_ignored() {
        let error = requested_kinds(Some("task,not_a_kind")).unwrap_err();
        assert!(error.contains("not_a_kind"), "{error}");
    }

    #[test]
    fn absent_or_blank_kinds_means_every_kind() {
        assert_eq!(requested_kinds(None).unwrap().len(), SearchKind::ALL.len());
        assert_eq!(
            requested_kinds(Some("   ")).unwrap().len(),
            SearchKind::ALL.len()
        );
        assert_eq!(
            requested_kinds(Some(",,")).unwrap().len(),
            SearchKind::ALL.len()
        );
    }

    #[test]
    fn duplicate_kinds_collapse() {
        assert_eq!(requested_kinds(Some("task,task,agent")).unwrap().len(), 2);
    }

    fn hit(kind: &'static str, id: &str, score: f32) -> SearchHit {
        SearchHit {
            id: id.to_string(),
            kind,
            title: id.to_string(),
            subtitle: None,
            snippet: None,
            href: String::new(),
            score,
            raw_score: score,
            updated_at: None,
        }
    }

    #[test]
    fn normalisation_makes_a_short_field_match_competitive_with_a_long_one() {
        // The regression this guards: `ts_rank_cd` over an agent name is
        // numerically tiny next to a task specification, so without per-kind
        // normalisation every agent sorts below every task no matter how well
        // it matched. Here the agent is its kind's best hit and the task is a
        // weak one, so the agent must come first.
        let merged = merge_ranked(
            vec![
                vec![hit("task", "t1", 0.9), hit("task", "t2", 0.1)],
                vec![hit("agent", "a1", 0.02)],
            ],
            10,
        );
        // Both leaders normalise to 1.0; raw rank breaks the tie, so the task
        // (0.9 raw) leads the agent (0.02 raw) rather than the id deciding it.
        assert_eq!(
            merged[0].id, "t1",
            "the stronger absolute match leads the tie"
        );
        assert_eq!(
            merged[1].kind, "agent",
            "the agent's best hit still outranks a weak task"
        );
        assert_eq!(merged[1].id, "a1");
        assert_eq!(merged[2].id, "t2");
    }

    #[test]
    fn ordering_within_a_kind_is_preserved_by_the_merge() {
        let merged = merge_ranked(
            vec![vec![
                hit("task", "t1", 0.9),
                hit("task", "t2", 0.5),
                hit("task", "t3", 0.1),
            ]],
            10,
        );
        let ids: Vec<_> = merged.iter().map(|h| h.id.as_str()).collect();
        assert_eq!(ids, vec!["t1", "t2", "t3"]);
    }

    #[test]
    fn a_kind_with_no_positive_score_contributes_nothing_and_does_not_divide_by_zero() {
        let merged = merge_ranked(
            vec![vec![hit("task", "t1", 0.0)], vec![hit("agent", "a1", 0.5)]],
            10,
        );
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].id, "a1");
        assert!(merged.iter().all(|h| h.score.is_finite()));
    }

    #[test]
    fn equal_scores_order_stably_by_id() {
        let a = merge_ranked(vec![vec![hit("task", "b", 1.0), hit("task", "a", 1.0)]], 10);
        let b = merge_ranked(vec![vec![hit("task", "a", 1.0), hit("task", "b", 1.0)]], 10);
        assert_eq!(
            a.iter().map(|h| h.id.clone()).collect::<Vec<_>>(),
            b.iter().map(|h| h.id.clone()).collect::<Vec<_>>(),
        );
    }

    #[test]
    fn the_limit_is_applied_after_the_merge_not_per_kind() {
        let merged = merge_ranked(
            vec![
                vec![hit("task", "t1", 1.0), hit("task", "t2", 0.9)],
                vec![hit("agent", "a1", 1.0), hit("agent", "a2", 0.8)],
            ],
            3,
        );
        assert_eq!(merged.len(), 3);
        // Both kinds survive the cut; a per-kind limit of 3 would have kept all 4.
        assert!(merged.iter().any(|h| h.kind == "task"));
        assert!(merged.iter().any(|h| h.kind == "agent"));
    }

    /// The test that the unit tests above cannot be: real SQL against the real
    /// schema.
    ///
    /// It exists because the unit suite passed while the migration was broken —
    /// `agent_runs` is a retention-filtering VIEW and Postgres refuses an index
    /// on a view, which nothing in-process could see. It also pins the two
    /// properties that matter most: a match past the old 100-row page ceiling is
    /// found, and no query crosses a company boundary.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn search_finds_matches_past_the_old_page_ceiling_and_never_crosses_companies(
        pool: PgPool,
    ) {
        let mine: Uuid = sqlx::query_scalar(
            "INSERT INTO companies (slug, display_name, issue_key_prefix) VALUES ($1,$1,'AAA') RETURNING id",
        )
        .bind("search-probe-mine")
        .fetch_one(&pool)
        .await
        .expect("seed company");
        let theirs: Uuid = sqlx::query_scalar(
            "INSERT INTO companies (slug, display_name, issue_key_prefix) VALUES ($1,$1,'BBB') RETURNING id",
        )
        .bind("search-probe-theirs")
        .fetch_one(&pool)
        .await
        .expect("seed other company");

        // 300 filler rows, then the needle last. The old console fan-out read
        // the first 100 tasks, so a needle at position 301 was unreachable.
        sqlx::query(
            "INSERT INTO tasks (company_id, title, specification, display_number)
             SELECT $1, 'filler task ' || i, 'unrelated routine maintenance', i
             FROM generate_series(1, 300) i",
        )
        .bind(mine)
        .execute(&pool)
        .await
        .expect("seed filler");
        sqlx::query(
            "INSERT INTO tasks (company_id, title, specification, display_number)
             VALUES ($1, 'Quarterly budget variance', 'reconcile the ledger', 301)",
        )
        .bind(mine)
        .execute(&pool)
        .await
        .expect("seed needle");
        // Same words, different company. Must never appear in our results.
        sqlx::query(
            "INSERT INTO tasks (company_id, title, specification, display_number)
             VALUES ($1, 'Quarterly budget variance', 'reconcile the ledger', 1)",
        )
        .bind(theirs)
        .execute(&pool)
        .await
        .expect("seed foreign needle");

        let hits = search_one_kind(&pool, mine, SearchKind::Task, "budget variance")
            .await
            .expect("search runs");
        assert_eq!(
            hits.len(),
            1,
            "the needle past row 300 is found, and only it"
        );
        assert_eq!(hits[0].1, "Quarterly budget variance");
        assert!(hits[0].5 > 0.0, "a match must carry a positive rank");

        // Cross-company isolation, asserted from the other side too: the same
        // query scoped to `theirs` finds their row and not ours.
        let theirs_hits = search_one_kind(&pool, theirs, SearchKind::Task, "budget variance")
            .await
            .expect("search runs");
        assert_eq!(theirs_hits.len(), 1);
        assert_ne!(
            theirs_hits[0].0, hits[0].0,
            "each company sees only its own row"
        );

        // Every kind's SQL must at least execute against the live schema. This
        // is what catches a renamed column or a table that has become a view.
        for kind in SearchKind::ALL {
            search_one_kind(&pool, mine, kind, "budget")
                .await
                .unwrap_or_else(|e| {
                    panic!("{} search failed against the real schema: {e}", kind.slug())
                });
        }
    }

    #[test]
    fn every_kinds_tsvector_expression_matches_its_migration_index() {
        // The index is only used when the query expression matches it exactly.
        // A drift here does not fail any query — it silently turns the search
        // into a sequential scan, which is invisible until the table is large.
        let migration =
            include_str!("../../migrations/20260807130000__company_unified_search_indexes.sql");
        // `idx_company_memory_fts` was first built in 20260407100000, then
        // DROPPED and recreated by 20260411100000 with entity_type/entity_id
        // appended. That later migration is the one whose index is actually
        // live, so it — not the superseded original — is what Memory's
        // expression has to match.
        let memory_migration =
            include_str!("../../migrations/20260411100000__memory_graph_versioning_provenance.sql");
        let normalise = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
        let haystack = format!("{} {}", normalise(migration), normalise(memory_migration));
        for kind in SearchKind::ALL {
            if kind.is_supplemental() {
                continue;
            }
            let expr = normalise(kind.tsvector_expr());
            // The migration writes the expression without the `to_tsvector(` wrapper
            // spanning lines identically, so compare on the coalesce chain inside it.
            // `strip_suffix` removes exactly the one paren that closes `to_tsvector(`
            // itself, keeping the innermost `coalesce(...)` call closed — that lets
            // the assertion below anchor on where the expression actually ends,
            // rather than accepting any migration index whose chain merely starts
            // the same way and then keeps going with more columns.
            let inner = expr
                .split_once("'english',")
                .map(|(_, rest)| rest.trim())
                .unwrap_or(expr.as_str());
            let inner = inner.strip_suffix(')').unwrap_or(inner);
            let closed = format!("{inner})");
            let closed_spaced = format!("{inner} )");
            assert!(
                haystack.contains(closed.as_str()) || haystack.contains(closed_spaced.as_str()),
                "{} tsvector expression does not exactly match its migration index \
                 (a migration whose index chain merely starts the same way and then \
                 adds more columns must not pass):\n  {inner}",
                kind.slug()
            );
        }
    }
}
