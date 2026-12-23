use hsm_api_contract::extension::canonical_input_digest;
use serde::Serialize;
use serde_json::{json, Value};
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use crate::company_os::{
    adaptive_retrieval::LexicalMode, company_memory_hybrid::lexical_query_for,
    work_package_governance::redact_secret_text,
};

use super::codex::MAX_INPUT_JSON_BYTES;

#[cfg(test)]
mod tests;

const SHARE_TAG: &str = "codex-share";
const MAX_ENTRIES: i64 = 4;
const MAX_FIELD_BYTES: i32 = 2048;
const CALIBRATION_WINDOW_DAYS: i32 = 30;

const RANKED_ENTRIES: &str = concat!(
    r#"WITH calibration_window AS (
        SELECT statement_timestamp() AS as_of,
               statement_timestamp() - make_interval(days => $7::int) AS since
    ), "#,
    include_str!("../flywheel_calibration/verified_memory_uses.sql"),
    r#", credited_versions AS (
        SELECT DISTINCT memory_id, memory_version, payload->>'content_digest' AS content_digest
          FROM verified_memory_uses
    )
    SELECT m.id, m.version, m.title, excerpt.body
      FROM company_memory_entries m
      CROSS JOIN LATERAL (SELECT COALESCE(m.redacted_body, m.body) AS body) excerpt
      CROSS JOIN LATERAL (
          SELECT to_tsvector('english', m.title || ' ' || excerpt.body) AS terms
      ) document
      CROSS JOIN websearch_to_tsquery('english', $3) query(terms)
      LEFT JOIN credited_versions credited
        ON credited.memory_id = m.id::text AND credited.memory_version = m.version::text
       AND credited.content_digest = 'sha256:' || encode(sha256(convert_to(
           format('{"body":%s,"memory_id":%s,"title":%s,"version":%s}',
                  to_json(excerpt.body), to_json(m.id), to_json(m.title), m.version), 'UTF8'
       )), 'hex')
     WHERE m.company_id = $1 AND m.scope = 'shared'
       AND m.company_agent_id IS NULL AND m.project_id IS NULL
       AND ((m.entity_type IS NULL AND m.entity_id IS NULL)
            OR (m.entity_type = 'task' AND m.entity_id = $2))
       AND $4 = ANY(m.tags) AND m.is_latest AND NOT m.contains_pii
       AND m.created_at <= statement_timestamp()
       AND (m.valid_from IS NULL OR m.valid_from <= statement_timestamp())
       AND (m.valid_to IS NULL OR m.valid_to >= statement_timestamp())
       AND btrim(excerpt.body) <> ''
       AND octet_length(m.title) <= $5 AND octet_length(excerpt.body) <= $5
       AND document.terms @@ query.terms
     ORDER BY (m.entity_type IS NOT NULL) DESC,
              ts_rank_cd(document.terms, query.terms) DESC,
              (credited.memory_id IS NOT NULL) DESC,
              m.id
     LIMIT $6"#,
);

#[derive(Serialize)]
pub(super) struct CodexMemoryReference {
    memory_id: Uuid,
    version: i32,
    content_digest: String,
}

pub(super) async fn append_evidence(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    task_id: Uuid,
    query: &str,
    input: &mut Value,
) -> Result<Vec<CodexMemoryReference>, sqlx::Error> {
    let query: String = query.chars().take(512).collect();
    let terms = lexical_query_for(&query, LexicalMode::WebsearchOr);
    if terms.is_empty() {
        return Ok(Vec::new());
    }

    // The join matches the canonical evidence JSON in its sorted key order.
    // A changed or further-redacted excerpt cannot inherit another excerpt's credit.
    let entries = sqlx::query_as::<_, (Uuid, i32, String, String)>(RANKED_ENTRIES)
        .bind(company_id)
        .bind(task_id.to_string())
        .bind(terms)
        .bind(SHARE_TAG)
        .bind(MAX_FIELD_BYTES)
        .bind(MAX_ENTRIES)
        .bind(CALIBRATION_WINDOW_DAYS)
        .fetch_all(&mut **tx)
        .await?;

    let mut evidence = Vec::new();
    let mut references = Vec::new();
    let mut remaining = MAX_INPUT_JSON_BYTES
        .saturating_sub(input.to_string().len())
        .saturating_sub(r#","memory_evidence":[]"#.len());
    for (id, version, title, body) in entries {
        let entry = json!({
            "memory_id": id,
            "version": version,
            "title": redact_secret_text(&title),
            "body": redact_secret_text(&body)
        });
        // Leave room for separators without cutting a rule mid-sentence.
        let bytes = entry.to_string().len() + 1;
        if bytes > remaining {
            continue;
        }
        remaining -= bytes;
        references.push(CodexMemoryReference {
            memory_id: id,
            version,
            content_digest: canonical_input_digest(&entry),
        });
        evidence.push(entry);
    }
    if !evidence.is_empty() {
        input["memory_evidence"] = Value::Array(evidence);
    }
    Ok(references)
}
