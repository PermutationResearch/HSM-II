//! Database migration contract for token-, verifier-, and bootstrap-keyed
//! owner/admin routines (review finding AG-3).

use sqlx::PgPool;
use uuid::Uuid;

#[sqlx::test(migrations = "./migrations")]
async fn token_keyed_owner_admin_routines_recheck_model_backing(pool: PgPool) {
    // Inspect installed definitions through PostgreSQL's public routine
    // catalog. This catches a missing follow-up migration as well as a future
    // replacement that drops one of the adapter checks.
    let guards = [
        (
            "public.company_principal_token_issue(uuid,text,text,bigint,text,text,uuid)",
            "owner.adapter_type IS NULL",
        ),
        (
            "public.company_resolve_task_company_for_token(uuid,text)",
            "agent.adapter_type IS NULL",
        ),
        (
            "public.company_flywheel_sealed_admin(uuid,text,timestamp with time zone)",
            "agent.adapter_type IS NULL",
        ),
        (
            "public.company_apply_flywheel_canary_control(uuid,text,text,text,bigint,smallint,timestamp with time zone,uuid,uuid)",
            "agent.adapter_type IS NULL",
        ),
        (
            "public.company_flywheel_canary_controls_validate()",
            "agent.adapter_type IS NULL",
        ),
        (
            "public.company_reconciler_break_glass(uuid,uuid,text,uuid,text,text,text,text)",
            "agent.adapter_type IS NULL",
        ),
        (
            "public.company_finalize_observed_si_cycle(uuid,uuid,uuid,uuid,uuid,uuid,uuid,uuid,uuid,uuid,uuid)",
            "a.adapter_type IS NULL",
        ),
        (
            "public.company_review_human_authority_insert_guard()",
            "agent.adapter_type IS NULL",
        ),
        (
            "public.company_review_live_human_owner_admin(uuid,uuid,text)",
            "agent.adapter_type IS NULL",
        ),
        (
            "public.company_review_revoke_authority_on_agent_change()",
            "NEW.adapter_type IS NOT NULL",
        ),
        (
            "public.company_delegation_bootstrap_seed_legacy_v18(uuid,text,uuid,text[],jsonb)",
            "a.adapter_type IS NULL",
        ),
        (
            "public.company_work_package_policy_bootstrap(uuid,uuid)",
            "a.adapter_type IS NULL",
        ),
    ];

    for (signature, required_clause) in guards {
        let definition: Option<String> =
            sqlx::query_scalar("SELECT pg_get_functiondef(to_regprocedure($1))")
                .bind(signature)
                .fetch_one(&pool)
                .await
                .unwrap_or_else(|error| {
                    panic!("routine definition available for {signature}: {error}")
                });
        let definition = definition.unwrap_or_else(|| panic!("routine exists: {signature}"));
        assert!(
            definition.contains(required_clause),
            "{signature} must enforce `{required_clause}`"
        );
    }

    // Positive control: the same active privileged role is authorized when
    // human-backed and loses standing when an adapter is present.
    let company_id: Uuid =
        sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
            .bind(format!("ag3-token-authority-{}", Uuid::new_v4()))
            .fetch_one(&pool)
            .await
            .expect("company");
    let human_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role,status,adapter_type)
         VALUES($1,'human-owner','owner','active',NULL) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("human owner");
    let model_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role,status,adapter_type)
         VALUES($1,'model-admin','owner','active',NULL) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("model admin identity");
    sqlx::query("UPDATE company_agents SET adapter_type='openai' WHERE id=$1")
        .bind(model_id)
        .execute(&pool)
        .await
        .expect("make the owner model-backed");
    let (human_standing, model_standing): (bool, bool) = sqlx::query_as(
        "SELECT
            EXISTS(SELECT 1 FROM company_agents a WHERE a.id=$1
                    AND a.status='active' AND lower(a.role) IN ('owner','admin')
                    AND a.adapter_type IS NULL),
            EXISTS(SELECT 1 FROM company_agents a WHERE a.id=$2
                    AND a.status='active' AND lower(a.role) IN ('owner','admin')
                    AND a.adapter_type IS NULL)",
    )
    .bind(human_id)
    .bind(model_id)
    .fetch_one(&pool)
    .await
    .expect("standing positive and negative controls");
    assert!(human_standing, "human owner/admin remains authorized");
    assert!(!model_standing, "model-backed owner/admin has no authority");
}

#[sqlx::test(migrations = "./migrations")]
async fn bootstrap_routines_reject_model_admins_and_accept_human_owners(pool: PgPool) {
    let company_id: Uuid =
        sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
            .bind(format!("ag3-bootstrap-{}", Uuid::new_v4()))
            .fetch_one(&pool)
            .await
            .expect("company");
    let model_owner_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role,status,adapter_type)
         VALUES($1,'model-owner','owner','active',NULL) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("model owner identity");
    sqlx::query("UPDATE company_agents SET adapter_type='openai' WHERE id=$1")
        .bind(model_owner_id)
        .execute(&pool)
        .await
        .expect("make owner model-backed");
    let human_owner_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role,status,adapter_type)
         VALUES($1,'human-owner','owner','active',NULL) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("human owner");

    let model_seed = sqlx::query_scalar::<_, i64>(
        "SELECT public.company_delegation_bootstrap_seed_legacy_v18(
             $1,'model-owner',$2,ARRAY['company_os:tasks']::text[],'{}'::jsonb)",
    )
    .bind(company_id)
    .bind(model_owner_id)
    .fetch_one(&pool)
    .await
    .expect_err("model-backed owner cannot seed bootstrap delegation");
    assert_eq!(
        model_seed
            .as_database_error()
            .and_then(|error| error.code())
            .as_deref(),
        Some("42501")
    );

    let seeded: i64 = sqlx::query_scalar(
        "SELECT public.company_delegation_bootstrap_seed_legacy_v18(
             $1,'human-owner',$2,ARRAY['company_os:tasks']::text[],'{}'::jsonb)",
    )
    .bind(company_id)
    .bind(human_owner_id)
    .fetch_one(&pool)
    .await
    .expect("human owner bootstrap delegation");
    assert_eq!(seeded, 1, "human owner remains eligible for bootstrap");

    let model_policy = sqlx::query("SELECT public.company_work_package_policy_bootstrap($1,$2)")
        .bind(company_id)
        .bind(model_owner_id)
        .execute(&pool)
        .await
        .expect_err("model-backed owner cannot bootstrap policy");
    assert_eq!(
        model_policy
            .as_database_error()
            .and_then(|error| error.code())
            .as_deref(),
        Some("42501")
    );

    sqlx::query("SELECT public.company_work_package_policy_bootstrap($1,$2)")
        .bind(company_id)
        .bind(human_owner_id)
        .execute(&pool)
        .await
        .expect("human owner policy bootstrap");
    let (require_token, enforce_delegation): (bool, bool) = sqlx::query_as(
        "SELECT metadata#>>'{work_package_policy,require_principal_token}'='true',
                metadata#>>'{work_package_policy,enforce_delegation}'='true'
           FROM companies WHERE id=$1",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("bootstrapped tenant policy");
    assert!(require_token && enforce_delegation);
}
