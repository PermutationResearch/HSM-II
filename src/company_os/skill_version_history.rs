//! Read surface over `company_skill_versions`: one row per change to a skill,
//! written by the database trigger in migration 20260901070000 so every
//! writer (import, lifecycle edit, trace2skill promotion) leaves history.
//!
//! The version table is append-only. "Which version did that run use" is a
//! join from the run's skill slug and start time to the latest version at or
//! before it; `version_at` does that lookup.

use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::{PgPool, types::Json as SqlxJson};
use uuid::Uuid;

#[derive(Clone, Debug, Serialize, sqlx::FromRow)]
pub struct SkillVersion {
    pub id: Uuid,
    pub skill_id: Uuid,
    pub version_seq: i32,
    pub declared_version: String,
    pub lifecycle: String,
    pub governance_class: String,
    pub content_sha256: String,
    pub body_sha256: String,
    /// Exact retained bytes. None means pre-retention history is incomplete.
    pub body: Option<String>,
    pub change_kind: String,
    pub changed_fields: Vec<String>,
    pub actor: String,
    pub snapshot: SqlxJson<serde_json::Value>,
    pub promotion_evidence: SqlxJson<serde_json::Value>,
    pub created_at: DateTime<Utc>,
}

const COLUMNS: &str = "id, skill_id, version_seq, declared_version, lifecycle, governance_class, \
     content_sha256, body_sha256, change_kind, changed_fields, actor, snapshot, \
     promotion_evidence, created_at, \
     (SELECT body FROM company_skill_bodies retained \
       WHERE retained.company_id=company_skill_versions.company_id \
         AND retained.body_sha256=company_skill_versions.body_sha256) AS body";

/// Full history of one skill, oldest first.
pub async fn list_versions(
    pool: &PgPool,
    company_id: Uuid,
    skill_id: Uuid,
) -> Result<Vec<SkillVersion>, sqlx::Error> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id).await?;
    let versions = sqlx::query_as::<_, SkillVersion>(&format!(
        "SELECT {COLUMNS} FROM company_skill_versions \
         WHERE company_id=$1 AND skill_id=$2 ORDER BY version_seq ASC"
    ))
    .bind(company_id)
    .bind(skill_id)
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(versions)
}

/// The version of a skill that was current at `at`: the latest version row
/// created at or before that instant. `None` when the skill did not exist yet.
pub async fn version_at(
    pool: &PgPool,
    company_id: Uuid,
    skill_id: Uuid,
    at: DateTime<Utc>,
) -> Result<Option<SkillVersion>, sqlx::Error> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id).await?;
    let version = sqlx::query_as::<_, SkillVersion>(&format!(
        "SELECT {COLUMNS} FROM company_skill_versions \
         WHERE company_id=$1 AND skill_id=$2 AND created_at <= $3 \
         ORDER BY version_seq DESC LIMIT 1"
    ))
    .bind(company_id)
    .bind(skill_id)
    .bind(at)
    .fetch_optional(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(version)
}

