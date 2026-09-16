//! Governed consumption of qualified Improvement Episodes by later decisions.
//!
//! The SQL qualification view is the canonical admission boundary. This
//! adapter only exposes learnings backed by a passing independent evaluation,
//! an external promotion, and matching observed-successor evidence. Binding a
//! learning records attribution; it grants no policy or execution authority.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, sqlx::FromRow)]
pub struct QualifiedDecisionLearning {
    pub company_id: Uuid,
    pub improvement_episode_id: Uuid,
    pub source_decision_episode_id: Uuid,
    pub learning_proposal_id: Uuid,
    pub target_policy_ref: String,
    pub hypothesis: String,
    pub change_summary: String,
    pub source_outcome_document_digest: String,
    pub source_learning_document_digest: String,
    pub evaluation_binding_id: Uuid,
    pub source_eval_run_id: Uuid,
    pub evaluation_digest: String,
    pub promotion_binding_id: Uuid,
    pub source_promotion_id: Uuid,
    pub promoted_skill_id: Uuid,
    pub promotion_digest: String,
    pub successor_binding_id: Uuid,
    pub source_cycle_id: Uuid,
    pub successor_digest: String,
    pub qualified_at: DateTime<Utc>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, sqlx::FromRow)]
pub struct DecisionLearningInfluenceRecord {
    pub influence_id: Uuid,
    pub company_id: Uuid,
    pub decision_episode_id: Uuid,
    pub recommendation_sequence: i64,
    pub improvement_episode_id: Uuid,
    pub source_decision_episode_id: Uuid,
    pub learning_proposal_id: Uuid,
    pub target_policy_ref: String,
    pub hypothesis: String,
    pub change_summary: String,
    pub source_outcome_document_digest: String,
    pub source_learning_document_digest: String,
    pub evaluation_binding_id: Uuid,
    pub evaluation_digest: String,
    pub promotion_binding_id: Uuid,
    pub promotion_digest: String,
    pub promoted_skill_id: Uuid,
    pub successor_binding_id: Uuid,
    pub successor_digest: String,
    pub influenced_by: String,
    pub influenced_at: DateTime<Utc>,
}

#[derive(Debug)]
pub enum DecisionLearningConsumerError {
    InvalidActor,
    UnqualifiedLearning,
    Persistence(sqlx::Error),
}

impl From<sqlx::Error> for DecisionLearningConsumerError {
    fn from(error: sqlx::Error) -> Self {
        if error.as_database_error().is_some_and(|database| {
            let message = database.message();
            message.contains("fully qualified improvement episode")
                || message.contains("predates qualification evidence")
        }) {
            Self::UnqualifiedLearning
        } else {
            Self::Persistence(error)
        }
    }
}

pub struct PostgresDecisionLearningConsumer;

impl PostgresDecisionLearningConsumer {
    /// Return only policy deltas whose complete evidence chain is qualified by
    /// the canonical SQL view for this tenant.
    pub async fn list_qualified_tx(
        tx: &mut Transaction<'_, Postgres>,
        company_id: Uuid,
    ) -> Result<Vec<QualifiedDecisionLearning>, DecisionLearningConsumerError> {
        set_tenant(tx, company_id).await?;
        Ok(sqlx::query_as::<_, QualifiedDecisionLearning>(
            r#"SELECT company_id, improvement_episode_id,
                      source_decision_episode_id, learning_proposal_id,
                      target_policy_ref, hypothesis, change_summary,
                      source_outcome_document_digest,
                      source_learning_document_digest,
                      evaluation_binding_id, source_eval_run_id,
                      evaluation_digest, promotion_binding_id,
                      source_promotion_id, promoted_skill_id, promotion_digest,
                      successor_binding_id, source_cycle_id, successor_digest,
                      qualified_at
                 FROM company_qualified_decision_learnings
                WHERE company_id=$1
                ORDER BY qualified_at, improvement_episode_id"#,
        )
        .bind(company_id)
        .fetch_all(&mut **tx)
        .await?)
    }

    /// Bind one qualified learning to the exact recommendation event that
    /// consumed it. The database derives every evidence identifier and digest
    /// from the qualification view so callers cannot forge attribution.
    pub async fn bind_to_recommendation_tx(
        tx: &mut Transaction<'_, Postgres>,
        company_id: Uuid,
        decision_episode_id: Uuid,
        recommendation_sequence: i64,
        improvement_episode_id: Uuid,
        influenced_by: &str,
    ) -> Result<DecisionLearningInfluenceRecord, DecisionLearningConsumerError> {
        if influenced_by.trim().is_empty() {
            return Err(DecisionLearningConsumerError::InvalidActor);
        }
        set_tenant(tx, company_id).await?;
        Ok(sqlx::query_as::<_, DecisionLearningInfluenceRecord>(
            r#"INSERT INTO company_decision_learning_influences
                   (company_id, decision_episode_id, recommendation_sequence,
                    improvement_episode_id, influenced_by)
               VALUES($1,$2,$3,$4,$5)
               RETURNING id AS influence_id, company_id, decision_episode_id,
                         recommendation_sequence, improvement_episode_id,
                         source_decision_episode_id, learning_proposal_id,
                         target_policy_ref, hypothesis, change_summary,
                         source_outcome_document_digest,
                         source_learning_document_digest, evaluation_binding_id,
                         evaluation_digest, promotion_binding_id,
                         promotion_digest, promoted_skill_id,
                         successor_binding_id, successor_digest,
                         influenced_by, influenced_at"#,
        )
        .bind(company_id)
        .bind(decision_episode_id)
        .bind(recommendation_sequence)
        .bind(improvement_episode_id)
        .bind(influenced_by.trim())
        .fetch_one(&mut **tx)
        .await?)
    }

    /// Reconstruct the exact qualified learnings supplied to recommendations
    /// in one Decision Episode.
    pub async fn load_for_decision_tx(
        tx: &mut Transaction<'_, Postgres>,
        company_id: Uuid,
        decision_episode_id: Uuid,
    ) -> Result<Vec<DecisionLearningInfluenceRecord>, DecisionLearningConsumerError> {
        set_tenant(tx, company_id).await?;
        Ok(sqlx::query_as::<_, DecisionLearningInfluenceRecord>(
            r#"SELECT id AS influence_id, company_id, decision_episode_id,
                      recommendation_sequence, improvement_episode_id,
                      source_decision_episode_id, learning_proposal_id,
                      target_policy_ref, hypothesis, change_summary,
                      source_outcome_document_digest,
                      source_learning_document_digest, evaluation_binding_id,
                      evaluation_digest, promotion_binding_id,
                      promotion_digest, promoted_skill_id,
                      successor_binding_id, successor_digest,
                      influenced_by, influenced_at
                 FROM company_decision_learning_influences
                WHERE company_id=$1 AND decision_episode_id=$2
                ORDER BY recommendation_sequence, influenced_at, id"#,
        )
        .bind(company_id)
        .bind(decision_episode_id)
        .fetch_all(&mut **tx)
        .await?)
    }
}

async fn set_tenant(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
) -> Result<(), sqlx::Error> {
    sqlx::query("SELECT set_config('app.current_company_id',$1,true)")
        .bind(company_id.to_string())
        .execute(&mut **tx)
        .await?;
    Ok(())
}
