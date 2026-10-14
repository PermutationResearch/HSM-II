use super::*;

const KEY: &str = "approval:v1:0000000000000000000000000000000000000000000000000000000000000002";

async fn approved_call(pool: &PgPool, owner_reserved: bool) -> (Uuid, Uuid, Uuid, Uuid) {
    let company_id: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) VALUES('approval-authority','Approval authority') RETURNING id",
    )
    .fetch_one(pool)
    .await
    .expect("seed company");
    sqlx::query(
        "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'reviewer','owner','active')",
    )
    .bind(company_id)
    .execute(pool)
    .await
    .expect("seed human reviewer");
    let run_id = Uuid::new_v4();
    let pending = admit_tool_call(
        pool,
        company_id,
        run_id,
        None,
        KEY,
        "calculator",
        "send report",
    )
    .await
    .expect("request approval");
    let ToolCallApproval::Pending {
        approval_request_id,
    } = pending
    else {
        panic!("the first call must require approval: {pending:?}");
    };
    if owner_reserved {
        sqlx::query(
            "UPDATE company_approval_requests SET request_payload=request_payload||'{\"required_authority\":\"owner\"}' WHERE company_id=$1 AND id=$2",
        )
        .bind(company_id)
        .bind(approval_request_id)
        .execute(pool)
        .await
        .expect("reserve this action to an owner");
    }
    let human = seed_test_human_decision_authority(
        pool,
        company_id,
        "reviewer",
        if owner_reserved { "owner" } else { "member" },
    )
    .await;
    let mut tx = pool.begin().await.expect("begin decision");
    decide_tool_call_approval_tx(
        &mut tx,
        company_id,
        KEY,
        "reviewer",
        "approve",
        None,
        &human.governance,
    )
    .await
    .expect("the human authorizes the exact action");
    tx.commit().await.expect("commit decision");
    (company_id, run_id, approval_request_id, human.membership_id)
}

async fn assert_fresh_approval_required(
    pool: &PgPool,
    company_id: Uuid,
    run_id: Uuid,
    stale_request_id: Uuid,
    reason_code: &str,
) {
    let result = admit_tool_call(
        pool,
        company_id,
        run_id,
        None,
        KEY,
        "calculator",
        "send report",
    )
    .await
    .expect("revalidate approval at execution");
    let ToolCallApproval::Pending {
        approval_request_id,
    } = result
    else {
        panic!("changed decider authority must require fresh approval: {result:?}");
    };
    assert_ne!(
        approval_request_id, stale_request_id,
        "the old grant is not reused"
    );
    let (status, consumed_receipt): (String, Option<Uuid>) = sqlx::query_as(
        "SELECT status,consumed_receipt_id FROM company_approval_requests WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(stale_request_id)
    .fetch_one(pool)
    .await
    .expect("inspect old grant");
    assert_eq!(
        status, "expired",
        "invalid authority must lapse the old grant"
    );
    assert_eq!(
        consumed_receipt, None,
        "the invalid grant authorizes no effect"
    );
    let receipt: Value = sqlx::query_scalar::<_, SqlxJson<Value>>(
        "SELECT payload FROM governance_events WHERE company_id=$1 AND action='tool_call_approval_grant_refused' AND subject_id=$2",
    )
    .bind(company_id)
    .bind(stale_request_id.to_string())
    .fetch_one(pool)
    .await
    .expect("authority refusal is durable")
    .0;
    assert_eq!(receipt["reason_code"], reason_code);
    assert_eq!(receipt["approval_key"], KEY);
    assert_eq!(receipt["decided_by"], "reviewer");
    let (old_payload, new_payload): (SqlxJson<Value>, SqlxJson<Value>) = sqlx::query_as(
        "SELECT old.request_payload,new.request_payload FROM company_approval_requests old JOIN company_approval_requests new ON new.company_id=old.company_id WHERE old.company_id=$1 AND old.id=$2 AND new.id=$3",
    )
    .bind(company_id)
    .bind(stale_request_id)
    .bind(approval_request_id)
    .fetch_one(pool)
    .await
    .expect("inspect the replacement approval");
    assert_eq!(
        new_payload.0.get("required_authority"),
        old_payload.0.get("required_authority"),
        "refreshing approval must not weaken its decision authority"
    );
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn owner_reserved_grant_requires_current_owner_authority(pool: PgPool) {
    let (company_id, run_id, request_id, membership_id) = approved_call(&pool, true).await;
    sqlx::query("UPDATE company_human_memberships SET role='member' WHERE company_id=$1 AND id=$2")
        .bind(company_id)
        .bind(membership_id)
        .execute(&pool)
        .await
        .expect("revoke owner standing after the approval");
    assert_fresh_approval_required(
        &pool,
        company_id,
        run_id,
        request_id,
        super::super::agent_oversight::REASON_OWNER_REQUIRED,
    )
    .await;
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn human_grant_is_invalid_when_membership_is_revoked(pool: PgPool) {
    let (company_id, run_id, request_id, membership_id) = approved_call(&pool, false).await;
    sqlx::query(
        "UPDATE company_human_memberships SET status='revoked',revoked_at=clock_timestamp() WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(membership_id)
    .execute(&pool)
    .await
    .expect("revoke the human membership after the approval");
    assert_fresh_approval_required(
        &pool,
        company_id,
        run_id,
        request_id,
        "approval_human_membership_required",
    )
    .await;
}
