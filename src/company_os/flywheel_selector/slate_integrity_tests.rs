use super::SELECTOR_VERSION;
use chrono::Utc;
use sqlx::PgPool;
use tokio::sync::oneshot;
use uuid::Uuid;

async fn selection_fixture(pool: &PgPool, slug: &str) -> (Uuid, Uuid, Uuid, Uuid) {
    let company_id: Uuid =
        sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$2) RETURNING id")
            .bind(slug)
            .bind(slug)
            .fetch_one(pool)
            .await
            .unwrap();
    let selected_task_id: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'Selected','open',1) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .unwrap();
    let other_task_id: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'Other','open',2) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .unwrap();
    let receipt_id: Uuid = sqlx::query_scalar(
        "INSERT INTO governance_events(company_id,actor,action,subject_type,subject_id,payload,severity,origin) VALUES($1,'test','authored_flywheel_selection_recorded','task',$2,'{}','info','system') RETURNING id",
    )
    .bind(company_id)
    .bind(selected_task_id.to_string())
    .fetch_one(pool)
    .await
    .unwrap();
    let decision_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_flywheel_selection_decisions(
               company_id,task_id,idempotency_key,selector_version,score,score_components,
               required_skills,matched_skills,capability_fit,recommendation,created_by,receipt_id)
           VALUES($1,$2,$3,$4,1,'[]','[]','[]','not_required','{}','test',$5)
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(selected_task_id)
    .bind(format!("{slug}-decision"))
    .bind(SELECTOR_VERSION)
    .bind(receipt_id)
    .fetch_one(pool)
    .await
    .unwrap();
    (company_id, selected_task_id, other_task_id, decision_id)
}

#[sqlx::test(migrations = "./migrations")]
async fn concurrent_candidate_cannot_extend_a_sealed_slate(pool: PgPool) {
    let (company_id, selected_task_id, other_task_id, decision_id) =
        selection_fixture(&pool, "flywheel-slate-seal-race").await;
    let slate_id = Uuid::new_v4();
    let evaluated_at = Utc::now();
    let mut sealing_tx = pool.begin().await.unwrap();
    sqlx::query(
        r#"INSERT INTO company_flywheel_selection_slate_candidates(
               company_id,slate_id,task_id,rank,selected,score,score_components,
               score_components_digest,required_skills,matched_skills,capability_fit,
               evidence_status,selector_version,evaluated_at)
           VALUES($1,$2,$3,1,true,1,'[]',$4,'[]','[]','not_required','not_linked',$5,$6)"#,
    )
    .bind(company_id)
    .bind(slate_id)
    .bind(selected_task_id)
    .bind("0".repeat(64))
    .bind(SELECTOR_VERSION)
    .bind(evaluated_at)
    .execute(&mut *sealing_tx)
    .await
    .unwrap();

    let late_pool = pool.clone();
    let (started_tx, started_rx) = oneshot::channel();
    let (result_tx, mut result_rx) = oneshot::channel();
    let (release_tx, release_rx) = oneshot::channel();
    let late_insert = tokio::spawn(async move {
        let mut tx = late_pool.begin().await.unwrap();
        let backend_pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
            .fetch_one(&mut *tx)
            .await
            .unwrap();
        started_tx.send(backend_pid).unwrap();
        let result = sqlx::query(
            r#"INSERT INTO company_flywheel_selection_slate_candidates(
                   company_id,slate_id,task_id,rank,selected,score,score_components,
                   score_components_digest,required_skills,matched_skills,capability_fit,
                   evidence_status,selector_version,evaluated_at)
               VALUES($1,$2,$3,2,false,0,'[]',$4,'[]','[]','not_required','not_linked',$5,$6)"#,
        )
        .bind(company_id)
        .bind(slate_id)
        .bind(other_task_id)
        .bind("0".repeat(64))
        .bind(SELECTOR_VERSION)
        .bind(evaluated_at)
        .execute(&mut *tx)
        .await;
        let succeeded = result.is_ok();
        result_tx.send(succeeded).unwrap();
        let _ = release_rx.await;
        if succeeded {
            tx.commit().await.unwrap();
        } else {
            tx.rollback().await.unwrap();
        }
    });
    let backend_pid = started_rx.await.unwrap();

    let mut early_result = None;
    let mut blocked_on_advisory_lock = false;
    for _ in 0..200 {
        match result_rx.try_recv() {
            Ok(result) => {
                early_result = Some(result);
                break;
            }
            Err(oneshot::error::TryRecvError::Closed) => panic!("late insert task exited"),
            Err(oneshot::error::TryRecvError::Empty) => {}
        }
        blocked_on_advisory_lock = sqlx::query_scalar::<_, bool>(
            "SELECT wait_event_type='Lock' AND wait_event='advisory' FROM pg_stat_activity WHERE pid=$1",
        )
        .bind(backend_pid)
        .fetch_optional(&pool)
        .await
        .unwrap()
        .unwrap_or(false);
        if blocked_on_advisory_lock {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }

    sqlx::query(
        r#"INSERT INTO company_flywheel_selection_slates(
               id,company_id,decision_id,selected_task_id,selected_rank,selector_version,
               evaluated_at,eligible_candidate_count,returned_candidate_count)
           VALUES($1,$2,$3,$4,1,$5,$6,1,1)"#,
    )
    .bind(slate_id)
    .bind(company_id)
    .bind(decision_id)
    .bind(selected_task_id)
    .bind(SELECTOR_VERSION)
    .bind(evaluated_at)
    .execute(&mut *sealing_tx)
    .await
    .unwrap();
    sealing_tx.commit().await.unwrap();

    let insert_succeeded = match early_result {
        Some(result) => result,
        None => result_rx.await.unwrap(),
    };
    release_tx.send(()).unwrap();
    late_insert.await.unwrap();
    let candidate_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_flywheel_selection_slate_candidates WHERE company_id=$1 AND slate_id=$2",
    )
    .bind(company_id)
    .bind(slate_id)
    .fetch_one(&pool)
    .await
    .unwrap();

    assert!(
        blocked_on_advisory_lock,
        "a candidate insert racing the seal must share its transaction lock"
    );
    assert!(!insert_succeeded, "the late candidate insert must fail");
    assert_eq!(candidate_count, 1, "the sealed slate cannot be extended");
}

