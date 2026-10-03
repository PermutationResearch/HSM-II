//! Prepared tool effects whose request died before settlement.
//!
//! `governed_effect::prepare_catalog_effect` commits a `running` execution
//! with `governed_effect.state='prepared'`, the effect then runs outside any
//! transaction, and a later transaction settles it. If the process stops, or
//! the request future is dropped in between (a client disconnect drops an axum
//! handler mid-await), nothing settles the row. It is not resumable (no resume
//! lease) and not reconcilable (reconciliation accepts only
//! `error`/`reconcile_required`), so it reads as running forever.
//!
//! This classifies such rows once they are older than any live execution can
//! be. It never claims an outcome: a mutation becomes `reconcile_required`,
//! exactly what a failed mutation records, and a read becomes `failed`.

use serde_json::json;
use sqlx::types::Json as SqlxJson;
use uuid::Uuid;

/// Age after which a prepared, unsettled execution is classified. Every
/// execution runs inside an HTTP request or a governed worker turn, and worker
/// turns are bounded at 3600 s, so two hours is past anything still live.
pub(crate) const INTERRUPTED_EFFECT_STALE_SECONDS: i64 = 2 * 3_600;

pub(crate) async fn reconcile_interrupted_prepared_effects(
    pool: &sqlx::PgPool,
    stale_seconds: i64,
    limit: i64,
) -> Result<u64, sqlx::Error> {
    if stale_seconds < 3_600 || !(1..=200).contains(&limit) {
        return Err(sqlx::Error::Protocol(
            "interrupted-effect reconciliation bounds are invalid (stale_seconds >= 3600, limit 1..=200)"
                .into(),
        ));
    }
    #[derive(sqlx::FromRow)]
    struct Candidate {
        id: Uuid,
        company_id: Uuid,
        tool_key: String,
        effect_class: Option<String>,
    }
    let candidates = sqlx::query_as::<_, Candidate>(
        r#"SELECT id,company_id,tool_key,flow#>>'{governed_effect,effect_class}' AS effect_class
             FROM company_tool_executions
            WHERE status='running'
              AND flow#>>'{governed_effect,state}'='prepared'
              AND resume_lease_expires_at IS NULL
              AND updated_at + make_interval(secs => $1::double precision) < now()
            ORDER BY updated_at ASC,id ASC
            LIMIT $2"#,
    )
    .bind(stale_seconds)
    .bind(limit)
    .fetch_all(pool)
    .await?;

    let mut reconciled = 0_u64;
    for candidate in candidates {
        // An unknown effect class is treated as a mutation: only a known read
        // may be called failed without checking the world.
        let settlement_state = super::governed_effect::settlement_state(
            candidate
                .effect_class
                .as_deref()
                .unwrap_or("unclassified_mutation"),
            false,
        );
        let mut tx =
            company_os_core::database::begin_tenant_transaction(pool, candidate.company_id).await?;
        // Re-check every condition in the write itself, so an execution that
        // settled or took a resume lease after the scan keeps its state.
        let updated = sqlx::query(
            r#"UPDATE company_tool_executions
                  SET status='error',
                      error='execution was interrupted before it settled; its outcome is unknown',
                      flow=jsonb_set(flow,'{governed_effect,state}',to_jsonb($3::text),true),
                      updated_at=now()
                WHERE company_id=$1 AND id=$2
                  AND status='running'
                  AND flow#>>'{governed_effect,state}'='prepared'
                  AND resume_lease_expires_at IS NULL
                  AND updated_at + make_interval(secs => $4::double precision) < now()"#,
        )
        .bind(candidate.company_id)
        .bind(candidate.id)
        .bind(settlement_state)
        .bind(stale_seconds)
        .execute(&mut *tx)
        .await?
        .rows_affected();
        if updated != 1 {
            tx.commit().await?;
            continue;
        }
        sqlx::query(
            r#"INSERT INTO governance_events
               (company_id,actor,action,subject_type,subject_id,payload,severity,origin)
               VALUES($1,'liveness_reconciler','interrupted_effect_reconciled','tool_execution',$2,$3,'warning','system')"#,
        )
        .bind(candidate.company_id)
        .bind(candidate.id.to_string())
        .bind(SqlxJson(json!({
            "tool_key": candidate.tool_key,
            "effect_class": candidate.effect_class,
            "settlement_state": settlement_state,
            "reason": "prepared_effect_never_settled",
            "stale_seconds": stale_seconds,
            "outcome_inferred": false,
        })))
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        reconciled += 1;
    }
    Ok(reconciled)
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn seed_execution(
        pool: &sqlx::PgPool,
        company_id: Uuid,
        key: &str,
        effect_class: &str,
        age_seconds: i64,
        resuming: bool,
    ) -> Uuid {
        sqlx::query_scalar(
            r#"INSERT INTO company_tool_executions
                   (company_id,tool_key,status,args,flow,idempotency_key,resume_lease_expires_at,updated_at)
               VALUES ($1,'probe.effect','running','{}'::jsonb,$2,$3,
                       CASE WHEN $4 THEN now()+interval '1 hour' END,
                       now()-make_interval(secs => $5::double precision))
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(SqlxJson(json!({
            "governed_effect": {"state": "prepared", "effect_class": effect_class}
        })))
        .bind(key)
        .bind(resuming)
        .bind(age_seconds)
        .fetch_one(pool)
        .await
        .expect("seed execution")
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn unsettled_prepared_effects_are_classified_never_resolved(pool: sqlx::PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies (slug, display_name) VALUES ('interrupted-effects', 'Interrupted effects') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO company_tool_catalog (company_id,tool_key,display_name,schema,meta)
             VALUES ($1,'probe.effect','Probe effect','{}'::jsonb,'{}'::jsonb)",
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .unwrap();
        let stale = 3 * 3_600;
        let mutation =
            seed_execution(&pool, company_id, "m", "external_mutation", stale, false).await;
        let read = seed_execution(&pool, company_id, "r", "read_only", stale, false).await;
        let live = seed_execution(&pool, company_id, "l", "external_mutation", 60, false).await;
        let resuming =
            seed_execution(&pool, company_id, "s", "external_mutation", stale, true).await;

        let reconciled =
            reconcile_interrupted_prepared_effects(&pool, INTERRUPTED_EFFECT_STALE_SECONDS, 20)
                .await
                .expect("reconcile interrupted effects");
        assert_eq!(reconciled, 2);

        let state = |id: Uuid| {
            let pool = pool.clone();
            async move {
                sqlx::query_as::<_, (String, Option<String>)>(
                    "SELECT status, flow#>>'{governed_effect,state}' FROM company_tool_executions WHERE id=$1",
                )
                .bind(id)
                .fetch_one(&pool)
                .await
                .unwrap()
            }
        };
        assert_eq!(
            state(mutation).await,
            ("error".into(), Some("reconcile_required".into())),
            "an interrupted mutation's outcome is unknown, so it awaits reconciliation"
        );
        assert_eq!(
            state(read).await,
            ("error".into(), Some("failed".into())),
            "an interrupted read changed nothing"
        );
        assert_eq!(
            state(live).await,
            ("running".into(), Some("prepared".into()))
        );
        assert_eq!(
            state(resuming).await,
            ("running".into(), Some("prepared".into())),
            "a resume lease owns its execution"
        );
        let receipts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events
              WHERE company_id=$1 AND action='interrupted_effect_reconciled'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(receipts, 2);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_window_shorter_than_a_worker_turn_is_refused(pool: sqlx::PgPool) {
        assert!(
            reconcile_interrupted_prepared_effects(&pool, 600, 20)
                .await
                .is_err()
        );
        assert!(
            reconcile_interrupted_prepared_effects(&pool, 7_200, 0)
                .await
                .is_err()
        );
    }
}
