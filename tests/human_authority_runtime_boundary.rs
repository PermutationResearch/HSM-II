use sha2::{Digest, Sha256};
use sqlx::PgPool;
use uuid::Uuid;

#[sqlx::test(migrations = "./migrations")]
async fn runtime_role_cannot_write_human_grants_or_read_invitation_verifiers(pool: PgPool) {
    for table in [
        "company_human_memberships",
        "company_device_authorizations",
        "company_membership_invitations",
    ] {
        for privilege in ["INSERT", "UPDATE", "DELETE"] {
            let allowed: bool = sqlx::query_scalar(
                "SELECT has_table_privilege('hsm_company_runtime',$1::text,$2::text)",
            )
            .bind(table)
            .bind(privilege)
            .fetch_one(&pool)
            .await
            .expect("runtime role privilege");
            assert!(!allowed, "runtime role still has {privilege} on {table}");
        }
    }
    for privilege in ["UPDATE", "DELETE"] {
        let allowed: bool = sqlx::query_scalar(
            "SELECT has_table_privilege('hsm_company_runtime',
                     'company_access_requests',$1::text)",
        )
        .bind(privilege)
        .fetch_one(&pool)
        .await
        .expect("access request decision privilege");
        assert!(
            !allowed,
            "runtime role still has {privilege} on access requests"
        );
    }
    let verifier_readable: bool = sqlx::query_scalar(
        "SELECT has_column_privilege('hsm_company_runtime',
                 'company_membership_invitations','invite_code_hash','SELECT')",
    )
    .fetch_one(&pool)
    .await
    .expect("invitation verifier privilege");
    assert!(
        !verifier_readable,
        "runtime role can read invitation verifiers"
    );
    for (table, column) in [("human_identities", "status"), ("human_devices", "status")] {
        let allowed: bool = sqlx::query_scalar(
            "SELECT has_column_privilege('hsm_company_runtime',$1::text,$2::text,'UPDATE')",
        )
        .bind(table)
        .bind(column)
        .fetch_one(&pool)
        .await
        .expect("identity status privilege");
        assert!(!allowed, "runtime role can change {table}.{column}");
    }
    let unbound_role_setter: bool = sqlx::query_scalar(
        "SELECT has_function_privilege(
             'hsm_company_runtime',
             'public.company_agent_role_set(uuid,uuid,uuid,text)',
             'EXECUTE')",
    )
    .fetch_one(&pool)
    .await
    .expect("unbound role setter privilege");
    assert!(
        !unbound_role_setter,
        "runtime role can spoof a privileged actor ID"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn authenticated_role_setter_uses_owner_credential_under_runtime_role(pool: PgPool) {
    let company_id: Uuid =
        sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
            .bind(format!("role-boundary-{}", Uuid::new_v4()))
            .fetch_one(&pool)
            .await
            .expect("company");
    let owner_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role,status)
         VALUES($1,'owner','owner','active') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("owner");
    let worker_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role,status)
         VALUES($1,'worker','worker','active') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("worker");
    let owner_hash = "d".repeat(64);
    sqlx::query(
        "INSERT INTO company_principal_tokens(
             company_id,principal,token_hash,status,created_by,principal_kind,principal_id
         ) VALUES($1,'owner',$2,'active','owner','company_agent',$3)",
    )
    .bind(company_id)
    .bind(&owner_hash)
    .bind(owner_id)
    .execute(&pool)
    .await
    .expect("owner token");

    let mut tx = pool.begin().await.expect("transaction");
    sqlx::query("SET LOCAL ROLE hsm_company_runtime")
        .execute(&mut *tx)
        .await
        .expect("runtime role");
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut *tx)
        .await
        .expect("tenant context");
    let role: String =
        sqlx::query_scalar("SELECT company_agent_role_set_authenticated($1,$2,$3,'admin',$4)")
            .bind(company_id)
            .bind(owner_id)
            .bind(worker_id)
            .bind(&owner_hash)
            .fetch_one(&mut *tx)
            .await
            .expect("owner credential grants admin");
    tx.commit().await.expect("commit");
    assert_eq!(role, "admin");
    let actor: String = sqlx::query_scalar(
        "SELECT actor FROM company_agent_events
          WHERE company_id=$1 AND agent_id=$2 AND event_type='agent_changed.v2'",
    )
    .bind(company_id)
    .bind(worker_id)
    .fetch_one(&pool)
    .await
    .expect("role change event");
    assert_eq!(
        actor, "owner",
        "role change actor must match the credential"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn owner_device_adoption_writes_receipt_under_runtime_role(pool: PgPool) {
    let company_id: Uuid =
        sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
            .bind(format!("human-boundary-{}", Uuid::new_v4()))
            .fetch_one(&pool)
            .await
            .expect("company");
    let owner_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role,status)
         VALUES($1,'owner','owner','active') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("owner");
    let owner_hash = "a".repeat(64);
    sqlx::query(
        "INSERT INTO company_principal_tokens(
                 company_id,principal,token_hash,status,created_by,principal_kind,principal_id
             ) VALUES($1,'owner',$2,'active','owner','company_agent',$3)",
    )
    .bind(company_id)
    .bind(&owner_hash)
    .bind(owner_id)
    .execute(&pool)
    .await
    .expect("principal token");
    let human_id: Uuid = sqlx::query_scalar(
        "INSERT INTO human_identities(display_name) VALUES('Owner device test') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .expect("human");
    let device_id: Uuid = sqlx::query_scalar(
        "INSERT INTO human_devices(
             human_identity_id,display_name,public_key_base64,key_thumbprint
         ) VALUES($1,'Desktop','AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=',$2)
         RETURNING id",
    )
    .bind(human_id)
    .bind("c".repeat(64))
    .fetch_one(&pool)
    .await
    .expect("device");

    let mut tx = pool.begin().await.expect("transaction");
    sqlx::query("SET LOCAL ROLE hsm_company_runtime")
        .execute(&mut *tx)
        .await
        .expect("runtime role");
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut *tx)
        .await
        .expect("tenant context");
    let membership_id: Uuid = sqlx::query_scalar(
        "SELECT membership_id FROM company_human_owner_device_adopt($1,$2,$3,$4)",
    )
    .bind(company_id)
    .bind(human_id)
    .bind(device_id)
    .bind(&owner_hash)
    .fetch_one(&mut *tx)
    .await
    .expect("owner credential adopts device");
    tx.commit().await.expect("commit");
    let receipt_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM governance_events
          WHERE company_id=$1 AND action='human_owner_device_adopted'
            AND actor='owner'",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("receipt");
    assert_eq!(receipt_count, 1);
    let role: String = sqlx::query_scalar("SELECT role FROM company_human_memberships WHERE id=$1")
        .bind(membership_id)
        .fetch_one(&pool)
        .await
        .expect("membership");
    assert_eq!(role, "owner");
}