/// Promotion history across a company: every version row that entered or
/// left `promoted`, newest first.
pub async fn promotion_history(
    pool: &PgPool,
    company_id: Uuid,
    limit: i64,
) -> Result<Vec<SkillVersion>, sqlx::Error> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id).await?;
    let versions = sqlx::query_as::<_, SkillVersion>(&format!(
        "SELECT {COLUMNS} FROM company_skill_versions \
         WHERE company_id=$1 AND 'lifecycle' = ANY(changed_fields) \
         ORDER BY created_at DESC LIMIT $2"
    ))
    .bind(company_id)
    .bind(limit.clamp(1, 500))
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(versions)
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn company(pool: &PgPool, slug: &str) -> Uuid {
        sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES($1,'Skill versions') RETURNING id",
        )
        .bind(slug)
        .fetch_one(pool)
        .await
        .expect("seed company")
    }

    async fn skill(pool: &PgPool, company_id: Uuid, slug: &str) -> Uuid {
        sqlx::query_scalar(
            "INSERT INTO company_skills(company_id,slug,name,description,body,skill_path,source) \
             VALUES($1,$2,'Skill','desc','# v1','skills/x.md','test') RETURNING id",
        )
        .bind(company_id)
        .bind(slug)
        .fetch_one(pool)
        .await
        .expect("seed skill")
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn every_write_to_a_skill_leaves_a_version_row(pool: PgPool) {
        let company_id = company(&pool, "skill-versions-history").await;
        let skill_id = skill(&pool, company_id, "history").await;

        let created = list_versions(&pool, company_id, skill_id)
            .await
            .expect("list");
        assert_eq!(created.len(), 1);
        assert_eq!(created[0].version_seq, 1);
        assert_eq!(created[0].change_kind, "created");
        assert_eq!(created[0].lifecycle, "imported");
        assert_eq!(created[0].body_sha256.len(), 64);

        sqlx::query("UPDATE company_skills SET body='# v2' WHERE id=$1")
            .bind(skill_id)
            .execute(&pool)
            .await
            .expect("edit body");
        // A no-op write leaves no row.
        sqlx::query("UPDATE company_skills SET updated_at=now() WHERE id=$1")
            .bind(skill_id)
            .execute(&pool)
            .await
            .expect("touch");
        sqlx::query("UPDATE company_skills SET lifecycle='candidate' WHERE id=$1")
            .bind(skill_id)
            .execute(&pool)
            .await
            .expect("lifecycle");

        let history = list_versions(&pool, company_id, skill_id)
            .await
            .expect("list");
        let kinds: Vec<&str> = history.iter().map(|v| v.change_kind.as_str()).collect();
        assert_eq!(kinds, vec!["created", "body_changed", "lifecycle_changed"]);
        assert_ne!(history[0].body_sha256, history[1].body_sha256);
        assert_eq!(
            history[0].body.as_deref(),
            Some("# v1"),
            "old bytes survive the current row rewrite"
        );
        assert_eq!(history[1].body.as_deref(), Some("# v2"));
        assert_eq!(history[1].body_sha256, history[2].body_sha256);
        assert_eq!(history[2].changed_fields, vec!["lifecycle".to_string()]);

        let promotions = promotion_history(&pool, company_id, 10)
            .await
            .expect("promotions");
        assert_eq!(promotions.len(), 1);
        assert_eq!(promotions[0].lifecycle, "candidate");

        let at_start = version_at(&pool, company_id, skill_id, history[0].created_at)
            .await
            .expect("version_at")
            .expect("exists");
        assert_eq!(at_start.version_seq, 1);
        let before = version_at(
            &pool,
            company_id,
            skill_id,
            history[0].created_at - chrono::Duration::seconds(1),
        )
        .await
        .expect("version_at");
        assert!(before.is_none());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn version_rows_are_append_only(pool: PgPool) {
        let company_id = company(&pool, "skill-versions-append-only").await;
        let skill_id = skill(&pool, company_id, "append-only").await;
        let error = sqlx::query("UPDATE company_skill_versions SET actor='x' WHERE skill_id=$1")
            .bind(skill_id)
            .execute(&pool)
            .await
            .expect_err("update refused");
        assert!(error.to_string().contains("append-only"), "{error}");
        let error = sqlx::query("DELETE FROM company_skill_versions WHERE skill_id=$1")
            .bind(skill_id)
            .execute(&pool)
            .await
            .expect_err("delete refused");
        assert!(error.to_string().contains("append-only"), "{error}");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn retained_bodies_are_immutable_and_tenant_scoped(pool: PgPool) {
        let first = company(&pool, "skill-body-first").await;
        let second = company(&pool, "skill-body-second").await;
        let skill_id = skill(&pool, first, "body").await;
        let versions = list_versions(&pool, first, skill_id).await.unwrap();
        assert_eq!(versions[0].body.as_deref(), Some("# v1"));
        assert!(
            list_versions(&pool, second, skill_id)
                .await
                .unwrap()
                .is_empty()
        );
        let error = sqlx::query("UPDATE company_skill_bodies SET body=body WHERE company_id=$1")
            .bind(first)
            .execute(&pool)
            .await
            .expect_err("retained bytes cannot be rewritten");
        assert!(error.to_string().contains("append-only"), "{error}");
        let error = sqlx::query("DELETE FROM company_skill_bodies WHERE company_id=$1")
            .bind(first)
            .execute(&pool)
            .await
            .expect_err("retained bytes cannot be deleted");
        assert!(error.to_string().contains("append-only"), "{error}");
    }
}
