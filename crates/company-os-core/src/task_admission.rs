//! Canonical task-admission policy for every execution entry point.
//!
//! Coordination, presence, assignment, or a high scheduler score never grant
//! execution authority. Admission is a transaction over the Company OS task
//! row and its dependency rows.

use chrono::{DateTime, Utc};
use sqlx::{FromRow, Postgres, Transaction};
use uuid::Uuid;

/// SQL predicate for a task alias `t`. Keep every frontier/dispatcher query on
/// this exact gate; transactional mutation paths additionally lock the rows.
pub const FRONTIER_DEPENDENCY_GATE_SQL: &str = r#"
    (t.blocked_by_task_id IS NULL OR EXISTS (
        SELECT 1 FROM tasks bt
        WHERE bt.id = t.blocked_by_task_id
          AND bt.company_id = t.company_id
          AND bt.state IN ('done', 'closed', 'cancelled')
    ))
    AND NOT EXISTS (
        SELECT 1 FROM task_dependencies d
        JOIN tasks dt
          ON dt.id = d.depends_on_task_id
         AND dt.company_id = d.company_id
        WHERE d.company_id = t.company_id
          AND d.task_id = t.id
          AND dt.state NOT IN ('done', 'closed', 'cancelled')
    )
"#;

/// Effective operator override per task. This is the canonical derivation used
/// by both admission enforcement and operator projections.
pub const EFFECTIVE_OPERATOR_OVERRIDE_SQL: &str = r#"SELECT DISTINCT ON (o.task_id)
                  o.id, o.task_id, o.action, o.reason, o.actor, o.receipt_id,
                  o.ledger_sequence, o.created_at
             FROM company_flywheel_admission_overrides o
            WHERE o.company_id = $1
              AND o.action IN ('hold','release')
              AND NOT EXISTS (
                    SELECT 1 FROM company_flywheel_admission_overrides r
                     WHERE r.company_id = o.company_id AND r.supersedes_id = o.id)
            ORDER BY o.task_id, o.ledger_sequence DESC"#;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskAdmissionKind {
    Fresh,
    Renewal,
}

impl TaskAdmissionKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Fresh => "fresh",
            Self::Renewal => "renewal",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskAdmissionRefusal {
    NotFound,
    StateNotOpen,
    RequiresHuman,
    DependencyBlocked,
    CheckedOut,
    RunningExecution,
    OperatorHeld,
    ExternalClaimUnsettled,
}

impl TaskAdmissionRefusal {
    pub fn code(self) -> &'static str {
        match self {
            Self::NotFound => "task_not_found",
            Self::StateNotOpen => "task_state_not_open",
            Self::RequiresHuman => "requires_human",
            Self::DependencyBlocked => "dependency_blocked",
            Self::CheckedOut => "active_checkout",
            Self::RunningExecution => "running_execution",
            Self::OperatorHeld => "operator_held",
            Self::ExternalClaimUnsettled => "external_claim_unsettled",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AdmissionPurpose {
    Readiness,
    Execution,
}

#[derive(FromRow)]
struct AdmissionTaskRow {
    state: String,
    requires_human: bool,
    checked_out_by: Option<String>,
    checked_out_until: Option<DateTime<Utc>>,
}

/// Lock and evaluate a checkout admission. Dependency rows are SHARE-locked so
/// predecessor completion and successor admission have a deterministic order.
pub async fn check_checkout_admission_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    task_id: Uuid,
    requested_agent: &str,
) -> Result<Result<TaskAdmissionKind, TaskAdmissionRefusal>, sqlx::Error> {
    check_task_admission_tx(
        tx,
        company_id,
        task_id,
        requested_agent,
        AdmissionPurpose::Execution,
    )
    .await
}

/// Lock and evaluate whether a task is ready for advisory selection or for
/// preparing a server-owned external claim. Readiness does not grant execution
/// authority and therefore does not require that claim to have settled yet.
pub async fn check_task_readiness_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    task_id: Uuid,
    requested_agent: &str,
) -> Result<Result<TaskAdmissionKind, TaskAdmissionRefusal>, sqlx::Error> {
    check_task_admission_tx(
        tx,
        company_id,
        task_id,
        requested_agent,
        AdmissionPurpose::Readiness,
    )
    .await
}