#[sqlx::test(migrations = "./migrations")]
async fn slate_header_rejects_a_decision_for_a_different_task(pool: PgPool) {
    let (company_id, decision_task_id, other_task_id, decision_id) =
        selection_fixture(&pool, "flywheel-slate-decision-task").await;
    let slate_id = Uuid::new_v4();
    let evaluated_at = Utc::now();
    let mut tx = pool.begin().await.unwrap();
    sqlx::query(
        r#"INSERT INTO company_flywheel_selection_slate_candidates(
               company_id,slate_id,task_id,rank,selected,score,score_components,
               score_components_digest,required_skills,matched_skills,capability_fit,
               evidence_status,selector_version,evaluated_at)
           VALUES($1,$2,$3,1,true,1,'[]',$4,'[]','[]','not_required','not_linked',$5,$6)"#,
    )
    .bind(company_id)
    .bind(slate_id)
    .bind(other_task_id)
    .bind("0".repeat(64))
    .bind(SELECTOR_VERSION)
    .bind(evaluated_at)
    .execute(&mut *tx)
    .await
    .unwrap();
    let mismatched_header = sqlx::query(
        r#"INSERT INTO company_flywheel_selection_slates(
               id,company_id,decision_id,selected_task_id,selected_rank,selector_version,
               evaluated_at,eligible_candidate_count,returned_candidate_count)
           VALUES($1,$2,$3,$4,1,$5,$6,1,1)"#,
    )
    .bind(slate_id)
    .bind(company_id)
    .bind(decision_id)
    .bind(other_task_id)
    .bind(SELECTOR_VERSION)
    .bind(evaluated_at)
    .execute(&mut *tx)
    .await;
    assert!(
        mismatched_header.is_err(),
        "decision task {decision_task_id} cannot bind slate task {other_task_id}"
    );
    tx.rollback().await.unwrap();
}
