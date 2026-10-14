//! Durable unified-search sources that do not yet have dedicated FTS indexes.
//!
//! Each query is company-bounded before literal matching and returns at most a
//! small candidate set. Workspace files here mean files durably registered by
//! the workspace-ingest path; raw filesystem content is never read by search.
//!
//! SCORE SCALE. Each source scores an exact match, a prefix match, and any
//! other substring match on a fixed 0.05 / 0.03 / 0.01 scale. `merge_ranked`
//! (in the parent module) normalises every kind to its own best hit and then
//! breaks ties on the *raw* score it was given, so these numbers have to sit
//! below a realistic `ts_rank_cd` value for the indexed kinds — otherwise a
//! merely-adequate substring hit here would out-rank a genuinely well-ranked
//! FTS match every time the two are tied at 1.0 after normalisation.

use sqlx::PgPool;
use uuid::Uuid;

use super::{SearchKind, SearchRow};

pub(super) const CANDIDATE_LIMIT: i64 = 50;

pub(super) async fn search(
    pool: &PgPool,
    company_id: Uuid,
    kind: SearchKind,
    query: &str,
) -> Result<Vec<SearchRow>, sqlx::Error> {
    let sql = match kind {
        SearchKind::WorkspaceFile => WORKSPACE_FILES,
        SearchKind::Document => DOCUMENTS,
        SearchKind::Activity => ACTIVITY,
        SearchKind::Comment => COMMENTS,
        SearchKind::Connector => CONNECTORS,
        _ => unreachable!("indexed sources are searched by the parent module"),
    };
    sqlx::query_as(sql)
        .bind(company_id)
        .bind(query)
        .bind(CANDIDATE_LIMIT)
        .fetch_all(pool)
        .await
}

const WORKSPACE_FILES: &str = r#"
SELECT id,
       coalesce(nullif(title, ''), nullif(source_uri, ''), 'Untitled workspace file') AS title,
       media_type::text AS subtitle,
       left(coalesce(source_uri, ''), 280) AS snippet,
       updated_at::text AS updated_at,
       CASE
         WHEN lower(coalesce(title, source_uri, '')) = lower($2) THEN 0.05
         WHEN strpos(lower(coalesce(title, source_uri, '')), lower($2)) = 1 THEN 0.03
         ELSE 0.01
       END::real AS score,
       source_uri::text AS href_ref
  FROM memory_artifacts
 WHERE company_id = $1
   AND source_type = 'file'
   AND strpos(lower(concat_ws(' ', title, source_uri, media_type)), lower($2)) > 0
 ORDER BY score DESC, updated_at DESC, id
 LIMIT $3
"#;

const DOCUMENTS: &str = r#"
SELECT id,
       coalesce(nullif(title, ''), nullif(source_uri, ''), 'Untitled document') AS title,
       concat_ws(' · ', source_type, media_type)::text AS subtitle,
       left(
         CASE WHEN contains_pii
              THEN coalesce(redacted_text, '')
              ELSE coalesce(redacted_text, extracted_text, '')
          END,
         280
       ) AS snippet,
       updated_at::text AS updated_at,
       CASE
         WHEN lower(coalesce(title, source_uri, '')) = lower($2) THEN 0.05
         WHEN strpos(lower(coalesce(title, source_uri, '')), lower($2)) = 1 THEN 0.03
         ELSE 0.01
       END::real AS score,
       -- SearchKind::href never reads a Document's href_ref (it links by id
       -- alone); selecting source_uri here would be fetched and discarded.
       NULL::text AS href_ref
  FROM memory_artifacts
 WHERE company_id = $1
   AND source_type <> 'file'
   AND strpos(
         lower(concat_ws(
           ' ', title, source_uri, media_type,
           CASE WHEN contains_pii
                THEN coalesce(redacted_text, '')
                ELSE coalesce(redacted_text, extracted_text, '')
            END
         )),
         lower($2)
       ) > 0
 ORDER BY score DESC, updated_at DESC, id
 LIMIT $3
"#;