#[sqlx::test(migrations = "./migrations")]
async fn invitation_cannot_replace_an_owner_membership_and_receipts_refusal(pool: PgPool) {
    let company_id: Uuid =
        sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
            .bind(format!("human-invite-boundary-{}", Uuid::new_v4()))
            .fetch_one(&pool)
            .await
            .expect("company");
    let owner_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role,status)
         VALUES($1,'owner','owner','active') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("owner agent");
    let human_id: Uuid = sqlx::query_scalar(
        "INSERT INTO human_identities(display_name) VALUES('Invited owner') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .expect("human");
    let membership_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_human_memberships(
             company_id,human_identity_id,role,approved_by_principal_kind,approved_by_principal_id
         ) VALUES($1,$2,'owner','company_agent',$3) RETURNING id",
    )
    .bind(company_id)
    .bind(human_id)
    .bind(owner_id)
    .fetch_one(&pool)
    .await
    .expect("owner membership");
    let device_id: Uuid = sqlx::query_scalar(
        "INSERT INTO human_devices(
             human_identity_id,display_name,public_key_base64,key_thumbprint
         ) VALUES($1,'Desktop','AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=',$2)
         RETURNING id",
    )
    .bind(human_id)
    .bind(format!("{:x}", Sha256::digest(Uuid::new_v4().as_bytes())))
    .fetch_one(&pool)
    .await
    .expect("device");
    let code = format!("hsmi_owner_invitation_{}", Uuid::new_v4());
    let code_hash = format!("{:x}", Sha256::digest(code.as_bytes()));
    sqlx::query(
        "INSERT INTO company_membership_invitations(
             company_id,invite_code_hash,target_human_identity_id,proposed_role,
             created_by_principal_kind,created_by_principal_id,expires_at
         ) VALUES($1,$2,$3,'admin','company_agent',$4,clock_timestamp()+interval '1 day')",
    )
    .bind(company_id)
    .bind(code_hash)
    .bind(human_id)
    .bind(owner_id)
    .execute(&pool)
    .await
    .expect("invitation");

    let mut tx = pool.begin().await.expect("transaction");
    sqlx::query("SET LOCAL ROLE hsm_company_runtime")
        .execute(&mut *tx)
        .await
        .expect("runtime role");
    let accepted: bool =
        sqlx::query_scalar("SELECT accepted FROM company_human_invitation_accept($1,$2,$3)")
            .bind(&code)
            .bind(human_id)
            .bind(device_id)
            .fetch_one(&mut *tx)
            .await
            .expect("owner invitation refusal");
    assert!(!accepted, "invitation must not replace an owner membership");
    tx.commit().await.expect("commit refusal receipt");

    let role: String = sqlx::query_scalar("SELECT role FROM company_human_memberships WHERE id=$1")
        .bind(membership_id)
        .fetch_one(&pool)
        .await
        .expect("membership");
    assert_eq!(role, "owner");
    let receipt_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM governance_events
          WHERE company_id=$1 AND action='human_membership_invitation_refused'
            AND payload->>'reason_code'='member_reserved_owner_required'",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("refusal receipt");
    assert_eq!(receipt_count, 1);
}

