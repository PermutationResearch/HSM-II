//! PostgreSQL adapter for Improvement Episode attribution.
//!
//! Callers supply canonical source identifiers only. PostgreSQL validation
//! resolves and seals the underlying evidence; this adapter never evaluates,
//! promotes, or activates a candidate itself.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::types::Json;
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use crate::improvement_episode::{
    ImprovementBudget, ImprovementEpisode, ImprovementEpisodeError, ImprovementEpisodeRoot,
    ProtectedEvaluator,
};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ImprovementEvaluationBindingRecord {
    pub binding_id: Uuid,
    pub source_eval_run_id: Uuid,
    pub source_document: Value,
    pub source_digest: String,
    pub bound_by: String,
    pub bound_at: DateTime<Utc>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ImprovementPromotionBindingRecord {
    pub binding_id: Uuid,
    pub source_promotion_id: Uuid,
    pub promoted_skill_id: Uuid,
    pub source_document: Value,
    pub source_digest: String,
    pub bound_by: String,
    pub bound_at: DateTime<Utc>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ImprovementSuccessorBindingRecord {
    pub binding_id: Uuid,
    pub source_cycle_id: Uuid,
    pub promoted_skill_id: Uuid,
    pub exposure_run_id: Uuid,
    pub outcome_apply_id: Uuid,
    pub source_document: Value,
    pub source_digest: String,
    pub bound_by: String,
    pub bound_at: DateTime<Utc>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StoredImprovementEpisode {
    pub improvement_key: String,
    pub root: ImprovementEpisodeRoot,
    pub source_outcome_sequence: i64,
    pub source_outcome_event_hash: String,
    pub source_outcome_document: Value,
    pub source_outcome_document_digest: String,
    pub source_learning_sequence: i64,
    pub source_learning_event_hash: String,
    pub source_learning_document: Value,
    pub source_learning_document_digest: String,
    pub evaluations: Vec<ImprovementEvaluationBindingRecord>,
    pub promotions: Vec<ImprovementPromotionBindingRecord>,
    pub successor: Option<ImprovementSuccessorBindingRecord>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ImprovementEpisodeListItem {
    pub episode_id: Uuid,
    pub improvement_key: String,
    pub source_decision_episode_id: Uuid,
    pub learning_proposal_id: Uuid,
    pub opened_at: DateTime<Utc>,
}

#[derive(Debug)]
pub enum ImprovementEpisodeStoreError {
    Domain(ImprovementEpisodeError),
    InvalidImprovementKey,
    IdempotencyConflict,
    NotFound,
    CanonicalEvidenceUnavailable,
    Persistence(sqlx::Error),
}

impl From<ImprovementEpisodeError> for ImprovementEpisodeStoreError {
    fn from(value: ImprovementEpisodeError) -> Self {
        Self::Domain(value)
    }
}

impl From<sqlx::Error> for ImprovementEpisodeStoreError {
    fn from(value: sqlx::Error) -> Self {
        if value
            .as_database_error()
            .is_some_and(|error| matches!(error.code().as_deref(), Some("23503" | "23514")))
        {
            Self::CanonicalEvidenceUnavailable
        } else {
            Self::Persistence(value)
        }
    }
}

pub struct PostgresImprovementEpisodeRepository;

impl PostgresImprovementEpisodeRepository {
    pub async fn create_tx(
        tx: &mut Transaction<'_, Postgres>,
        improvement_key: &str,
        root: ImprovementEpisodeRoot,
    ) -> Result<StoredImprovementEpisode, ImprovementEpisodeStoreError> {
        validate_key(improvement_key)?;
        ImprovementEpisode::open(root.clone())?;
        let inserted = sqlx::query_scalar::<_, Uuid>(
            r#"INSERT INTO company_improvement_episodes
               (company_id,id,improvement_key,source_decision_episode_id,
                source_outcome_observation_id,learning_proposal_id,
                evaluator_ref,evaluator_version,evaluator_digest,max_trials,
                max_spend_microunits,opened_by,opened_at)
               VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13)
               ON CONFLICT DO NOTHING RETURNING id"#,
        )
        .bind(root.company_id)
        .bind(root.episode_id)
        .bind(improvement_key)
        .bind(root.source_decision_episode_id)
        .bind(root.source_outcome_observation_id)
        .bind(root.learning_proposal_id)
        .bind(&root.evaluator.evaluator_ref)
        .bind(&root.evaluator.evaluator_version)
        .bind(&root.evaluator.evaluator_digest)
        .bind(i64::from(root.budget.max_trials))
        .bind(
            i64::try_from(root.budget.max_spend_microunits).map_err(|_| {
                ImprovementEpisodeStoreError::Domain(ImprovementEpisodeError {
                    code: "invalid_improvement_budget",
                    field: "budget.max_spend_microunits",
                })
            })?,
        )
        .bind(&root.opened_by)
        .bind(root.opened_at)
        .fetch_optional(&mut **tx)
        .await?;

        if inserted.is_none() {
            let existing = Self::load_by_key_tx(tx, root.company_id, improvement_key).await?;
            if existing.root != root {
                return Err(ImprovementEpisodeStoreError::IdempotencyConflict);
            }
            return Ok(existing);
        }
        Self::load_tx(tx, root.company_id, root.episode_id).await
    }

    pub async fn bind_evaluation_tx(
        tx: &mut Transaction<'_, Postgres>,
        company_id: Uuid,
        episode_id: Uuid,
        source_eval_run_id: Uuid,
        actor: &str,
    ) -> Result<ImprovementEvaluationBindingRecord, ImprovementEpisodeStoreError> {
        validate_actor(actor)?;
        sqlx::query(
            r#"INSERT INTO company_improvement_evaluation_bindings
               (company_id,episode_id,source_eval_run_id,bound_by)
               VALUES($1,$2,$3,$4) ON CONFLICT DO NOTHING"#,
        )
        .bind(company_id)
        .bind(episode_id)
        .bind(source_eval_run_id)
        .bind(actor)
        .execute(&mut **tx)
        .await?;
        load_evaluation(tx, company_id, episode_id, source_eval_run_id).await
    }

    pub async fn bind_promotion_tx(
        tx: &mut Transaction<'_, Postgres>,
        company_id: Uuid,
        episode_id: Uuid,
        source_promotion_id: Uuid,
        actor: &str,
    ) -> Result<ImprovementPromotionBindingRecord, ImprovementEpisodeStoreError> {
        validate_actor(actor)?;
        sqlx::query(
            r#"INSERT INTO company_improvement_promotion_bindings
               (company_id,episode_id,source_promotion_id,promoted_skill_id,bound_by)
               VALUES($1,$2,$3,$4,$5) ON CONFLICT DO NOTHING"#,
        )
        .bind(company_id)
        .bind(episode_id)
        .bind(source_promotion_id)
        .bind(Uuid::nil())
        .bind(actor)
        .execute(&mut **tx)
        .await?;
        load_promotion(tx, company_id, episode_id, source_promotion_id).await
    }

    pub async fn bind_successor_tx(
        tx: &mut Transaction<'_, Postgres>,
        company_id: Uuid,
        episode_id: Uuid,
        source_cycle_id: Uuid,
        actor: &str,
    ) -> Result<ImprovementSuccessorBindingRecord, ImprovementEpisodeStoreError> {
        validate_actor(actor)?;
        sqlx::query(
            r#"INSERT INTO company_improvement_successor_bindings
               (company_id,episode_id,source_cycle_id,promoted_skill_id,
                exposure_run_id,outcome_apply_id,bound_by)
               VALUES($1,$2,$3,$4,$4,$4,$5) ON CONFLICT DO NOTHING"#,
        )
        .bind(company_id)
        .bind(episode_id)
        .bind(source_cycle_id)
        .bind(Uuid::nil())
        .bind(actor)
        .execute(&mut **tx)
        .await?;
        load_successor(tx, company_id, episode_id, source_cycle_id).await
    }

    pub async fn load_tx(
        tx: &mut Transaction<'_, Postgres>,
        company_id: Uuid,
        episode_id: Uuid,
    ) -> Result<StoredImprovementEpisode, ImprovementEpisodeStoreError> {
        let root = load_root(tx, company_id, "id", episode_id).await?;
        load_with_root(tx, root).await
    }

    pub async fn list_tx(
        tx: &mut Transaction<'_, Postgres>,
        company_id: Uuid,
    ) -> Result<Vec<ImprovementEpisodeListItem>, ImprovementEpisodeStoreError> {
        let rows = sqlx::query_as::<_, (Uuid, String, Uuid, Uuid, DateTime<Utc>)>(
            r#"SELECT id,improvement_key,source_decision_episode_id,
                      learning_proposal_id,opened_at
                 FROM company_improvement_episodes
                WHERE company_id=$1 ORDER BY opened_at DESC,id"#,
        )
        .bind(company_id)
        .fetch_all(&mut **tx)
        .await?;
        Ok(rows
            .into_iter()
            .map(|row| ImprovementEpisodeListItem {
                episode_id: row.0,
                improvement_key: row.1,
                source_decision_episode_id: row.2,
                learning_proposal_id: row.3,
                opened_at: row.4,
            })
            .collect())
    }

    async fn load_by_key_tx(
        tx: &mut Transaction<'_, Postgres>,
        company_id: Uuid,
        key: &str,
    ) -> Result<StoredImprovementEpisode, ImprovementEpisodeStoreError> {
        let root = load_root_by_key(tx, company_id, key).await?;
        load_with_root(tx, root).await
    }
}

#[derive(sqlx::FromRow)]
struct RootRow {
    company_id: Uuid,
    improvement_key: String,
    id: Uuid,
    source_decision_episode_id: Uuid,
    source_outcome_observation_id: Uuid,
    learning_proposal_id: Uuid,
    source_outcome_sequence: i64,
    source_outcome_event_hash: String,
    source_outcome_document: Json<Value>,
    source_outcome_document_digest: String,
    source_learning_sequence: i64,
    source_learning_event_hash: String,
    source_learning_document: Json<Value>,
    source_learning_document_digest: String,
    evaluator_ref: String,
    evaluator_version: String,
    evaluator_digest: String,
    max_trials: i32,
    max_spend_microunits: i64,
    opened_by: String,
    opened_at: DateTime<Utc>,
}

async fn load_root(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    _field: &str,
    episode_id: Uuid,
) -> Result<RootRow, ImprovementEpisodeStoreError> {
    root_query()
        .bind(company_id)
        .bind(episode_id)
        .fetch_optional(&mut **tx)
        .await?
        .ok_or(ImprovementEpisodeStoreError::NotFound)
}

async fn load_root_by_key(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    key: &str,
) -> Result<RootRow, ImprovementEpisodeStoreError> {
    sqlx::query_as::<_, RootRow>(
        r#"SELECT company_id,improvement_key,id,source_decision_episode_id,
                  source_outcome_observation_id,learning_proposal_id,
                  source_outcome_sequence,source_outcome_event_hash,
                  source_outcome_document,source_outcome_document_digest,
                  source_learning_sequence,source_learning_event_hash,
                  source_learning_document,source_learning_document_digest,
                  evaluator_ref,evaluator_version,evaluator_digest,max_trials,
                  max_spend_microunits,opened_by,opened_at
             FROM company_improvement_episodes
            WHERE company_id=$1 AND improvement_key=$2"#,
    )
    .bind(company_id)
    .bind(key)
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(ImprovementEpisodeStoreError::NotFound)
}

fn root_query() -> sqlx::query::QueryAs<'static, Postgres, RootRow, sqlx::postgres::PgArguments> {
    sqlx::query_as::<_, RootRow>(
        r#"SELECT company_id,improvement_key,id,source_decision_episode_id,
                  source_outcome_observation_id,learning_proposal_id,
                  source_outcome_sequence,source_outcome_event_hash,
                  source_outcome_document,source_outcome_document_digest,
                  source_learning_sequence,source_learning_event_hash,
                  source_learning_document,source_learning_document_digest,
                  evaluator_ref,evaluator_version,evaluator_digest,max_trials,
                  max_spend_microunits,opened_by,opened_at
             FROM company_improvement_episodes
            WHERE company_id=$1 AND id=$2"#,
    )
}

async fn load_with_root(
    tx: &mut Transaction<'_, Postgres>,
    row: RootRow,
) -> Result<StoredImprovementEpisode, ImprovementEpisodeStoreError> {
    let company_id = row.company_id;
    let episode_id = row.id;
    let evaluations =
        sqlx::query_as::<_, (Uuid, Uuid, Json<Value>, String, String, DateTime<Utc>)>(
            r#"SELECT id,source_eval_run_id,source_document,source_digest,bound_by,bound_at
             FROM company_improvement_evaluation_bindings
            WHERE company_id=$1 AND episode_id=$2 ORDER BY bound_at,id"#,
        )
        .bind(company_id)
        .bind(episode_id)
        .fetch_all(&mut **tx)
        .await?
        .into_iter()
        .map(|value| ImprovementEvaluationBindingRecord {
            binding_id: value.0,
            source_eval_run_id: value.1,
            source_document: value.2 .0,
            source_digest: value.3,
            bound_by: value.4,
            bound_at: value.5,
        })
        .collect();
    let promotions =
        sqlx::query_as::<_, (Uuid, Uuid, Uuid, Json<Value>, String, String, DateTime<Utc>)>(
            r#"SELECT id,source_promotion_id,promoted_skill_id,source_document,
                  source_digest,bound_by,bound_at
             FROM company_improvement_promotion_bindings
            WHERE company_id=$1 AND episode_id=$2 ORDER BY bound_at,id"#,
        )
        .bind(company_id)
        .bind(episode_id)
        .fetch_all(&mut **tx)
        .await?
        .into_iter()
        .map(|value| ImprovementPromotionBindingRecord {
            binding_id: value.0,
            source_promotion_id: value.1,
            promoted_skill_id: value.2,
            source_document: value.3 .0,
            source_digest: value.4,
            bound_by: value.5,
            bound_at: value.6,
        })
        .collect();
    let successor = sqlx::query_as::<
        _,
        (
            Uuid,
            Uuid,
            Uuid,
            Uuid,
            Uuid,
            Json<Value>,
            String,
            String,
            DateTime<Utc>,
        ),
    >(
        r#"SELECT id,source_cycle_id,promoted_skill_id,exposure_run_id,
                  outcome_apply_id,source_document,source_digest,bound_by,bound_at
             FROM company_improvement_successor_bindings
            WHERE company_id=$1 AND episode_id=$2"#,
    )
    .bind(company_id)
    .bind(episode_id)
    .fetch_optional(&mut **tx)
    .await?
    .map(|value| ImprovementSuccessorBindingRecord {
        binding_id: value.0,
        source_cycle_id: value.1,
        promoted_skill_id: value.2,
        exposure_run_id: value.3,
        outcome_apply_id: value.4,
        source_document: value.5 .0,
        source_digest: value.6,
        bound_by: value.7,
        bound_at: value.8,
    });
    let max_trials = u32::try_from(row.max_trials)
        .map_err(|_| ImprovementEpisodeStoreError::CanonicalEvidenceUnavailable)?;
    let max_spend_microunits = u64::try_from(row.max_spend_microunits)
        .map_err(|_| ImprovementEpisodeStoreError::CanonicalEvidenceUnavailable)?;
    Ok(StoredImprovementEpisode {
        improvement_key: row.improvement_key,
        root: ImprovementEpisodeRoot {
            episode_id,
            company_id,
            source_decision_episode_id: row.source_decision_episode_id,
            source_outcome_observation_id: row.source_outcome_observation_id,
            learning_proposal_id: row.learning_proposal_id,
            evaluator: ProtectedEvaluator {
                evaluator_ref: row.evaluator_ref,
                evaluator_version: row.evaluator_version,
                evaluator_digest: row.evaluator_digest,
            },
            budget: ImprovementBudget {
                max_trials,
                max_spend_microunits,
            },
            opened_by: row.opened_by,
            opened_at: row.opened_at,
        },
        source_outcome_sequence: row.source_outcome_sequence,
        source_outcome_event_hash: row.source_outcome_event_hash,
        source_outcome_document: row.source_outcome_document.0,
        source_outcome_document_digest: row.source_outcome_document_digest,
        source_learning_sequence: row.source_learning_sequence,
        source_learning_event_hash: row.source_learning_event_hash,
        source_learning_document: row.source_learning_document.0,
        source_learning_document_digest: row.source_learning_document_digest,
        evaluations,
        promotions,
        successor,
    })
}

async fn load_evaluation(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    episode_id: Uuid,
    source_id: Uuid,
) -> Result<ImprovementEvaluationBindingRecord, ImprovementEpisodeStoreError> {
    let value = sqlx::query_as::<_, (Uuid, Uuid, Json<Value>, String, String, DateTime<Utc>)>(
        r#"SELECT id,source_eval_run_id,source_document,source_digest,bound_by,bound_at
             FROM company_improvement_evaluation_bindings
            WHERE company_id=$1 AND episode_id=$2 AND source_eval_run_id=$3"#,
    )
    .bind(company_id)
    .bind(episode_id)
    .bind(source_id)
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(ImprovementEpisodeStoreError::CanonicalEvidenceUnavailable)?;
    Ok(ImprovementEvaluationBindingRecord {
        binding_id: value.0,
        source_eval_run_id: value.1,
        source_document: value.2 .0,
        source_digest: value.3,
        bound_by: value.4,
        bound_at: value.5,
    })
}

async fn load_promotion(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    episode_id: Uuid,
    source_id: Uuid,
) -> Result<ImprovementPromotionBindingRecord, ImprovementEpisodeStoreError> {
    let value =
        sqlx::query_as::<_, (Uuid, Uuid, Uuid, Json<Value>, String, String, DateTime<Utc>)>(
            r#"SELECT id,source_promotion_id,promoted_skill_id,source_document,
                  source_digest,bound_by,bound_at
             FROM company_improvement_promotion_bindings
            WHERE company_id=$1 AND episode_id=$2 AND source_promotion_id=$3"#,
        )
        .bind(company_id)
        .bind(episode_id)
        .bind(source_id)
        .fetch_optional(&mut **tx)
        .await?
        .ok_or(ImprovementEpisodeStoreError::CanonicalEvidenceUnavailable)?;
    Ok(ImprovementPromotionBindingRecord {
        binding_id: value.0,
        source_promotion_id: value.1,
        promoted_skill_id: value.2,
        source_document: value.3 .0,
        source_digest: value.4,
        bound_by: value.5,
        bound_at: value.6,
    })
}

async fn load_successor(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    episode_id: Uuid,
    source_id: Uuid,
) -> Result<ImprovementSuccessorBindingRecord, ImprovementEpisodeStoreError> {
    let value = sqlx::query_as::<
        _,
        (
            Uuid,
            Uuid,
            Uuid,
            Uuid,
            Uuid,
            Json<Value>,
            String,
            String,
            DateTime<Utc>,
        ),
    >(
        r#"SELECT id,source_cycle_id,promoted_skill_id,exposure_run_id,
                  outcome_apply_id,source_document,source_digest,bound_by,bound_at
             FROM company_improvement_successor_bindings
            WHERE company_id=$1 AND episode_id=$2 AND source_cycle_id=$3"#,
    )
    .bind(company_id)
    .bind(episode_id)
    .bind(source_id)
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(ImprovementEpisodeStoreError::CanonicalEvidenceUnavailable)?;
    Ok(ImprovementSuccessorBindingRecord {
        binding_id: value.0,
        source_cycle_id: value.1,
        promoted_skill_id: value.2,
        exposure_run_id: value.3,
        outcome_apply_id: value.4,
        source_document: value.5 .0,
        source_digest: value.6,
        bound_by: value.7,
        bound_at: value.8,
    })
}

fn validate_key(key: &str) -> Result<(), ImprovementEpisodeStoreError> {
    if key.is_empty() || key.trim() != key || key.len() > 200 {
        Err(ImprovementEpisodeStoreError::InvalidImprovementKey)
    } else {
        Ok(())
    }
}

fn validate_actor(actor: &str) -> Result<(), ImprovementEpisodeStoreError> {
    if actor.trim().is_empty() {
        Err(ImprovementEpisodeStoreError::CanonicalEvidenceUnavailable)
    } else {
        Ok(())
    }
}
