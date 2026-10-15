use super::super::agents::{flag_agent_malfunction, lift_agent_malfunction};
use super::*;
use axum::extract::Extension;
use axum::http::{HeaderMap, HeaderValue};

fn standing<'a>(
    role: &'a str,
    status: &'a str,
    adapter_type: Option<&'a str>,
    adapter_config: &'a Value,
) -> AgentStanding<'a> {
    AgentStanding {
        role,
        status,
        adapter_type,
        adapter_config,
    }
}

#[test]
fn granting_owner_or_admin_is_reserved() {
    let config = json!({});
    for role in ["owner", "Admin"] {
        assert_eq!(
            reserved_agent_changes(
                standing("worker", "active", None, &config),
                standing(role, "active", None, &config),
            ),
            vec![ReservedAgentAction::PrivilegedRoleGrant],
            "promotion to {role}"
        );
    }
    assert!(
        reserved_agent_changes(
            standing("worker", "active", None, &config),
            standing("reviewer", "active", None, &config),
        )
        .is_empty(),
        "ordinary role changes stay unreserved"
    );
}

#[test]
fn any_change_to_an_owners_standing_is_reserved() {
    let config = json!({});
    assert_eq!(
        reserved_agent_changes(
            standing("owner", "active", None, &config),
            standing("owner", "paused", None, &config),
        ),
        vec![ReservedAgentAction::OwnerStandingChange]
    );
    assert_eq!(
        reserved_agent_changes(
            standing("owner", "active", None, &config),
            standing("worker", "active", None, &config),
        ),
        vec![ReservedAgentAction::OwnerStandingChange]
    );
    assert!(
        reserved_agent_changes(
            standing("admin", "active", None, &config),
            standing("admin", "paused", None, &config),
        )
        .is_empty(),
        "an admin's standing is ordinary owner/admin lifecycle"
    );
}

#[test]
fn model_binding_changes_are_reserved_but_skill_curation_is_not() {
    let before = json!({"model": "a", "paperclip": {"skills": ["x"]}});
    let new_skills = json!({"model": "a", "paperclip": {"skills": ["x", "y"]}});
    let new_model = json!({"model": "b", "paperclip": {"skills": ["x"]}});
    assert!(reserved_agent_changes(
        standing("worker", "active", Some("claude"), &before),
        standing("worker", "active", Some("claude"), &new_skills),
    )
    .is_empty());
    assert_eq!(
        reserved_agent_changes(
            standing("worker", "active", Some("claude"), &before),
            standing("worker", "active", Some("claude"), &new_model),
        ),
        vec![ReservedAgentAction::ModelBindingChange]
    );
    assert_eq!(
        reserved_agent_changes(
            standing("worker", "active", Some("claude"), &before),
            standing("worker", "active", Some("codex"), &before),
        ),
        vec![ReservedAgentAction::ModelBindingChange]
    );
    assert_eq!(
        reserved_agent_changes(
            standing("worker", "active", None, &before),
            standing("worker", "active", Some("claude"), &before),
        ),
        vec![ReservedAgentAction::ModelBindingChange],
        "binding a human row to a model is a binding change"
    );
}

#[test]
fn succession_only_installs_a_human_owner_during_a_vacancy() {
    let config = json!({});
    let grant = [ReservedAgentAction::PrivilegedRoleGrant];
    let human_owner = standing("owner", "active", None, &config);
    assert!(succession_applies(&grant, human_owner, None, false));
    assert!(
        !succession_applies(&grant, human_owner, None, true),
        "no succession while an owner exists"
    );
    assert!(!succession_applies(
        &grant,
        standing("admin", "active", None, &config),
        None,
        false
    ));
    assert!(!succession_applies(
        &grant,
        standing("owner", "active", Some("claude"), &config),
        Some("claude"),
        false
    ));
    assert!(!succession_applies(
        &[
            ReservedAgentAction::PrivilegedRoleGrant,
            ReservedAgentAction::ModelBindingChange
        ],
        human_owner,
        None,
        false
    ));
}

