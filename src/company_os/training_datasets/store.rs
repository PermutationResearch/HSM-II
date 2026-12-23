use super::model::{self, Dataset, OntologyRule, SourceCase};
use super::{failure, HttpError};
use crate::company_os::decision_curation::model::{self as curation, CurationPayload};
use crate::company_os::{db_err, not_found};
use axum::http::StatusCode;
use serde_json::Value;
use sqlx::{types::Json as SqlxJson, FromRow, Postgres, Transaction};
use uuid::Uuid;

#[derive(FromRow)]
struct CaseRow {
    id: Uuid,
    episode_id: Uuid,
    task_id: Option<Uuid>,
    source_head_sequence: i64,
    source_head_hash: String,
    content_digest: String,
    document: SqlxJson<Value>,
}

async fn cases_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    ids: &[Uuid],
) -> Result<Vec<SourceCase>, HttpError> {
    let rows = sqlx::query_as::<_, CaseRow>(
        r#"SELECT c.id,c.episode_id,p.task_id,c.source_head_sequence,c.source_head_hash,
                  c.content_digest,c.document
             FROM company_decision_curations c
             JOIN company_decision_episodes p
               ON p.company_id=c.company_id AND p.id=c.episode_id
             JOIN LATERAL (
                 SELECT sequence,event_hash FROM company_decision_episode_events
                  WHERE company_id=c.company_id AND episode_id=c.episode_id
                  ORDER BY sequence DESC LIMIT 1
             ) head ON head.sequence=c.source_head_sequence AND head.event_hash=c.source_head_hash
            WHERE c.company_id=$1 AND c.id=ANY($2) AND c.kind='reusable_decision'
            ORDER BY c.id"#,
    )
    .bind(company_id)
    .bind(ids)
    .fetch_all(&mut **tx)
    .await
    .map_err(|error| db_err("load curated training examples", error))?;
    if rows.len() != ids.len() {
        return Err(failure(
            StatusCode::CONFLICT,
            "training_case_unavailable_or_stale",
        ));
    }
    rows.into_iter().map(case_from_row).collect()
}

fn case_from_row(row: CaseRow) -> Result<SourceCase, HttpError> {
    let request: curation::CreateCurationRequest = serde_json::from_value(row.document.0)
        .map_err(|error| db_err("read curated training example", error))?;
    let validated = curation::validate_and_digest(&request)
        .map_err(|error| db_err("validate stored training curation", error))?;
    if validated.digest != row.content_digest {
        return Err(failure(
            StatusCode::CONFLICT,
            "training_case_digest_mismatch",
        ));
    }
    let CurationPayload::ReusableDecision { eval_case, .. } = request.curation else {
        return Err(failure(
            StatusCode::CONFLICT,
            "training_case_unavailable_or_stale",
        ));
    };
    if !eval_case.expected_tools.is_empty() {
        return Err(failure(
            StatusCode::UNPROCESSABLE_ENTITY,
            "training_case_requires_tools",
        ));
    }
    Ok(SourceCase {
        curation_id: row.id,
        episode_id: row.episode_id,
        task_id: row.task_id,
        source_head_sequence: row.source_head_sequence,
        source_head_hash: row.source_head_hash,
        curation_digest: row.content_digest,
        prompt: eval_case.prompt,
        conditions: eval_case.conditions,
        completion: eval_case.expected_outcome,
    })
}

