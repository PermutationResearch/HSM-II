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

async fn seed_exchange_authorization(pool: &PgPool) -> (Uuid, Uuid, Uuid) {
    let company_id: Uuid =
        sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
            .bind(format!("human-exchange-{}", Uuid::new_v4()))
            .fetch_one(pool)
            .await
            .expect("exchange company");
    let owner_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role,status)
         VALUES($1,'exchange-owner','owner','active') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .expect("exchange owner");
    let human_id: Uuid = sqlx::query_scalar(
        "INSERT INTO human_identities(display_name) VALUES('Exchange test') RETURNING id",
    )
    .fetch_one(pool)
    .await
    .expect("exchange human");
    let device_id: Uuid = sqlx::query_scalar(
        "INSERT INTO human_devices(
             human_identity_id,display_name,public_key_base64,key_thumbprint
         ) VALUES($1,'Desktop','AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=',$2)
         RETURNING id",
    )
    .bind(human_id)
    .bind(format!("{:x}", Sha256::digest(Uuid::new_v4().as_bytes())))
    .fetch_one(pool)
    .await
    .expect("exchange device");
    let membership_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_human_memberships(
             company_id,human_identity_id,role,approved_by_principal_kind,approved_by_principal_id
         ) VALUES($1,$2,'member','company_agent',$3) RETURNING id",
    )
    .bind(company_id)
    .bind(human_id)
    .bind(owner_id)
    .fetch_one(pool)
    .await
    .expect("exchange membership");
    let authorization_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_device_authorizations(
             company_id,membership_id,device_id,approved_by_principal_kind,
             approved_by_principal_id,approval_source
         ) VALUES($1,$2,$3,'company_agent',$4,'owner_approval') RETURNING id",
    )
    .bind(company_id)
    .bind(membership_id)
    .bind(device_id)
    .bind(owner_id)
    .fetch_one(pool)
    .await
    .expect("exchange device authorization");
    (company_id, device_id, authorization_id)
}

#[sqlx::test(migrations = "./migrations")]
async fn only_the_isolated_exchange_role_can_execute_human_token_issuer(pool: PgPool) {
    let role_exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM pg_roles WHERE rolname='hsm_company_human_exchange')",
    )
    .fetch_one(&pool)
    .await
    .expect("exchange role catalog");
    assert!(
        role_exists,
        "cluster bootstrap must provision the exchange role"
    );

    for (role, expected) in [
        ("hsm_company_runtime", false),
        ("hsm_company_executor", false),
        ("hsm_company_reconciler", false),
        ("hsm_company_readonly", false),
        ("hsm_company_human_exchange", true),
    ] {
        let can_issue: bool = sqlx::query_scalar(
            "SELECT has_function_privilege(
                 $1::text,
                 'public.company_human_principal_token_issue(uuid,uuid,text,bigint)',
                 'EXECUTE')",
        )
        .bind(role)
        .fetch_one(&pool)
        .await
        .expect("human issuer privilege");
        assert_eq!(
            can_issue, expected,
            "unexpected human issuer grant for {role}"
        );
    }
    let public_can_issue: bool = sqlx::query_scalar(
        "SELECT EXISTS(
             SELECT 1 FROM pg_proc p,
                  LATERAL aclexplode(coalesce(p.proacl,acldefault('f',p.proowner))) acl
              WHERE p.oid = 'public.company_human_principal_token_issue(uuid,uuid,text,bigint)'::regprocedure
                AND acl.grantee=0 AND acl.privilege_type='EXECUTE')",
    )
    .fetch_one(&pool)
    .await
    .expect("PUBLIC issuer privilege");
    assert!(
        !public_can_issue,
        "PUBLIC must not execute the human issuer"
    );

    for table in [
        "company_principal_tokens",
        "company_human_memberships",
        "company_device_authorizations",
    ] {
        let can_write: bool = sqlx::query_scalar(
            "SELECT has_any_column_privilege(
                       'hsm_company_human_exchange',$1::text,'INSERT,UPDATE')
                    OR has_table_privilege(
                       'hsm_company_human_exchange',$1::text,'DELETE')",
        )
        .bind(table)
        .fetch_one(&pool)
        .await
        .expect("exchange role direct-write privilege");
        assert!(!can_write, "exchange role can directly mutate {table}");
    }

    let (company_id, _device_id, authorization_id) = seed_exchange_authorization(&pool).await;
    let forged_hash = format!("{:x}", Sha256::digest(Uuid::new_v4().as_bytes()));
    let mut tx = pool.begin().await.expect("runtime probe transaction");
    sqlx::query("SET LOCAL ROLE hsm_company_runtime")
        .execute(&mut *tx)
        .await
        .expect("runtime role");
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut *tx)
        .await
        .expect("runtime tenant context");
    let refusal =
        sqlx::query("SELECT id FROM company_human_principal_token_issue($1,$2,$3,15::bigint)")
            .bind(company_id)
            .bind(authorization_id)
            .bind(&forged_hash)
            .fetch_one(&mut *tx)
            .await
            .expect_err("runtime SQL caller must not turn an active device grant into a bearer");
    assert_eq!(
        refusal
            .as_database_error()
            .and_then(|db| db.code())
            .as_deref(),
        Some("42501"),
        "expected SQL permission denial, got {refusal}"
    );
    tx.rollback().await.expect("rollback refused runtime call");
    let issued: i64 =
        sqlx::query_scalar("SELECT count(*) FROM company_principal_tokens WHERE token_hash=$1")
            .bind(&forged_hash)
            .fetch_one(&pool)
            .await
            .expect("refused token lookup");
    assert_eq!(issued, 0, "the refused runtime call must leave no bearer");
}