#[test]
fn suspension_refusals_are_locked_and_reason_coded() {
    let (status, body) = Suspension::OversightVacant.refusal();
    assert_eq!(status, StatusCode::LOCKED);
    assert_eq!(body.0["code"], CODE_AGENT_SUSPENDED);
    assert_eq!(body.0["reason_code"], REASON_OVERSIGHT_VACANT);

    let agent_id = Uuid::new_v4();
    let flag_id = Uuid::new_v4();
    let (_, body) = Suspension::MalfunctionFlagged { agent_id, flag_id }.refusal();
    assert_eq!(body.0["reason_code"], REASON_MALFUNCTION_FLAGGED);
    assert_eq!(body.0["malfunction_flag_id"], json!(flag_id));
}

async fn seed_company(pool: &PgPool) -> Uuid {
    sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
        .bind(format!("oversight-{}", Uuid::new_v4()))
        .fetch_one(pool)
        .await
        .expect("seed company")
}

async fn seed_agent(
    pool: &PgPool,
    company_id: Uuid,
    name: &str,
    role: &str,
    adapter_type: Option<&str>,
) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role,status,adapter_type) VALUES($1,$2,$3,'active',$4) RETURNING id",
    )
    .bind(company_id)
    .bind(name)
    .bind(role)
    .bind(adapter_type)
    .fetch_one(pool)
    .await
    .expect("seed agent")
}

async fn seed_token(pool: &PgPool, company_id: Uuid, principal: &str, agent_id: Uuid) -> String {
    let token = format!("hsmp_oversight_{}", Uuid::new_v4().simple());
    sqlx::query(
        r#"INSERT INTO company_principal_tokens
           (company_id,principal,token_hash,created_by,principal_kind,principal_id)
           VALUES($1,$2,$3,'owner','company_agent',$4)"#,
    )
    .bind(company_id)
    .bind(principal)
    .bind(super::super::work_package_governance::hash_principal_token(
        &token,
    ))
    .bind(agent_id)
    .execute(pool)
    .await
    .expect("seed principal token");
    token
}

fn principal_headers(token: &str, company_id: Uuid) -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(
        super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
        HeaderValue::from_str(token).unwrap(),
    );
    headers.insert(
        super::super::http_api::PRINCIPAL_COMPANY_HEADER,
        HeaderValue::from_str(&company_id.to_string()).unwrap(),
    );
    headers
}