const ACTIVITY: &str = r#"
SELECT id,
       replace(event_type, '_', ' ')::text AS title,
       actor::text AS subtitle,
       left(payload::text, 280) AS snippet,
       created_at::text AS updated_at,
       CASE
         WHEN lower(event_type) = lower($2) THEN 0.05
         WHEN strpos(lower(event_type), lower($2)) = 1 THEN 0.03
         ELSE 0.01
       END::real AS score,
       -- SearchKind::href never reads Activity's href_ref (it links by
       -- ?event={id}); selecting task_id here would be fetched and discarded.
       NULL::text AS href_ref
  FROM task_events
 WHERE company_id = $1
   AND event_type <> 'stigmergic_note'
   -- Matching against payload::text would match the JSON's own key names
   -- (every event has an "id"/"status"/"task" key), so a search for any of
   -- those common words would hit nearly every row. jsonb_each_text gives
   -- the top-level values alone, so a match now means the value text
   -- actually contains the query, not merely that a key happens to.
   AND strpos(
         lower(concat_ws(
           ' ', event_type, actor,
           coalesce((
             SELECT string_agg(value, ' ')
               FROM jsonb_each_text(
                 CASE WHEN jsonb_typeof(payload) = 'object'
                      THEN payload ELSE '{}'::jsonb END
               )
           ), '')
         )),
         lower($2)
       ) > 0
 ORDER BY score DESC, created_at DESC, id
 LIMIT $3
"#;

const COMMENTS: &str = r#"
SELECT id, title, subtitle, snippet, updated_at, score, href_ref
  FROM (
    SELECT id,
           'Task comment'::text AS title,
           actor::text AS subtitle,
           left(coalesce(payload->>'note', ''), 280) AS snippet,
           created_at::text AS updated_at,
           CASE WHEN strpos(lower(coalesce(payload->>'note', '')), lower($2)) = 1
                THEN 0.03 ELSE 0.01 END::real AS score,
           ('task:' || task_id::text)::text AS href_ref,
           created_at
      FROM task_events
     WHERE company_id = $1
       AND event_type = 'stigmergic_note'
       AND strpos(lower(coalesce(payload->>'note', '')), lower($2)) > 0
    UNION ALL
    SELECT id,
           'Review comment'::text AS title,
           concat_ws(' · ', agent_id, path)::text AS subtitle,
           left(body, 280) AS snippet,
           created_at::text AS updated_at,
           CASE WHEN strpos(lower(body), lower($2)) = 1
                THEN 0.03 ELSE 0.01 END::real AS score,
           CASE WHEN task_id IS NULL THEN 'review:' || id::text
                ELSE 'task:' || task_id::text END::text AS href_ref,
           created_at
      FROM company_os_review_annotations
     WHERE company_id = $1
       AND strpos(lower(body), lower($2)) > 0
  ) comments
 ORDER BY score DESC, created_at DESC, id
 LIMIT $3
"#;

const CONNECTORS: &str = r#"
SELECT id,
       label::text AS title,
       concat_ws(' · ', provider_key, status)::text AS subtitle,
       left(connector_key, 280)::text AS snippet,
       updated_at::text AS updated_at,
       CASE
         WHEN lower(label) = lower($2) THEN 0.05
         WHEN strpos(lower(label), lower($2)) = 1 THEN 0.03
         ELSE 0.01
       END::real AS score,
       -- SearchKind::href never reads a Connector's href_ref (it links by
       -- id alone); selecting connector_key here would be fetched and
       -- discarded.
       NULL::text AS href_ref
  FROM company_connectors
 WHERE company_id = $1
   AND strpos(lower(concat_ws(' ', label, connector_key, provider_key, status)), lower($2)) > 0
 ORDER BY score DESC, updated_at DESC, id
 LIMIT $3
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_supplemental_query_is_company_bounded_and_literal() {
        for sql in [WORKSPACE_FILES, DOCUMENTS, ACTIVITY, COMMENTS, CONNECTORS] {
            assert!(
                sql.contains("company_id = $1"),
                "missing company scope: {sql}"
            );
            assert!(sql.contains("strpos("), "matching must stay literal: {sql}");
            assert!(sql.contains("LIMIT $3"), "query must be bounded: {sql}");
        }
    }

    #[test]
    fn document_search_never_projects_unredacted_pii() {
        assert!(DOCUMENTS.contains("CASE WHEN contains_pii"));
        assert!(DOCUMENTS.contains("THEN coalesce(redacted_text, '')"));
    }
}