#[sqlx::test(migrations = "./migrations")]
async fn exchange_role_can_issue_with_tenant_context_and_atomic_receipt(pool: PgPool) {
    let (company_id, device_id, authorization_id) = seed_exchange_authorization(&pool).await;
    let token_hash = format!("{:x}", Sha256::digest(Uuid::new_v4().as_bytes()));
    let nonce = Uuid::new_v4();
    let mut tx = pool.begin().await.expect("exchange transaction");
    sqlx::query("SET LOCAL ROLE hsm_company_human_exchange")
        .execute(&mut *tx)
        .await
        .expect("exchange role");
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut *tx)
        .await
        .expect("exchange tenant context");

    // This models SQL after Rust has verified the Ed25519 device signature.
    // It exercises every database right used by that transaction.
    let verified_device: Uuid = sqlx::query_scalar(
        "SELECT device.id FROM human_devices device
         JOIN human_identities identity ON identity.id=device.human_identity_id
         WHERE device.id=$1 AND device.status='active' AND identity.status='active'
         FOR UPDATE OF device",
    )
    .bind(device_id)
    .fetch_one(&mut *tx)
    .await
    .expect("exchange device locking read");
    assert_eq!(verified_device, device_id);
    sqlx::query(
        "INSERT INTO human_device_request_nonces(
             device_id,nonce,request_digest,issued_at
         ) VALUES($1,$2,$3,clock_timestamp())",
    )
    .bind(device_id)
    .bind(nonce)
    .bind("a".repeat(64))
    .execute(&mut *tx)
    .await
    .expect("exchange nonce consumption");
    sqlx::query("UPDATE human_devices SET last_used_at=clock_timestamp() WHERE id=$1")
        .bind(device_id)
        .execute(&mut *tx)
        .await
        .expect("exchange device usage stamp");
    let selected_authorization: Uuid = sqlx::query_scalar(
        "SELECT device_authorization.id
           FROM company_device_authorizations device_authorization
           JOIN company_human_memberships membership
             ON membership.id=device_authorization.membership_id
            AND membership.company_id=device_authorization.company_id
            AND membership.status='active'
           JOIN human_identities identity
             ON identity.id=membership.human_identity_id AND identity.status='active'
          WHERE device_authorization.company_id=$1
            AND device_authorization.device_id=$2
            AND device_authorization.status='active'
            AND (device_authorization.expires_at IS NULL
                 OR device_authorization.expires_at>clock_timestamp())",
    )
    .bind(company_id)
    .bind(device_id)
    .fetch_one(&mut *tx)
    .await
    .expect("exchange authorization read");
    assert_eq!(selected_authorization, authorization_id);
    let (token_id, principal, role): (Uuid, String, String) = sqlx::query_as(
        "SELECT id,principal,role FROM company_human_principal_token_issue($1,$2,$3,15::bigint)",
    )
    .bind(company_id)
    .bind(authorization_id)
    .bind(&token_hash)
    .fetch_one(&mut *tx)
    .await
    .expect("exchange role issues token");
    assert_eq!(role, "member");
    sqlx::query(
        "INSERT INTO governance_events(
             company_id,actor,action,subject_type,subject_id,payload,origin
         ) VALUES($1,$2,'human_device_principal_exchanged','principal_token',$3,'{}'::jsonb,'system')",
    )
    .bind(company_id)
    .bind(&principal)
    .bind(token_id.to_string())
    .execute(&mut *tx)
    .await
    .expect("exchange receipt");
    tx.commit().await.expect("commit bearer and receipt");

    let bound_authorization: Uuid = sqlx::query_scalar(
        "SELECT device_authorization_id FROM company_principal_tokens
          WHERE id=$1 AND company_id=$2 AND token_hash=$3 AND status='active'",
    )
    .bind(token_id)
    .bind(company_id)
    .bind(&token_hash)
    .fetch_one(&pool)
    .await
    .expect("issued bearer binding");
    assert_eq!(bound_authorization, authorization_id);
    let receipt_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM governance_events
          WHERE company_id=$1 AND action='human_device_principal_exchanged'
            AND subject_type='principal_token' AND subject_id=$2",
    )
    .bind(company_id)
    .bind(token_id.to_string())
    .fetch_one(&pool)
    .await
    .expect("exchange receipt lookup");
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