fn admission(company_id: Uuid, actor: &str) -> super::super::http_api::VerifiedMutationAdmission {
    super::super::http_api::VerifiedMutationAdmission {
        company_id,
        actor: actor.to_string(),
        platform_authority: false,
    }
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn a_company_without_a_human_owner_suspends_its_agents(pool: PgPool) {
    let company_id = seed_company(&pool).await;
    let agent_id = seed_agent(&pool, company_id, "model", "worker", Some("claude")).await;
    seed_agent(&pool, company_id, "ops", "admin", None).await;
    assert_eq!(
        suspension(&pool, company_id, &[agent_id]).await.unwrap(),
        Some(Suspension::OversightVacant),
        "an admin is not an owner"
    );
    seed_agent(&pool, company_id, "model-owner", "owner", Some("claude")).await;
    assert_eq!(
        suspension(&pool, company_id, &[agent_id]).await.unwrap(),
        Some(Suspension::OversightVacant),
        "a model-backed owner provides no oversight"
    );
    seed_agent(&pool, company_id, "owner", "owner", None).await;
    assert_eq!(
        suspension(&pool, company_id, &[agent_id]).await.unwrap(),
        None
    );
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn an_owner_membership_needs_a_live_identity_and_authorized_device(pool: PgPool) {
    let company_id = seed_company(&pool).await;
    let model_id = seed_agent(&pool, company_id, "model", "worker", Some("claude")).await;
    let human_id: Uuid = sqlx::query_scalar(
        "INSERT INTO human_identities(display_name) VALUES('Owner') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let membership_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_human_memberships
           (company_id,human_identity_id,role,status,approved_by_principal_kind,approved_by_principal_id)
           VALUES($1,$2,'owner','active','company_agent',$3) RETURNING id"#,
    )
    .bind(company_id)
    .bind(human_id)
    .bind(model_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        suspension(&pool, company_id, &[model_id]).await.unwrap(),
        Some(Suspension::OversightVacant),
        "a membership without an authorized device cannot oversee agents"
    );

    let device_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO human_devices
           (human_identity_id,display_name,public_key_base64,key_thumbprint)
           VALUES($1,'Owner device',$2,$3) RETURNING id"#,
    )
    .bind(human_id)
    .bind(format!("{}=", "A".repeat(43)))
    .bind("a".repeat(64))
    .fetch_one(&pool)
    .await
    .unwrap();
    let authorization_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_device_authorizations
           (company_id,membership_id,device_id,approved_by_principal_kind,
            approved_by_principal_id,approval_source)
           VALUES($1,$2,$3,'company_agent',$4,'owner_approval') RETURNING id"#,
    )
    .bind(company_id)
    .bind(membership_id)
    .bind(device_id)
    .bind(model_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        suspension(&pool, company_id, &[model_id]).await.unwrap(),
        None
    );

    sqlx::query(
        "UPDATE company_device_authorizations SET expires_at=now()-interval '1 second' WHERE id=$1",
    )
    .bind(authorization_id)
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(
        suspension(&pool, company_id, &[model_id]).await.unwrap(),
        Some(Suspension::OversightVacant),
        "an expired device grant cannot provide oversight"
    );
    sqlx::query("UPDATE company_device_authorizations SET expires_at=NULL WHERE id=$1")
        .bind(authorization_id)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE human_devices SET status='revoked',revoked_at=now() WHERE id=$1")
        .bind(device_id)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        suspension(&pool, company_id, &[model_id]).await.unwrap(),
        Some(Suspension::OversightVacant),
        "a revoked device cannot provide oversight"
    );
    sqlx::query("UPDATE human_devices SET status='active',revoked_at=NULL WHERE id=$1")
        .bind(device_id)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE human_identities SET status='suspended' WHERE id=$1")
        .bind(human_id)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        suspension(&pool, company_id, &[model_id]).await.unwrap(),
        Some(Suspension::OversightVacant),
        "a suspended identity cannot provide oversight"
    );
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn a_malfunction_flag_suspends_only_its_agent_until_lifted(pool: PgPool) {
    let company_id = seed_company(&pool).await;
    seed_agent(&pool, company_id, "owner", "owner", None).await;
    let flagged = seed_agent(&pool, company_id, "flagged", "worker", Some("claude")).await;
    let other = seed_agent(&pool, company_id, "other", "worker", Some("claude")).await;
    let flag_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agent_malfunction_flags(company_id,agent_id,reason,flagged_by) VALUES($1,$2,'loops','owner') RETURNING id",
    )
    .bind(company_id)
    .bind(flagged)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        suspension(&pool, company_id, &[other, flagged])
            .await
            .unwrap(),
        Some(Suspension::MalfunctionFlagged {
            agent_id: flagged,
            flag_id
        })
    );
    assert_eq!(suspension(&pool, company_id, &[other]).await.unwrap(), None);
    sqlx::query(
        "UPDATE company_agent_malfunction_flags SET lifted_by='owner',lift_reason='fixed',lifted_at=now() WHERE id=$1",
    )
    .bind(flag_id)
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(
        suspension(&pool, company_id, &[flagged]).await.unwrap(),
        None
    );
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn human_principals_are_never_suspended(pool: PgPool) {
    let company_id = seed_company(&pool).await;
    seed_agent(&pool, company_id, "ops", "admin", None).await;
    seed_agent(&pool, company_id, "model", "worker", Some("claude")).await;
    let mut tx = pool.begin().await.unwrap();
    assert_eq!(
        principal_suspension_tx(&mut tx, company_id, "ops")
            .await
            .unwrap(),
        None,
        "the admin must stay able to restore an owner"
    );
    assert_eq!(
        principal_suspension_tx(&mut tx, company_id, "model")
            .await
            .unwrap(),
        Some(Suspension::OversightVacant)
    );
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn an_admin_flags_but_only_an_owner_lifts(pool: PgPool) {
    let company_id = seed_company(&pool).await;
    let owner_id = seed_agent(&pool, company_id, "owner", "owner", None).await;
    let admin_id = seed_agent(&pool, company_id, "ops", "admin", None).await;
    let model_id = seed_agent(&pool, company_id, "model", "worker", Some("claude")).await;
    let owner_token = seed_token(&pool, company_id, "owner", owner_id).await;
    let admin_token = seed_token(&pool, company_id, "ops", admin_id).await;
    let state = ConsoleState::new(std::env::temp_dir(), Some(pool.clone()));
    let body = || {
        Json(SuspensionReasonBody {
            reason: "repeats refunds".into(),
        })
    };

    let flagged = flag_agent_malfunction(
        State(state.clone()),
        principal_headers(&admin_token, company_id),
        Path((company_id, model_id)),
        Extension(admission(company_id, "ops")),
        body(),
    )
    .await
    .expect("an admin may restrict an agent");
    assert_eq!(flagged.0["already_flagged"], false);
    let again = flag_agent_malfunction(
        State(state.clone()),
        principal_headers(&admin_token, company_id),
        Path((company_id, model_id)),
        Extension(admission(company_id, "ops")),
        body(),
    )
    .await
    .expect("repeating the flag is idempotent");
    assert_eq!(again.0["already_flagged"], true);
    let flag_receipts: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM governance_events WHERE company_id=$1 AND action='company_agent_malfunction_flagged' AND subject_id=$2",
    )
    .bind(company_id)
    .bind(model_id.to_string())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(flag_receipts, 1, "one flag, one receipt");
    assert!(matches!(
        suspension(&pool, company_id, &[model_id]).await.unwrap(),
        Some(Suspension::MalfunctionFlagged { .. })
    ));

    let refused = lift_agent_malfunction(
        State(state.clone()),
        principal_headers(&admin_token, company_id),
        Path((company_id, model_id)),
        Extension(admission(company_id, "ops")),
        body(),
    )
    .await
    .expect_err("lifting is member-reserved");
    assert_eq!(refused.0, StatusCode::FORBIDDEN);
    assert_eq!(refused.1 .0["code"], REASON_OWNER_REQUIRED);
    let refusal_receipt: String = sqlx::query_scalar(
        "SELECT payload->>'reason_code' FROM governance_events WHERE company_id=$1 AND action='company_agent_update_refused' AND subject_id=$2",
    )
    .bind(company_id)
    .bind(model_id.to_string())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(refusal_receipt, REASON_OWNER_REQUIRED);
    assert!(
        suspension(&pool, company_id, &[model_id])
            .await
            .unwrap()
            .is_some(),
        "a refused lift leaves the agent suspended"
    );

    let _ = lift_agent_malfunction(
        State(state.clone()),
        principal_headers(&owner_token, company_id),
        Path((company_id, model_id)),
        Extension(admission(company_id, "owner")),
        body(),
    )
    .await
    .expect("the owner lifts the flag");
    assert_eq!(
        suspension(&pool, company_id, &[model_id]).await.unwrap(),
        None
    );
    let lift_receipts: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM governance_events WHERE company_id=$1 AND action='company_agent_malfunction_lifted' AND subject_id=$2",
    )
    .bind(company_id)
    .bind(model_id.to_string())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(lift_receipts, 1);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn only_model_backed_agents_can_be_flagged(pool: PgPool) {
    let company_id = seed_company(&pool).await;
    let owner_id = seed_agent(&pool, company_id, "owner", "owner", None).await;
    // A human worker is declared; a worker merely lacking a runtime is a model.
    let human_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role,principal_kind) VALUES($1,'analyst','worker','human') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let owner_token = seed_token(&pool, company_id, "owner", owner_id).await;
    let state = ConsoleState::new(std::env::temp_dir(), Some(pool.clone()));
    let refused = flag_agent_malfunction(
        State(state),
        principal_headers(&owner_token, company_id),
        Path((company_id, human_id)),
        Extension(admission(company_id, "owner")),
        Json(SuspensionReasonBody {
            reason: "not a model".into(),
        }),
    )
    .await
    .expect_err("a human cannot be flagged as a malfunctioning agent");
    assert_eq!(refused.0, StatusCode::CONFLICT);
    let flags: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_agent_malfunction_flags WHERE company_id=$1",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(flags, 0);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn a_worker_without_a_runtime_is_a_model_principal(pool: PgPool) {
    let company_id = seed_company(&pool).await;
    seed_agent(&pool, company_id, "owner", "owner", None).await;
    let persona = seed_agent(&pool, company_id, "persona", "worker", None).await;
    let mut tx = pool.begin().await.unwrap();
    assert!(
        principal_is_model_driven_tx(&mut tx, company_id, "persona")
            .await
            .unwrap(),
        "a missing runtime must not make an agent a human decider"
    );
    assert!(!principal_is_model_driven_tx(&mut tx, company_id, "owner")
        .await
        .unwrap());
    let sql_twin: bool =
        sqlx::query_scalar("SELECT company_principal_is_model_driven($1,'persona')")
            .bind(company_id)
            .fetch_one(&mut *tx)
            .await
            .unwrap();
    assert!(
        sql_twin,
        "the SQL twin must agree with the Rust classification"
    );
    sqlx::query(
        "INSERT INTO company_agent_malfunction_flags(company_id,agent_id,reason,flagged_by) VALUES($1,$2,'loops','owner')",
    )
    .bind(company_id)
    .bind(persona)
    .execute(&mut *tx)
    .await
    .unwrap();
    assert!(
        matches!(
            principal_suspension_tx(&mut tx, company_id, "persona")
                .await
                .unwrap(),
            Some(Suspension::MalfunctionFlagged { .. })
        ),
        "a runtime-less model agent must be suspendable"
    );
}

