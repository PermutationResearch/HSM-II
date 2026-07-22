//! Durable store for governed diff-review annotations (bead `hsm-fle`,
//! Task 21B persistence arc).
//!
//! Binding and fail-closed revalidation live in
//! [`super::governed_diff_review`], which is pure. This module is the thin
//! durable half: it persists an already-BOUND [`GovernedAnnotation`], so a
//! comment can only reach the table after it passed provenance, range,
//! collision-safety and bounds checks. There is deliberately no
//! "persist arbitrary text" entry point.
//!
//! Properties this layer owns:
//!
//! - **Bounded scope on every row.** company/task/run/attempt/agent/bead are
//!   stored, and reads are tenant-filtered. Nothing here is global.
//! - **Idempotent re-post.** Re-posting the identical annotation (same scope,
//!   same file digest, same anchored range, same body) collapses onto the
//!   existing row instead of duplicating, so a retried delivery is safe. The
//!   unique index is the authority; this code does not race a SELECT.
//! - **Authored receipt.** Every persisted annotation appends a
//!   `governance_events` row, consistent with the lease and hashline surfaces.
//!   A duplicate re-post does NOT author a second receipt — the receipt marks
//!   a new annotation, not a delivery attempt.
//! - **No authority.** Persisting or reading an annotation grants nothing.
//!   The table carries no approval/state column by design.

use anyhow::Result;
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

use super::governed_diff_review::GovernedAnnotation;

/// One stored annotation, as read back for a reviewer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredAnnotation {
    pub id: Uuid,
    pub agent_id: String,
    pub path: String,
    pub file_digest: String,
    pub start_line: u32,
    pub end_line: u32,
    pub body: String,
}

/// Outcome of a persist: whether this call created the row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PersistOutcome {
    pub id: Uuid,
    /// `false` when an identical annotation already existed (idempotent
    /// re-post). No second receipt is authored in that case.
    pub created: bool,
}

/// Persists a bound annotation, idempotently, and receipts a new one.
///
/// # Errors
///
/// Database failures. Validation is not repeated here — the annotation is
/// already bound, which is the only way to obtain a [`GovernedAnnotation`].
pub async fn persist_annotation(
    pool: &PgPool,
    annotation: &GovernedAnnotation,
) -> Result<PersistOutcome> {
    let scope = &annotation.provenance.scope;
    // ON CONFLICT DO NOTHING against the identity index makes the re-post
    // collapse in ONE statement — no read-then-write window to lose.
    let inserted: Option<Uuid> = sqlx::query_scalar(
        "INSERT INTO company_os_review_annotations
             (company_id, task_id, run_id, attempt_id, agent_id, bead_id,
              workspace_generation, backend, vcs_commit_id, vcs_change_id,
              path, file_digest,
              start_line, start_anchor, end_line, end_anchor, body)
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17)
         ON CONFLICT DO NOTHING
         RETURNING id",
    )
    .bind(scope.company_id)
    .bind(scope.task_id)
    .bind(scope.run_id)
    .bind(scope.attempt_id)
    .bind(&scope.agent_id)
    .bind(scope.bead_id.as_deref())
    .bind(i64::try_from(annotation.provenance.workspace_generation).unwrap_or(i64::MAX))
    .bind(&annotation.provenance.backend)
    .bind(&annotation.provenance.vcs_commit_id)
    .bind(annotation.provenance.vcs_change_id.as_deref())
    .bind(&annotation.path)
    .bind(&annotation.file_digest)
    .bind(i32::try_from(annotation.start.line).unwrap_or(i32::MAX))
    .bind(&annotation.start.anchor)
    .bind(i32::try_from(annotation.end.line).unwrap_or(i32::MAX))
    .bind(&annotation.end.anchor)
    .bind(&annotation.comment)
    .fetch_optional(pool)
    .await?;

    if let Some(id) = inserted {
        // Authored receipt: a NEW annotation is governance-visible. The body
        // is deliberately not copied into the receipt payload — the receipt
        // records that a comment was authored and where it is anchored, not
        // the prose itself.
        sqlx::query(
            "INSERT INTO governance_events
                 (company_id, actor, action, subject_type, subject_id, payload, severity)
             VALUES ($1, $2, 'review_annotation_authored', 'review_annotation', $3, $4, 'info')",
        )
        .bind(scope.company_id)
        .bind(&scope.agent_id)
        .bind(id.to_string())
        .bind(sqlx::types::Json(json!({
            "path": annotation.path,
            "file_digest": annotation.file_digest,
            "start_line": annotation.start.line,
            "end_line": annotation.end.line,
            "backend": annotation.provenance.backend,
            "vcs_commit_id": annotation.provenance.vcs_commit_id,
            "workspace_generation": annotation.provenance.workspace_generation,
            "bead_id": scope.bead_id,
        })))
        .execute(pool)
        .await?;
        return Ok(PersistOutcome { id, created: true });
    }

    // Already present: resolve the existing row's id for the caller.
    let existing: Uuid = sqlx::query_scalar(
        "SELECT id FROM company_os_review_annotations
         WHERE company_id = $1
           AND COALESCE(task_id, '00000000-0000-0000-0000-000000000000'::uuid)
               = COALESCE($2, '00000000-0000-0000-0000-000000000000'::uuid)
           AND COALESCE(run_id, '00000000-0000-0000-0000-000000000000'::uuid)
               = COALESCE($3, '00000000-0000-0000-0000-000000000000'::uuid)
           AND COALESCE(attempt_id, '00000000-0000-0000-0000-000000000000'::uuid)
               = COALESCE($4, '00000000-0000-0000-0000-000000000000'::uuid)
           AND agent_id = $5 AND path = $6 AND file_digest = $7
           AND start_line = $8 AND end_line = $9 AND md5(body) = md5($10)",
    )
    .bind(scope.company_id)
    .bind(scope.task_id)
    .bind(scope.run_id)
    .bind(scope.attempt_id)
    .bind(&scope.agent_id)
    .bind(&annotation.path)
    .bind(&annotation.file_digest)
    .bind(i32::try_from(annotation.start.line).unwrap_or(i32::MAX))
    .bind(i32::try_from(annotation.end.line).unwrap_or(i32::MAX))
    .bind(&annotation.comment)
    .fetch_one(pool)
    .await?;
    Ok(PersistOutcome {
        id: existing,
        created: false,
    })
}