#[sqlx::test(migrations = "./migrations")]
async fn invitation_create_holds_grantor_credential_until_commit(pool: PgPool) {
    let company_id: Uuid =
        sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
            .bind(format!("human-lock-{}", Uuid::new_v4()))
            .fetch_one(&pool)
            .await
            .expect("company");
    let owner_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role,status)
         VALUES($1,'owner','owner','active') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("owner");
    let owner_hash = "e".repeat(64);
    let token_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_principal_tokens(
             company_id,principal,token_hash,status,created_by,principal_kind,principal_id
         ) VALUES($1,'owner',$2,'active','owner','company_agent',$3) RETURNING id",
    )
    .bind(company_id)
    .bind(&owner_hash)
    .bind(owner_id)
    .fetch_one(&pool)
    .await
    .expect("owner credential");

    let mut grant_tx = pool.begin().await.expect("grant transaction");
    sqlx::query("SET LOCAL ROLE hsm_company_runtime")
        .execute(&mut *grant_tx)
        .await
        .expect("runtime role");
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut *grant_tx)
        .await
        .expect("tenant context");
    sqlx::query_scalar::<_, Uuid>(
        "SELECT company_human_invitation_create($1,$2,NULL,$3,'member',1,$4)",
    )
    .bind(company_id)
    .bind("f".repeat(64))
    .bind("lock-test@example.test")
    .bind(&owner_hash)
    .fetch_one(&mut *grant_tx)
    .await
    .expect("invitation created");

    let mut revoke_tx = pool.begin().await.expect("revoke transaction");
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut *revoke_tx)
        .await
        .expect("revoke tenant context");
    sqlx::query("SET LOCAL lock_timeout = '200ms'")
        .execute(&mut *revoke_tx)
        .await
        .expect("lock timeout");
    let err = sqlx::query("UPDATE company_principal_tokens SET status='revoked' WHERE id=$1")
        .bind(token_id)
        .execute(&mut *revoke_tx)
        .await
        .expect_err("credential revocation must wait for the grant transaction");
    assert_eq!(
        err.as_database_error().and_then(|db| db.code()).as_deref(),
        Some("55P03"),
        "credential revocation should hit the row lock: {err}"
    );
    revoke_tx
        .rollback()
        .await
        .expect("rollback timed out revocation");
    grant_tx.rollback().await.expect("rollback test invitation");
}