#[test]
fn an_owner_or_admin_authority_admits_admins_but_not_members() {
    let reserved = json!({ REQUIRED_AUTHORITY_KEY: OWNER_OR_ADMIN_AUTHORITY });
    for role in ["owner", "admin", "Admin"] {
        assert!(
            crate::company_os::tool_call_approvals::declared_authority_refusal(role, &reserved)
                .is_none(),
            "{role}"
        );
    }
    let refused =
        crate::company_os::tool_call_approvals::declared_authority_refusal("member", &reserved)
            .expect("a member cannot decide an owner/admin approval");
    assert!(is_reserved_authority_refusal(&refused));
}

#[test]
fn effect_class_authority_follows_the_decider_role() {
    assert!(effect_authority_refusal("code_execution", "admin", "x").is_none());
    assert!(effect_authority_refusal("code_execution", "member", "x").is_some());
    assert!(effect_authority_refusal("future_unknown_effect", "admin", "x").is_some());
    assert!(effect_authority_refusal("future_unknown_effect", "owner", "x").is_none());
    assert!(effect_authority_refusal("workspace_mutation", "member", "x").is_none());
}

#[test]
fn mismatch_refusals_built_with_an_error_code_are_receipted() {
    let refusal = (
        StatusCode::FORBIDDEN,
        Json(json!({"error":"approval_effect_authority_mismatch","message":"x"})),
    );
    assert!(is_reserved_authority_refusal(&refusal));
}

#[test]
fn a_declared_owner_authority_refuses_an_admin_decider() {
    let reserved = json!({ REQUIRED_AUTHORITY_KEY: "owner" });
    let refused =
        crate::company_os::tool_call_approvals::declared_authority_refusal("admin", &reserved)
            .expect("an admin cannot decide an owner-reserved approval");
    assert!(is_reserved_authority_refusal(&refused));
    assert!(
        crate::company_os::tool_call_approvals::declared_authority_refusal("owner", &reserved)
            .is_none()
    );
    assert!(
        crate::company_os::tool_call_approvals::declared_authority_refusal("admin", &json!({}))
            .is_none()
    );
    let unknown = crate::company_os::tool_call_approvals::declared_authority_refusal(
        "owner",
        &json!({ REQUIRED_AUTHORITY_KEY: "board" }),
    )
    .expect("an unknown declared authority fails closed");
    assert_eq!(unknown.1 .0["code"], "approval_authority_unknown");
}
