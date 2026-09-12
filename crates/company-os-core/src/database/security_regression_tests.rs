use sqlx::PgPool;

const EVENT_APPENDERS: &[&str] = &[
    "public.company_run_fork_append_transition(uuid,uuid,jsonb,jsonb)",
    "public.company_run_fork_branch_append_transition(uuid,uuid,jsonb,jsonb)",
    "public.company_active_model_append_transition(uuid,jsonb,jsonb)",
];

const APPLICATION_LANES: &[&str] = &[
    "hsm_company_runtime",
    "hsm_company_executor",
    "hsm_company_reconciler",
    "hsm_company_readonly",
];

#[sqlx::test(migrations = "../../migrations")]
async fn application_lanes_cannot_invoke_owner_event_appenders(pool: PgPool) {
    for role in APPLICATION_LANES {
        for function in EVENT_APPENDERS {
            let allowed: bool =
                sqlx::query_scalar("SELECT has_function_privilege($1, $2, 'EXECUTE')")
                    .bind(role)
                    .bind(function)
                    .fetch_one(&pool)
                    .await
                    .expect("probe effective function privilege");
            assert!(
                !allowed,
                "{role} must not execute migration-owner event appender {function}"
            );
        }
    }
}