async fn rules_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    names: &[String],
) -> Result<Vec<OntologyRule>, HttpError> {
    use std::collections::{BTreeMap, BTreeSet};
    let mut pending: BTreeSet<_> = names.iter().cloned().collect();
    let mut selected = BTreeMap::new();
    let mut reads_state = false;
    while !pending.is_empty() {
        if selected.len() + pending.len() > model::MAX_RULES {
            return Err(failure(
                StatusCode::UNPROCESSABLE_ENTITY,
                "invalid_training_rule_count",
            ));
        }
        let batch: Vec<_> = std::mem::take(&mut pending).into_iter().collect();
        let rows = accepted_rules_tx(tx, company_id, &batch).await?;
        for rule in rows {
            // In an empty World, the compiler reports all references outside
            // local scope and builtins as unresolved, including function values.
            let parsed = company_os_world::world::parse_definition(
                &rule.source,
                &company_os_world::World::new(),
            )
            .map_err(|_| failure(StatusCode::CONFLICT, "invalid_training_rule_source"))?;
            if parsed.compiled.name.as_ref() != rule.name.as_str() {
                return Err(failure(StatusCode::CONFLICT, "training_rule_name_mismatch"));
            }
            reads_state |= parsed.own_effect != company_os_world::Effect::Pure;
            pending.extend(parsed.unknown);
            selected.insert(rule.name.clone(), rule);
        }
        pending.retain(|name| !selected.contains_key(name));
    }
    if reads_state {
        // Keys can be computed at runtime. Bind all revisions and values to
        // the tenant snapshot, without exporting keys or values to the model.
        let digest:String=sqlx::query_scalar(
            "SELECT encode(sha256(convert_to(COALESCE(jsonb_agg(jsonb_build_array(key,revision,value)
                ORDER BY key COLLATE \"C\")::text,'[]'),'UTF8')),'hex')
             FROM company_world_state WHERE company_id=$1")
            .bind(company_id).fetch_one(&mut **tx).await
            .map_err(|e| db_err("pin training World state",e))?;
        for rule in selected.values_mut() {
            rule.state_digest = Some(format!("sha256:{digest}"));
        }
    }
    Ok(selected.into_values().collect())
}

async fn accepted_rules_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    names: &[String],
) -> Result<Vec<OntologyRule>, HttpError> {
    let rows = sqlx::query_as::<_, (String, Uuid, String, String)>(
        r#"SELECT h.name,v.id,v.source_sha256,v.source
             FROM company_world_heads h
             JOIN company_world_versions v
               ON v.company_id=h.company_id AND v.id=h.version_id AND v.name=h.name
            WHERE h.company_id=$1 AND h.name=ANY($2) AND h.status='active'
              AND v.status='accepted' AND v.checks_passed
              AND EXISTS (
                  SELECT 1 FROM company_world_events e
                   WHERE e.company_id=h.company_id AND e.version_id=v.id AND e.name=h.name
                     AND e.kind='accepted' AND e.actor_kind='human'
              )
            ORDER BY h.name"#,
    )
    .bind(company_id)
    .bind(names)
    .fetch_all(&mut **tx)
    .await
    .map_err(|error| db_err("load accepted training ontology", error))?;
    if rows.len() != names.len() {
        return Err(failure(
            StatusCode::CONFLICT,
            "training_ontology_unavailable",
        ));
    }
    Ok(rows
        .into_iter()
        .map(|(name, version_id, source_sha256, source)| OntologyRule {
            state_digest: None,
            name,
            version_id,
            source_sha256,
            source,
        })
        .collect())
}

pub(super) async fn assemble_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    ids: &[Uuid],
    names: &[String],
) -> Result<Dataset, HttpError> {
    let rules = rules_tx(tx, company_id, names).await?;
    let cases = cases_tx(tx, company_id, ids).await?;
    model::assemble(company_id, rules, cases)
        .map_err(|code| failure(StatusCode::UNPROCESSABLE_ENTITY, code))
}

#[derive(FromRow)]
pub(super) struct StoredDataset {
    pub id: Uuid,
    pub dataset_digest: String,
    pub document: SqlxJson<Dataset>,
    pub proposed_by: String,
    pub decision: Option<String>,
    pub reviewed_by: Option<String>,
}