/// Lists annotations for one file at one exact revision, for one tenant.
///
/// Filtering on `file_digest` is the point: annotations bound to a DIFFERENT
/// revision of the same path are not returned, because their anchors do not
/// describe this content. Stale ones surface through
/// [`super::governed_diff_review::revalidate`], not by leaking into this list.
///
/// # Errors
///
/// Database failures.
pub async fn list_annotations_for_file(
    pool: &PgPool,
    company_id: Uuid,
    path: &str,
    file_digest: &str,
) -> Result<Vec<StoredAnnotation>> {
    let rows: Vec<(Uuid, String, String, String, i32, i32, String)> = sqlx::query_as(
        "SELECT id, agent_id, path, file_digest, start_line, end_line, body
         FROM company_os_review_annotations
         WHERE company_id = $1 AND path = $2 AND file_digest = $3
         ORDER BY start_line, created_at, id",
    )
    .bind(company_id)
    .bind(path)
    .bind(file_digest)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(
            |(id, agent_id, path, file_digest, start_line, end_line, body)| StoredAnnotation {
                id,
                agent_id,
                path,
                file_digest,
                start_line: u32::try_from(start_line).unwrap_or(1),
                end_line: u32::try_from(end_line).unwrap_or(1),
                body,
            },
        )
        .collect())
}

#[cfg(test)]
mod tests {
    use hsm_hashline::{take_snapshot, SnapshotPolicy};

    use super::super::governed_diff_review::{
        bind_annotation, AnnotationBounds, AnnotationTarget, ReviewProvenance, ReviewScope,
    };
    use super::*;

    async fn company(pool: &PgPool) -> Uuid {
        sqlx::query_scalar(
            r#"INSERT INTO companies (slug, display_name, hsmii_home, metadata)
               VALUES ($1, 'Review Co', '/tmp/review', '{}')
               RETURNING id"#,
        )
        .bind(format!("review-{}", Uuid::new_v4()))
        .fetch_one(pool)
        .await
        .expect("company")
    }

    fn bound(company_id: Uuid, agent: &str, text: &str, comment: &str) -> GovernedAnnotation {
        let snapshot = take_snapshot(
            "src/f.rs",
            text.as_bytes(),
            7,
            "fence-abc",
            &SnapshotPolicy::default(),
        )
        .expect("snapshot");
        let provenance = ReviewProvenance {
            scope: ReviewScope {
                company_id,
                task_id: Some(Uuid::from_u128(2)),
                run_id: None,
                attempt_id: None,
                agent_id: agent.to_owned(),
                bead_id: Some("hsm-fle".to_owned()),
            },
            workspace_generation: snapshot.generation,
            backend: "git".to_owned(),
            vcs_commit_id: "commit-1".to_owned(),
            vcs_change_id: None,
            content_digest: snapshot.file_digest.clone(),
        };
        bind_annotation(
            &provenance,
            &snapshot,
            AnnotationTarget {
                path: "src/f.rs",
                start_line: 2,
                end_line: 2,
            },
            comment,
            AnnotationBounds::default(),
        )
        .expect("bind")
    }