async fn check_task_admission_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    task_id: Uuid,
    requested_agent: &str,
    purpose: AdmissionPurpose,
) -> Result<Result<TaskAdmissionKind, TaskAdmissionRefusal>, sqlx::Error> {
    let Some(task) = sqlx::query_as::<_, AdmissionTaskRow>(
        r#"SELECT state, requires_human, checked_out_by, checked_out_until
           FROM tasks
           WHERE id=$1 AND company_id=$2
           FOR UPDATE"#,
    )
    .bind(task_id)
    .bind(company_id)
    .fetch_optional(&mut **tx)
    .await?
    else {
        return Ok(Err(TaskAdmissionRefusal::NotFound));
    };

    let hold_sql = format!(
        "SELECT EXISTS(SELECT 1 FROM ({EFFECTIVE_OPERATOR_OVERRIDE_SQL}) effective WHERE task_id=$2 AND action='hold')"
    );
    let operator_held: bool = sqlx::query_scalar(&hold_sql)
        .bind(company_id)
        .bind(task_id)
        .fetch_one(&mut **tx)
        .await?;
    if operator_held {
        return Ok(Err(TaskAdmissionRefusal::OperatorHeld));
    }

    if task.requires_human {
        return Ok(Err(TaskAdmissionRefusal::RequiresHuman));
    }

    let now = Utc::now();
    let active_checkout = task
        .checked_out_until
        .is_some_and(|expires_at| expires_at > now);
    let same_agent = task
        .checked_out_by
        .as_deref()
        .is_some_and(|owner| owner.trim().eq_ignore_ascii_case(requested_agent.trim()));
    let kind = match task.state.as_str() {
        "open" => {
            if active_checkout && !same_agent {
                return Ok(Err(TaskAdmissionRefusal::CheckedOut));
            }
            TaskAdmissionKind::Fresh
        }
        "in_progress" if active_checkout && same_agent => TaskAdmissionKind::Renewal,
        _ => return Ok(Err(TaskAdmissionRefusal::StateNotOpen)),
    };

    // Lock every predecessor row in a stable order before evaluating the gate.
    // FOR SHARE conflicts with a concurrent predecessor UPDATE, so either its
    // completion commits first and admission observes it, or admission refuses
    // against the prior state before completion proceeds.
    sqlx::query(
        r#"SELECT predecessor.id
           FROM tasks current_task
           JOIN tasks predecessor
             ON predecessor.id = current_task.blocked_by_task_id
            AND predecessor.company_id = current_task.company_id
           WHERE current_task.id=$1 AND current_task.company_id=$2
           ORDER BY predecessor.id
           FOR SHARE OF predecessor"#,
    )
    .bind(task_id)
    .bind(company_id)
    .fetch_all(&mut **tx)
    .await?;
    sqlx::query(
        r#"SELECT predecessor.id
           FROM task_dependencies dependency
           JOIN tasks predecessor
             ON predecessor.id = dependency.depends_on_task_id
            AND predecessor.company_id = dependency.company_id
           WHERE dependency.task_id=$1 AND dependency.company_id=$2
           ORDER BY predecessor.id
           FOR SHARE OF predecessor"#,
    )
    .bind(task_id)
    .bind(company_id)
    .fetch_all(&mut **tx)
    .await?;

    let dependency_sql = format!(
        "SELECT ({FRONTIER_DEPENDENCY_GATE_SQL}) FROM tasks t WHERE t.id=$1 AND t.company_id=$2"
    );
    let dependency_ready: bool = sqlx::query_scalar(&dependency_sql)
        .bind(task_id)
        .bind(company_id)
        .fetch_one(&mut **tx)
        .await?;
    if !dependency_ready {
        return Ok(Err(TaskAdmissionRefusal::DependencyBlocked));
    }

    if kind == TaskAdmissionKind::Fresh {
        let running: bool = sqlx::query_scalar(
            r#"SELECT EXISTS(
                 SELECT 1 FROM agent_runs
                 WHERE company_id=$1 AND task_id=$2 AND status='running'
               )"#,
        )
        .bind(company_id)
        .bind(task_id)
        .fetch_one(&mut **tx)
        .await?;
        if running {
            return Ok(Err(TaskAdmissionRefusal::RunningExecution));
        }
    }

    if purpose == AdmissionPurpose::Execution {
        // A task may be linked and selected before its server-owned claim
        // settles, but it cannot execute until every exact link observes the
        // latest exact claim as definitively applied. Reconciliation mutates
        // external_observation on the operation, so that is the authoritative
        // observation rather than an attempt-result join.
        let external_claims_settled: bool = sqlx::query_scalar(
            r#"SELECT NOT EXISTS (
                   SELECT 1
                   FROM bead_task_correlations correlation
                   WHERE correlation.company_id=$1
                     AND correlation.task_id=$2
                     AND correlation.phase='linked'
                     AND NOT EXISTS (
                         SELECT 1
                         FROM company_bead_outbox_operations operation
                         WHERE operation.company_id=correlation.company_id
                           AND operation.task_id=correlation.task_id
                           AND operation.bead_id=correlation.bead_id
                           AND operation.operation='claim'
                           AND operation.id=(
                               SELECT latest.id
                               FROM company_bead_outbox_operations latest
                               WHERE latest.company_id=correlation.company_id
                                 AND latest.task_id=correlation.task_id
                                 AND latest.bead_id=correlation.bead_id
                                 AND latest.operation='claim'
                               ORDER BY latest.ledger_sequence DESC
                               LIMIT 1
                           )
                           AND operation.status='applied'
                           AND operation.external_observation->>'classification'
                               IN ('applied','lost_success')
                           AND operation.external_observation->>'external_status'='in_progress'
                           AND EXISTS (
                               SELECT 1
                               FROM company_bead_outbox_events event
                               WHERE event.operation_id=operation.id
                                 AND event.kind IN ('applied','reconciled_applied')
                           )
                     )
               )"#,
        )
        .bind(company_id)
        .bind(task_id)
        .fetch_one(&mut **tx)
        .await?;
        if !external_claims_settled {
            return Ok(Err(TaskAdmissionRefusal::ExternalClaimUnsettled));
        }
    }

    Ok(Ok(kind))
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn seed_company_and_tasks(pool: &sqlx::PgPool, slug: &str) -> (Uuid, Uuid, Uuid) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES($1,$2) RETURNING id",
        )
        .bind(slug)
        .bind(slug)
        .fetch_one(pool)
        .await
        .unwrap();
        let predecessor: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'predecessor','open',1) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .unwrap();
        let successor: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'successor','open',2) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .unwrap();
        (company_id, predecessor, successor)
    }

    async fn record_operator_override(
        pool: &sqlx::PgPool,
        company_id: Uuid,
        task_id: Uuid,
        action: &str,
        supersedes_id: Option<Uuid>,
    ) -> Uuid {
        let receipt_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO governance_events(
                   company_id,actor,action,subject_type,subject_id,payload,severity,origin
               ) VALUES($1,'operator','authored_admission_override_applied','task',$2,'{}','info','system')
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(task_id.to_string())
        .fetch_one(pool)
        .await
        .unwrap();
        sqlx::query_scalar(
            r#"INSERT INTO company_flywheel_admission_overrides(
                   company_id,task_id,action,supersedes_id,reason,actor,receipt_id
               ) VALUES($1,$2,$3,$4,'operator decision under test','operator',$5)
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(task_id)
        .bind(action)
        .bind(supersedes_id)
        .bind(receipt_id)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    async fn link_task(pool: &sqlx::PgPool, company_id: Uuid, task_id: Uuid, bead_id: &str) {
        sqlx::query(
            r#"INSERT INTO bead_task_correlations(
                   company_id,bead_id,task_id,phase,provenance,created_by
               ) VALUES($1,$2,$3,'linked','test','test')"#,
        )
        .bind(company_id)
        .bind(bead_id)
        .bind(task_id)
        .execute(pool)
        .await
        .unwrap();
    }

    async fn insert_claim_operation(
        pool: &sqlx::PgPool,
        company_id: Uuid,
        task_id: Uuid,
        bead_id: &str,
        status: &str,
        classification: Option<&str>,
        external_status: Option<&str>,
        event_kind: Option<&str>,
    ) -> Uuid {
        let receipt_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO governance_events(
                   company_id,actor,action,subject_type,subject_id,payload,severity,origin
               ) VALUES($1,'test','authored_bead_outbox_prepared','bead',$2,'{}','info','system')
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(bead_id)
        .fetch_one(pool)
        .await
        .unwrap();
        let operation_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_bead_outbox_operations(
                   company_id,bead_id,task_id,operation,idempotency_key,request_hash,
                   status,receipt_id,created_by,external_observation
               ) VALUES(
                   $1,$2,$3,'claim',$4,'test-request-hash',$5,$6,'test',
                   CASE WHEN $7::text IS NULL THEN NULL ELSE jsonb_build_object(
                       'schema','company_os.bead_outbox_observation.v1',
                       'classification',$7::text,
                       'external_status',$8::text
                   ) END
               ) RETURNING id"#,
        )
        .bind(company_id)
        .bind(bead_id)
        .bind(task_id)
        .bind(format!("test-claim-{}", Uuid::new_v4()))
        .bind(status)
        .bind(receipt_id)
        .bind(classification)
        .bind(external_status)
        .fetch_one(pool)
        .await
        .unwrap();
        if let Some(event_kind) = event_kind {
            sqlx::query(
                "INSERT INTO company_bead_outbox_events(operation_id,sequence,kind) VALUES($1,0,$2)",
            )
            .bind(operation_id)
            .bind(event_kind)
            .execute(pool)
            .await
            .unwrap();
        }
        operation_id
    }

    async fn execution_admission(
        pool: &sqlx::PgPool,
        company_id: Uuid,
        task_id: Uuid,
    ) -> Result<TaskAdmissionKind, TaskAdmissionRefusal> {
        let mut tx = pool.begin().await.unwrap();
        let result = check_checkout_admission_tx(&mut tx, company_id, task_id, "worker-a")
            .await
            .unwrap();
        tx.rollback().await.unwrap();
        result
    }

    async fn readiness_admission(
        pool: &sqlx::PgPool,
        company_id: Uuid,
        task_id: Uuid,
    ) -> Result<TaskAdmissionKind, TaskAdmissionRefusal> {
        let mut tx = pool.begin().await.unwrap();
        let result = check_task_readiness_tx(&mut tx, company_id, task_id, "worker-a")
            .await
            .unwrap();
        tx.rollback().await.unwrap();
        result
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn linked_task_is_ready_before_claim_settles_but_cannot_execute(pool: sqlx::PgPool) {
        let (company_id, _, task_id) =
            seed_company_and_tasks(&pool, "admission-linked-without-claim").await;
        link_task(&pool, company_id, task_id, "hsm-linked-without-claim").await;

        assert_eq!(
            readiness_admission(&pool, company_id, task_id).await,
            Ok(TaskAdmissionKind::Fresh)
        );
        assert_eq!(
            execution_admission(&pool, company_id, task_id).await,
            Err(TaskAdmissionRefusal::ExternalClaimUnsettled)
        );
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn unsettled_or_inconsistent_claim_evidence_refuses_execution(pool: sqlx::PgPool) {
        let cases = [
            (
                "admission-claim-prepared",
                "hsm-claim-prepared",
                "prepared",
                None,
                None,
                Some("prepared"),
            ),
            (
                "admission-claim-nondefinitive",
                "hsm-claim-nondefinitive",
                "reconciliation_required",
                Some("lost_success"),
                Some("in_progress"),
                Some("reconciled_applied"),
            ),
            (
                "admission-claim-wrong-observation",
                "hsm-claim-wrong-observation",
                "applied",
                Some("ambiguous"),
                Some("in_progress"),
                Some("applied"),
            ),
            (
                "admission-claim-wrong-status",
                "hsm-claim-wrong-status",
                "applied",
                Some("applied"),
                Some("open"),
                Some("applied"),
            ),
            (
                "admission-claim-wrong-event",
                "hsm-claim-wrong-event",
                "applied",
                Some("applied"),
                Some("in_progress"),
                Some("executing"),
            ),
        ];
        for (slug, bead_id, status, classification, external_status, event_kind) in cases {
            let (company_id, _, task_id) = seed_company_and_tasks(&pool, slug).await;
            link_task(&pool, company_id, task_id, bead_id).await;
            insert_claim_operation(
                &pool,
                company_id,
                task_id,
                bead_id,
                status,
                classification,
                external_status,
                event_kind,
            )
            .await;

            assert_eq!(
                execution_admission(&pool, company_id, task_id).await,
                Err(TaskAdmissionRefusal::ExternalClaimUnsettled),
                "case {slug} must refuse execution"
            );
        }
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn causally_newer_unsettled_claim_invalidates_older_settlement(pool: sqlx::PgPool) {
        let (company_id, _, task_id) =
            seed_company_and_tasks(&pool, "admission-newer-unsettled-claim").await;
        let bead_id = "hsm-newer-unsettled-claim";
        link_task(&pool, company_id, task_id, bead_id).await;

        // Begin this transaction first. Its `now()` value will be older even
        // though its claim INSERT happens after the settled claim below.
        let mut early_transaction = pool.begin().await.unwrap();
        let _: chrono::DateTime<Utc> = sqlx::query_scalar("SELECT now()")
            .fetch_one(&mut *early_transaction)
            .await
            .unwrap();

        let settled = insert_claim_operation(
            &pool,
            company_id,
            task_id,
            bead_id,
            "applied",
            Some("applied"),
            Some("in_progress"),
            Some("applied"),
        )
        .await;
        assert_eq!(
            execution_admission(&pool, company_id, task_id).await,
            Ok(TaskAdmissionKind::Fresh)
        );

        let receipt_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO governance_events(
                   company_id,actor,action,subject_type,subject_id,payload,severity,origin
               ) VALUES($1,'test','authored_bead_outbox_prepared','bead',$2,'{}','info','system')
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(bead_id)
        .fetch_one(&mut *early_transaction)
        .await
        .unwrap();
        let unsettled: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_bead_outbox_operations(
                   company_id,bead_id,task_id,operation,idempotency_key,request_hash,
                   status,receipt_id,created_by
               ) VALUES($1,$2,$3,'claim',$4,'test-request-hash','prepared',$5,'test')
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(bead_id)
        .bind(task_id)
        .bind(format!("test-claim-{}", Uuid::new_v4()))
        .bind(receipt_id)
        .fetch_one(&mut *early_transaction)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO company_bead_outbox_events(operation_id,sequence,kind) VALUES($1,0,'prepared')",
        )
        .bind(unsettled)
        .execute(&mut *early_transaction)
        .await
        .unwrap();
        early_transaction.commit().await.unwrap();

        let ordering: (bool, bool) = sqlx::query_as(
            r#"SELECT unsettled.created_at < settled.created_at,
                      unsettled.ledger_sequence > settled.ledger_sequence
               FROM company_bead_outbox_operations unsettled
               JOIN company_bead_outbox_operations settled ON settled.id=$2
               WHERE unsettled.id=$1"#,
        )
        .bind(unsettled)
        .bind(settled)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(
            ordering.0,
            "transaction time must demonstrate the inversion"
        );
        assert!(ordering.1, "ledger sequence must preserve INSERT order");
        assert_eq!(
            execution_admission(&pool, company_id, task_id).await,
            Err(TaskAdmissionRefusal::ExternalClaimUnsettled)
        );
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn applied_in_progress_claim_with_applied_event_admits(pool: sqlx::PgPool) {
        let (company_id, _, task_id) =
            seed_company_and_tasks(&pool, "admission-applied-claim").await;
        let bead_id = "hsm-applied-claim";
        link_task(&pool, company_id, task_id, bead_id).await;
        insert_claim_operation(
            &pool,
            company_id,
            task_id,
            bead_id,
            "applied",
            Some("applied"),
            Some("in_progress"),
            Some("applied"),
        )
        .await;

        assert_eq!(
            execution_admission(&pool, company_id, task_id).await,
            Ok(TaskAdmissionKind::Fresh)
        );
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn lost_success_with_reconciled_applied_event_admits(pool: sqlx::PgPool) {
        let (company_id, _, task_id) =
            seed_company_and_tasks(&pool, "admission-reconciled-claim").await;
        let bead_id = "hsm-reconciled-claim";
        link_task(&pool, company_id, task_id, bead_id).await;
        insert_claim_operation(
            &pool,
            company_id,
            task_id,
            bead_id,
            "applied",
            Some("lost_success"),
            Some("in_progress"),
            Some("reconciled_applied"),
        )
        .await;

        assert_eq!(
            execution_admission(&pool, company_id, task_id).await,
            Ok(TaskAdmissionKind::Fresh)
        );
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn every_linked_bead_must_have_a_settled_claim(pool: sqlx::PgPool) {
        let (company_id, _, task_id) =
            seed_company_and_tasks(&pool, "admission-every-linked-bead").await;
        link_task(&pool, company_id, task_id, "hsm-linked-a").await;
        link_task(&pool, company_id, task_id, "hsm-linked-b").await;
        insert_claim_operation(
            &pool,
            company_id,
            task_id,
            "hsm-linked-a",
            "applied",
            Some("applied"),
            Some("in_progress"),
            Some("applied"),
        )
        .await;
        assert_eq!(
            execution_admission(&pool, company_id, task_id).await,
            Err(TaskAdmissionRefusal::ExternalClaimUnsettled)
        );

        insert_claim_operation(
            &pool,
            company_id,
            task_id,
            "hsm-linked-b",
            "applied",
            Some("lost_success"),
            Some("in_progress"),
            Some("reconciled_applied"),
        )
        .await;
        assert_eq!(
            execution_admission(&pool, company_id, task_id).await,
            Ok(TaskAdmissionKind::Fresh)
        );
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn unlinked_task_execution_admission_is_unchanged(pool: sqlx::PgPool) {
        let (company_id, _, task_id) =
            seed_company_and_tasks(&pool, "admission-unlinked-unchanged").await;
        assert_eq!(
            execution_admission(&pool, company_id, task_id).await,
            Ok(TaskAdmissionKind::Fresh)
        );
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn effective_operator_hold_refuses_readiness_and_execution(pool: sqlx::PgPool) {
        let (company_id, _, task_id) =
            seed_company_and_tasks(&pool, "admission-operator-hold").await;
        record_operator_override(&pool, company_id, task_id, "hold", None).await;

        assert_eq!(
            readiness_admission(&pool, company_id, task_id).await,
            Err(TaskAdmissionRefusal::OperatorHeld)
        );
        assert_eq!(
            execution_admission(&pool, company_id, task_id).await,
            Err(TaskAdmissionRefusal::OperatorHeld)
        );
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn release_clears_only_the_hold_and_ordinary_readiness_still_applies(pool: sqlx::PgPool) {
        let (company_id, predecessor, task_id) =
            seed_company_and_tasks(&pool, "admission-operator-release").await;
        sqlx::query(
            "INSERT INTO task_dependencies(company_id,task_id,depends_on_task_id,created_by) VALUES($1,$2,$3,'test')",
        )
        .bind(company_id)
        .bind(task_id)
        .bind(predecessor)
        .execute(&pool)
        .await
        .unwrap();
        record_operator_override(&pool, company_id, task_id, "hold", None).await;
        assert_eq!(
            readiness_admission(&pool, company_id, task_id).await,
            Err(TaskAdmissionRefusal::OperatorHeld)
        );

        record_operator_override(&pool, company_id, task_id, "release", None).await;
        assert_eq!(
            readiness_admission(&pool, company_id, task_id).await,
            Err(TaskAdmissionRefusal::DependencyBlocked),
            "release clears the operator hold but never grants readiness"
        );
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn rollback_recomputes_the_hold_without_granting_admission(pool: sqlx::PgPool) {
        let (company_id, predecessor, task_id) =
            seed_company_and_tasks(&pool, "admission-operator-rollback").await;
        sqlx::query(
            "INSERT INTO task_dependencies(company_id,task_id,depends_on_task_id,created_by) VALUES($1,$2,$3,'test')",
        )
        .bind(company_id)
        .bind(task_id)
        .bind(predecessor)
        .execute(&pool)
        .await
        .unwrap();
        let hold_id = record_operator_override(&pool, company_id, task_id, "hold", None).await;
        record_operator_override(&pool, company_id, task_id, "rollback", Some(hold_id)).await;
        assert_eq!(
            readiness_admission(&pool, company_id, task_id).await,
            Err(TaskAdmissionRefusal::DependencyBlocked),
            "rolling back a hold only removes that hold"
        );

        let restored_task: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'restored hold','open',3) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        record_operator_override(&pool, company_id, restored_task, "hold", None).await;
        let release_id =
            record_operator_override(&pool, company_id, restored_task, "release", None).await;
        record_operator_override(
            &pool,
            company_id,
            restored_task,
            "rollback",
            Some(release_id),
        )
        .await;
        assert_eq!(
            execution_admission(&pool, company_id, restored_task).await,
            Err(TaskAdmissionRefusal::OperatorHeld),
            "rolling back a release restores the preceding hold"
        );
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn dependency_must_finish_before_admission(pool: sqlx::PgPool) {
        let (company_id, predecessor, successor) =
            seed_company_and_tasks(&pool, "flywheel-admission-dependency").await;
        sqlx::query(
            "INSERT INTO task_dependencies(company_id,task_id,depends_on_task_id,created_by) VALUES($1,$2,$3,'test')",
        )
        .bind(company_id)
        .bind(successor)
        .bind(predecessor)
        .execute(&pool)
        .await
        .unwrap();

        let mut blocked_tx = pool.begin().await.unwrap();
        let blocked =
            check_checkout_admission_tx(&mut blocked_tx, company_id, successor, "worker-a")
                .await
                .unwrap();
        assert_eq!(blocked, Err(TaskAdmissionRefusal::DependencyBlocked));
        blocked_tx.rollback().await.unwrap();

        sqlx::query("UPDATE tasks SET state='done' WHERE id=$1")
            .bind(predecessor)
            .execute(&pool)
            .await
            .unwrap();
        let mut ready_tx = pool.begin().await.unwrap();
        let ready = check_checkout_admission_tx(&mut ready_tx, company_id, successor, "worker-a")
            .await
            .unwrap();
        assert_eq!(ready, Ok(TaskAdmissionKind::Fresh));
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn human_gate_and_running_execution_refuse_admission(pool: sqlx::PgPool) {
        let (company_id, _, task_id) =
            seed_company_and_tasks(&pool, "flywheel-admission-human").await;
        sqlx::query("UPDATE tasks SET requires_human=true WHERE id=$1")
            .bind(task_id)
            .execute(&pool)
            .await
            .unwrap();
        let mut human_tx = pool.begin().await.unwrap();
        let human = check_checkout_admission_tx(&mut human_tx, company_id, task_id, "worker-a")
            .await
            .unwrap();
        assert_eq!(human, Err(TaskAdmissionRefusal::RequiresHuman));
        human_tx.rollback().await.unwrap();

        sqlx::query("UPDATE tasks SET requires_human=false WHERE id=$1")
            .bind(task_id)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO agent_runs(company_id,task_id,status,external_system) VALUES($1,$2,'running','test')",
        )
        .bind(company_id)
        .bind(task_id)
        .execute(&pool)
        .await
        .unwrap();
        let mut running_tx = pool.begin().await.unwrap();
        let running = check_checkout_admission_tx(&mut running_tx, company_id, task_id, "worker-a")
            .await
            .unwrap();
        assert_eq!(running, Err(TaskAdmissionRefusal::RunningExecution));
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn only_the_active_owner_can_renew(pool: sqlx::PgPool) {
        let (company_id, _, task_id) =
            seed_company_and_tasks(&pool, "flywheel-admission-renewal").await;
        sqlx::query(
            "UPDATE tasks SET state='in_progress',checked_out_by='worker-a',checked_out_until=now()+interval '10 minutes' WHERE id=$1",
        )
        .bind(task_id)
        .execute(&pool)
        .await
        .unwrap();

        let mut owner_tx = pool.begin().await.unwrap();
        let owner = check_checkout_admission_tx(&mut owner_tx, company_id, task_id, "WORKER-A")
            .await
            .unwrap();
        assert_eq!(owner, Ok(TaskAdmissionKind::Renewal));
        owner_tx.rollback().await.unwrap();

        let mut other_tx = pool.begin().await.unwrap();
        let other = check_checkout_admission_tx(&mut other_tx, company_id, task_id, "worker-b")
            .await
            .unwrap();
        assert_eq!(other, Err(TaskAdmissionRefusal::StateNotOpen));
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn tenant_mismatch_is_indistinguishable_from_missing_task(pool: sqlx::PgPool) {
        let (company_a, _, task_a) =
            seed_company_and_tasks(&pool, "flywheel-admission-tenant-a").await;
        let (company_b, _, _) = seed_company_and_tasks(&pool, "flywheel-admission-tenant-b").await;
        assert_ne!(company_a, company_b);
        let mut tx = pool.begin().await.unwrap();
        let result = check_checkout_admission_tx(&mut tx, company_b, task_a, "worker-a")
            .await
            .unwrap();
        assert_eq!(result, Err(TaskAdmissionRefusal::NotFound));
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn predecessor_completion_serializes_with_admission(pool: sqlx::PgPool) {
        let (company_id, predecessor, successor) =
            seed_company_and_tasks(&pool, "flywheel-admission-serialization").await;
        sqlx::query(
            "INSERT INTO task_dependencies(company_id,task_id,depends_on_task_id,created_by) VALUES($1,$2,$3,'test')",
        )
        .bind(company_id)
        .bind(successor)
        .bind(predecessor)
        .execute(&pool)
        .await
        .unwrap();

        let mut admission_tx = pool.begin().await.unwrap();
        let blocked =
            check_checkout_admission_tx(&mut admission_tx, company_id, successor, "worker-a")
                .await
                .unwrap();
        assert_eq!(blocked, Err(TaskAdmissionRefusal::DependencyBlocked));

        let update_pool = pool.clone();
        let completion = tokio::spawn(async move {
            sqlx::query("UPDATE tasks SET state='done' WHERE id=$1")
                .bind(predecessor)
                .execute(&update_pool)
                .await
        });
        tokio::time::sleep(std::time::Duration::from_millis(75)).await;
        assert!(
            !completion.is_finished(),
            "predecessor completion must wait for the admission observation lock"
        );
        admission_tx.rollback().await.unwrap();
        completion.await.unwrap().unwrap();

        let mut retry_tx = pool.begin().await.unwrap();
        let ready = check_checkout_admission_tx(&mut retry_tx, company_id, successor, "worker-a")
            .await
            .unwrap();
        assert_eq!(ready, Ok(TaskAdmissionKind::Fresh));
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn expired_checkout_does_not_block_a_fresh_owner(pool: sqlx::PgPool) {
        let (company_id, _, task_id) =
            seed_company_and_tasks(&pool, "flywheel-admission-expired").await;
        sqlx::query(
            "UPDATE tasks SET checked_out_by='stale-worker',checked_out_until=now()-interval '1 minute' WHERE id=$1",
        )
        .bind(task_id)
        .execute(&pool)
        .await
        .unwrap();
        let mut tx = pool.begin().await.unwrap();
        let result = check_checkout_admission_tx(&mut tx, company_id, task_id, "fresh-worker")
            .await
            .unwrap();
        assert_eq!(result, Ok(TaskAdmissionKind::Fresh));
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn concurrent_claims_serialize_to_one_owner(pool: sqlx::PgPool) {
        let (company_id, _, task_id) =
            seed_company_and_tasks(&pool, "flywheel-admission-claims").await;
        let mut first_tx = pool.begin().await.unwrap();
        let first = check_checkout_admission_tx(&mut first_tx, company_id, task_id, "worker-a")
            .await
            .unwrap();
        assert_eq!(first, Ok(TaskAdmissionKind::Fresh));

        let second_pool = pool.clone();
        let second = tokio::spawn(async move {
            let mut second_tx = second_pool.begin().await.unwrap();
            check_checkout_admission_tx(&mut second_tx, company_id, task_id, "worker-b")
                .await
                .unwrap()
        });
        tokio::time::sleep(std::time::Duration::from_millis(75)).await;
        assert!(
            !second.is_finished(),
            "second claim must wait on the task lock"
        );
        sqlx::query(
            "UPDATE tasks SET state='in_progress',checked_out_by='worker-a',checked_out_until=now()+interval '10 minutes' WHERE id=$1 AND company_id=$2",
        )
        .bind(task_id)
        .bind(company_id)
        .execute(&mut *first_tx)
        .await
        .unwrap();
        first_tx.commit().await.unwrap();
        assert_eq!(
            second.await.unwrap(),
            Err(TaskAdmissionRefusal::StateNotOpen)
        );
        let owner: Option<String> =
            sqlx::query_scalar("SELECT checked_out_by FROM tasks WHERE id=$1")
                .bind(task_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(owner.as_deref(), Some("worker-a"));
    }
}