pub(super) async fn load_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    id: Uuid,
) -> Result<StoredDataset, HttpError> {
    let stored = sqlx::query_as::<_, StoredDataset>(
        r#"SELECT d.id,d.dataset_digest,d.document,d.proposed_by,r.decision,r.reviewed_by
             FROM company_model_training_datasets d
             LEFT JOIN company_model_training_dataset_reviews r
               ON r.company_id=d.company_id AND r.dataset_id=d.id AND r.dataset_digest=d.dataset_digest
            WHERE d.company_id=$1 AND d.id=$2"#,
    )
    .bind(company_id)
    .bind(id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|error| db_err("load training dataset", error))?
    .ok_or_else(|| not_found("training dataset not found"))?;
    if stored.document.0.company_id != company_id
        || stored.document.0.digest() != stored.dataset_digest
    {
        return Err(failure(
            StatusCode::CONFLICT,
            "training_dataset_digest_mismatch",
        ));
    }
    Ok(stored)
}

pub(super) async fn require_current_tx(
    tx: &mut Transaction<'_, Postgres>,
    stored: &StoredDataset,
) -> Result<(), HttpError> {
    let dataset = &stored.document.0;
    let ids: Vec<_> = dataset
        .train
        .iter()
        .chain(&dataset.held_out)
        .map(|case| case.curation_id)
        .collect();
    let names: Vec<_> = dataset.rules.iter().map(|rule| rule.name.clone()).collect();
    let current = assemble_tx(tx, dataset.company_id, &ids, &names).await?;
    if current.digest() != stored.dataset_digest {
        return Err(failure(
            StatusCode::CONFLICT,
            "training_dataset_sources_changed",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn dependencies_and_state_change_training_identity(pool: sqlx::PgPool) {
        let company = Uuid::new_v4();
        let mut tx = pool.begin().await.unwrap();
        sqlx::query("INSERT INTO companies(id,slug,display_name) VALUES($1,$2,'Training')")
            .bind(company)
            .bind(company.to_string())
            .execute(&mut *tx)
            .await
            .unwrap();
        for (name, source) in [
            ("route", "(defn route [] (limit))"),
            ("limit", "(defn limit [] (state-get \"cap\" 0))"),
            ("other", "(defn other [] 42)"),
        ] {
            let version:Uuid=sqlx::query_scalar("INSERT INTO company_world_versions(company_id,name,version,source,source_sha256,effect,check_report,checks_passed,status,proposed_by,proposed_by_kind,decided_by,decided_at) VALUES($1,$2,1,$3,$4,'reads_state','{}',true,'accepted','fixture','human','fixture',now()) RETURNING id")
            .bind(company).bind(name).bind(source).bind(format!("{:x}",Sha256::digest(source.as_bytes()))).fetch_one(&mut *tx).await.unwrap();
            sqlx::query("INSERT INTO company_world_events(company_id,kind,name,version_id,actor,actor_kind) VALUES($1,'accepted',$2,$3,'fixture','human')")
                .bind(company).bind(name).bind(version).execute(&mut *tx).await.unwrap();
            sqlx::query("INSERT INTO company_world_heads(company_id,name,version_id,status,updated_by) VALUES($1,$2,$3,'active','fixture')")
                .bind(company).bind(name).bind(version).execute(&mut *tx).await.unwrap();
        }
        let names = ["route".into()];
        let rules = rules_tx(&mut tx, company, &names).await.unwrap();
        assert_eq!(
            rules.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(),
            ["limit", "route"]
        );
        sqlx::query("INSERT INTO company_world_state(company_id,key,value,updated_by,updated_by_event_id) VALUES($1,'cap','913265','owner',gen_random_uuid())")
            .bind(company).execute(&mut *tx).await.unwrap();
        let changed = rules_tx(&mut tx, company, &names).await.unwrap();
        assert_ne!(
            serde_json::to_value(rules).unwrap(),
            serde_json::to_value(&changed).unwrap()
        );
        assert!(!serde_json::to_string(&changed).unwrap().contains("913265"));
        sqlx::query(
            "UPDATE company_world_heads SET status='retired' WHERE company_id=$1 AND name='limit'",
        )
        .bind(company)
        .execute(&mut *tx)
        .await
        .unwrap();
        assert!(rules_tx(&mut tx, company, &names).await.is_err());
        tx.rollback().await.unwrap();
    }
}