    async fn receipt_count(pool: &PgPool, company_id: Uuid) -> i64 {
        sqlx::query_scalar(
            "SELECT COUNT(*) FROM governance_events
             WHERE company_id = $1 AND action = 'review_annotation_authored'",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn persisting_a_bound_annotation_authors_a_receipt(pool: PgPool) {
        let company_id = company(&pool).await;
        let annotation = bound(company_id, "reviewer-1", "a\nb\nc\n", "needs a doc comment");

        let outcome = persist_annotation(&pool, &annotation).await.unwrap();
        assert!(outcome.created);
        assert_eq!(receipt_count(&pool, company_id).await, 1);

        let listed =
            list_annotations_for_file(&pool, company_id, "src/f.rs", &annotation.file_digest)
                .await
                .unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].body, "needs a doc comment");
        assert_eq!(listed[0].agent_id, "reviewer-1");
        assert_eq!(listed[0].start_line, 2);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn an_identical_repost_collapses_and_does_not_double_receipt(pool: PgPool) {
        let company_id = company(&pool).await;
        let annotation = bound(company_id, "reviewer-1", "a\nb\nc\n", "same comment");

        let first = persist_annotation(&pool, &annotation).await.unwrap();
        let second = persist_annotation(&pool, &annotation).await.unwrap();
        assert!(first.created, "first post creates");
        assert!(!second.created, "identical re-post must collapse");
        assert_eq!(first.id, second.id, "the re-post resolves the same row");

        let listed =
            list_annotations_for_file(&pool, company_id, "src/f.rs", &annotation.file_digest)
                .await
                .unwrap();
        assert_eq!(listed.len(), 1, "a retry must not fan out");
        // A duplicate is not a new authored event.
        assert_eq!(receipt_count(&pool, company_id).await, 1);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_different_body_on_the_same_range_is_a_separate_annotation(pool: PgPool) {
        let company_id = company(&pool).await;
        let first = bound(company_id, "reviewer-1", "a\nb\nc\n", "first thought");
        let second = bound(company_id, "reviewer-1", "a\nb\nc\n", "second thought");
        assert!(persist_annotation(&pool, &first).await.unwrap().created);
        assert!(persist_annotation(&pool, &second).await.unwrap().created);

        let listed = list_annotations_for_file(&pool, company_id, "src/f.rs", &first.file_digest)
            .await
            .unwrap();
        assert_eq!(listed.len(), 2, "distinct comments both persist");
        assert_eq!(receipt_count(&pool, company_id).await, 2);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn annotations_are_tenant_isolated(pool: PgPool) {
        let alpha = company(&pool).await;
        let beta = company(&pool).await;
        let annotation = bound(alpha, "reviewer-1", "a\nb\nc\n", "alpha only");
        persist_annotation(&pool, &annotation).await.unwrap();

        let seen_by_alpha =
            list_annotations_for_file(&pool, alpha, "src/f.rs", &annotation.file_digest)
                .await
                .unwrap();
        assert_eq!(seen_by_alpha.len(), 1);

        let seen_by_beta =
            list_annotations_for_file(&pool, beta, "src/f.rs", &annotation.file_digest)
                .await
                .unwrap();
        assert!(
            seen_by_beta.is_empty(),
            "another tenant must not see the annotation"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_different_revision_of_the_same_path_is_not_returned(pool: PgPool) {
        let company_id = company(&pool).await;
        let annotation = bound(company_id, "reviewer-1", "a\nb\nc\n", "on the old revision");
        persist_annotation(&pool, &annotation).await.unwrap();

        // The file changed: a different full-file digest is a different
        // revision, and those anchors do not describe this content.
        let other = take_snapshot(
            "src/f.rs",
            b"a\nb_changed\nc\n",
            8,
            "fence-abc",
            &SnapshotPolicy::default(),
        )
        .expect("snapshot");
        let listed = list_annotations_for_file(&pool, company_id, "src/f.rs", &other.file_digest)
            .await
            .unwrap();
        assert!(
            listed.is_empty(),
            "annotations bound to another revision must not leak into this one"
        );
    }
}
