use sqlx::PgPool;
use uuid::Uuid;

fn database_code(error: &sqlx::Error) -> Option<String> {
    error
        .as_database_error()
        .and_then(|database| database.code())
        .map(|code| code.into_owned())
}

async fn seed_company(pool: &PgPool) -> Uuid {
    sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
        .bind(format!("delegation-scope-{}", Uuid::new_v4()))
        .fetch_one(pool)
        .await
        .expect("company")
}

async fn seed_agent(pool: &PgPool, company_id: Uuid, name: &str, role: &str) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role,status)
         VALUES($1,$2,$3,'active') RETURNING id",
    )
    .bind(company_id)
    .bind(name)
    .bind(role)
    .fetch_one(pool)
    .await
    .expect("agent")
}

#[sqlx::test(migrations = "./migrations")]
async fn privileged_delegation_writes_cannot_create_wildcard_scope(pool: PgPool) {
    let company_id = seed_company(&pool).await;
    let owner_id = seed_agent(&pool, company_id, "owner", "owner").await;
    let worker_id = seed_agent(&pool, company_id, "worker", "worker").await;

    let wildcard_insert = sqlx::query(
        "INSERT INTO company_delegations(
             company_id,grantor,grantee,action_scope,expires_at,metadata,
             grantor_kind,grantor_id,grantee_kind,grantee_id
         ) VALUES($1,'owner','worker','*',now()+interval '1 hour','{}'::jsonb,
                  'company_agent',$2,'company_agent',$3)",
    )
    .bind(company_id)
    .bind(owner_id)
    .bind(worker_id)
    .execute(&pool)
    .await
    .expect_err("privileged direct inserts must not create wildcard authority");
    assert_eq!(database_code(&wildcard_insert).as_deref(), Some("42501"));

    let delegation_id: Uuid = sqlx::query_scalar(
        "SELECT id FROM company_delegation_grant(
             $1,'owner','worker','company_os:tasks',1,'{}'::jsonb,
             'company_agent',$2,'company_agent',$3)",
    )
    .bind(company_id)
    .bind(owner_id)
    .bind(worker_id)
    .fetch_one(&pool)
    .await
    .expect("valid scoped delegation");

    let wildcard_update = sqlx::query(
        "UPDATE company_delegations SET action_scope='*'
          WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(delegation_id)
    .execute(&pool)
    .await
    .expect_err("privileged direct updates must not widen to wildcard authority");
    assert_eq!(database_code(&wildcard_update).as_deref(), Some("42501"));

    let scope: String = sqlx::query_scalar(
        "SELECT action_scope FROM company_delegations WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(delegation_id)
    .fetch_one(&pool)
    .await
    .expect("scoped delegation remains intact");
    assert_eq!(scope, "company_os:tasks");
}