#[sqlx::test(migrations = "./migrations")]
async fn invitation_race_cannot_demote_a_new_owner_and_receipts_refusal(pool: PgPool) {
    use std::time::Duration;

    let company_id: Uuid =
        sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
            .bind(format!("human-invite-race-{}", Uuid::new_v4()))
            .fetch_one(&pool)
            .await
            .expect("company");
    let owner_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role,status)
         VALUES($1,'owner','owner','active') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("owner agent");
    let human_id: Uuid = sqlx::query_scalar(
        "INSERT INTO human_identities(display_name) VALUES('Race target') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .expect("human");
    let membership_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_human_memberships(
             company_id,human_identity_id,role,approved_by_principal_kind,approved_by_principal_id
         ) VALUES($1,$2,'member','company_agent',$3) RETURNING id",
    )
    .bind(company_id)
    .bind(human_id)
    .bind(owner_id)
    .fetch_one(&pool)
    .await
    .expect("member membership");
    let device_id: Uuid = sqlx::query_scalar(
        "INSERT INTO human_devices(
             human_identity_id,display_name,public_key_base64,key_thumbprint
         ) VALUES($1,'Desktop','AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=',$2)
         RETURNING id",
    )
    .bind(human_id)
    .bind(format!("{:x}", Sha256::digest(Uuid::new_v4().as_bytes())))
    .fetch_one(&pool)
    .await
    .expect("device");
    let code = format!("hsmi_race_{}", Uuid::new_v4());
    let code_hash = format!("{:x}", Sha256::digest(code.as_bytes()));
    sqlx::query(
        "INSERT INTO company_membership_invitations(
             company_id,invite_code_hash,target_human_identity_id,proposed_role,
             created_by_principal_kind,created_by_principal_id,expires_at
         ) VALUES($1,$2,$3,'member','company_agent',$4,clock_timestamp()+interval '1 day')",
    )
    .bind(company_id)
    .bind(code_hash)
    .bind(human_id)
    .bind(owner_id)
    .execute(&pool)
    .await
    .expect("invitation");

    let mut promotion_tx = pool.begin().await.expect("promotion transaction");
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut *promotion_tx)
        .await
        .expect("promotion tenant context");
    let promotion_pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *promotion_tx)
        .await
        .expect("promotion backend");
    sqlx::query(
        "UPDATE company_human_memberships
         SET role='owner',authorization_version=authorization_version+1 WHERE id=$1",
    )
    .bind(membership_id)
    .execute(&mut *promotion_tx)
    .await
    .expect("promote membership while holding its row lock");

    let mut accept_tx = pool.begin().await.expect("accept transaction");
    sqlx::query("SET LOCAL ROLE hsm_company_runtime")
        .execute(&mut *accept_tx)
        .await
        .expect("runtime role");
    let accept_pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *accept_tx)
        .await
        .expect("accept backend");
    let mut acceptance = tokio::spawn(async move {
        let result: Result<bool, sqlx::Error> =
            sqlx::query_scalar("SELECT accepted FROM company_human_invitation_accept($1,$2,$3)")
                .bind(code)
                .bind(human_id)
                .bind(device_id)
                .fetch_one(&mut *accept_tx)
                .await;
        if result.is_ok() {
            accept_tx.commit().await.expect("commit acceptance receipt");
        } else {
            accept_tx
                .rollback()
                .await
                .expect("rollback failed acceptance");
        }
        result
    });

    let mut blocked_by_promotion = false;
    for _ in 0..100 {
        let blocking_pids: Vec<i32> = sqlx::query_scalar("SELECT pg_blocking_pids($1)")
            .bind(accept_pid)
            .fetch_one(&pool)
            .await
            .expect("blocking backend inspection");
        if blocking_pids.contains(&promotion_pid) {
            blocked_by_promotion = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    promotion_tx.commit().await.expect("commit owner promotion");
    let accepted = match tokio::time::timeout(Duration::from_secs(5), &mut acceptance).await {
        Ok(joined) => joined
            .expect("acceptance task")
            .expect("invitation decision"),
        Err(_) => {
            acceptance.abort();
            let _ = acceptance.await;
            panic!("invitation acceptance did not finish after promotion committed");
        }
    };
    assert!(
        blocked_by_promotion,
        "acceptance never reached the membership row lock"
    );
    assert!(
        !accepted,
        "invitation cannot demote a concurrently promoted owner"
    );
    let role: String = sqlx::query_scalar("SELECT role FROM company_human_memberships WHERE id=$1")
        .bind(membership_id)
        .fetch_one(&pool)
        .await
        .expect("membership role");
    assert_eq!(role, "owner");
    let receipt_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM governance_events
          WHERE company_id=$1 AND action='human_membership_invitation_refused'
            AND payload->>'reason_code'='member_reserved_owner_required'",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("refusal receipt");
    assert_eq!(receipt_count, 1);
}
