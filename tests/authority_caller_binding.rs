//! Database-bound principal ownership for authority lifecycle writes.

use sqlx::PgPool;
use uuid::Uuid;

fn database_code(error: &sqlx::Error) -> Option<String> {
    error
        .as_database_error()
        .and_then(|database| database.code())
        .map(|code| code.into_owned())
}

async fn seed_company(pool: &PgPool, label: &str) -> Uuid {
    sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
        .bind(format!("caller-binding-{label}-{}", Uuid::new_v4()))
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

async fn seed_token(
    pool: &PgPool,
    company_id: Uuid,
    principal: &str,
    principal_id: Uuid,
    hash: &str,
) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO company_principal_tokens(
             company_id,principal,token_hash,status,created_by,principal_kind,principal_id
         ) VALUES($1,$2,$3,'active',$2,'company_agent',$4) RETURNING id",
    )
    .bind(company_id)
    .bind(principal)
    .bind(hash)
    .bind(principal_id)
    .fetch_one(pool)
    .await
    .expect("principal token")
}

#[sqlx::test(migrations = "./migrations")]
async fn lifecycle_write_requires_bearer_proof_and_attributes_event_to_verified_actor(
    pool: PgPool,
) {
    let company_id = seed_company(&pool, "lifecycle").await;
    let owner_id = seed_agent(&pool, company_id, "owner", "owner").await;
    let worker_id = seed_agent(&pool, company_id, "worker", "worker").await;
    let owner_hash = "a".repeat(64);
    let worker_hash = "b".repeat(64);
    let token_id = seed_token(&pool, company_id, "owner", owner_id, &owner_hash).await;
    let _worker_token_id = seed_token(&pool, company_id, "worker", worker_id, &worker_hash).await;

    let forged = sqlx::query_scalar::<_, i64>(
        "SELECT company_principal_token_revoke_authenticated($1,$2,'owner',NULL,$3)",
    )
    .bind(company_id)
    .bind(token_id)
    .bind(&worker_hash)
    .fetch_one(&pool)
    .await
    .expect_err("a worker bearer must not author an owner lifecycle event");
    assert_eq!(database_code(&forged).as_deref(), Some("42501"));

    let changed: i64 = sqlx::query_scalar(
        "SELECT company_principal_token_revoke_authenticated($1,$2,'owner',NULL,$3)",
    )
    .bind(company_id)
    .bind(token_id)
    .bind(&owner_hash)
    .fetch_one(&pool)
    .await
    .expect("owner bearer revokes its token");
    assert_eq!(changed, 1);

    let (status, actor): (String, String) = sqlx::query_as(
        "SELECT token.status, event.actor
           FROM company_principal_tokens token
           JOIN company_authority_events event
             ON event.company_id=token.company_id
            AND event.aggregate_kind='principal_token'
            AND event.aggregate_id=token.id
          WHERE token.company_id=$1 AND token.id=$2
          ORDER BY event.aggregate_version DESC LIMIT 1",
    )
    .bind(company_id)
    .bind(token_id)
    .fetch_one(&pool)
    .await
    .expect("revoked token and transition event");
    assert_eq!(status, "revoked");
    assert_eq!(actor, "owner");

    let hash_in_history: bool = sqlx::query_scalar(
        "SELECT EXISTS(
             SELECT 1 FROM company_authority_events
              WHERE company_id=$1 AND aggregate_id=$2
                AND (coalesce(snapshot,'{}'::jsonb)::text LIKE '%'||$3||'%'
                     OR coalesce(from_snapshot,'{}'::jsonb)::text LIKE '%'||$3||'%')
         )",
    )
    .bind(company_id)
    .bind(token_id)
    .bind(&owner_hash)
    .fetch_one(&pool)
    .await
    .expect("history hash probe");
    assert!(
        !hash_in_history,
        "bearer hash must not enter immutable snapshots"
    );

    let old_callable: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM pg_roles WHERE rolname='hsm_company_runtime')
                AND has_function_privilege(
                    'hsm_company_runtime',
                    'public.company_principal_token_revoke(uuid,uuid,text,text)',
                    'EXECUTE')",
    )
    .fetch_one(&pool)
    .await
    .expect("old runtime privilege probe");
    assert!(
        !old_callable,
        "unbound lifecycle wrapper must be private to runtime"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn authenticated_issue_and_delegation_grant_bind_the_issuer(pool: PgPool) {
    let company_id = seed_company(&pool, "issue-grant").await;
    let owner_id = seed_agent(&pool, company_id, "owner", "owner").await;
    let worker_id = seed_agent(&pool, company_id, "worker", "worker").await;
    let owner_hash = "c".repeat(64);
    let worker_hash = "d".repeat(64);
    let _owner_token_id = seed_token(&pool, company_id, "owner", owner_id, &owner_hash).await;
    let _worker_token_id = seed_token(&pool, company_id, "worker", worker_id, &worker_hash).await;

    let issued_worker_hash = "e".repeat(64);
    let issued_worker_id: Uuid = sqlx::query_scalar(
        "SELECT id FROM company_principal_token_issue_authenticated(
             $1,'worker',$2,1::bigint,'owner','company_agent',$3,$4)",
    )
    .bind(company_id)
    .bind(&issued_worker_hash)
    .bind(worker_id)
    .bind(&owner_hash)
    .fetch_one(&pool)
    .await
    .expect("owner bearer issues a worker token");

    let forged_issue = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM company_principal_token_issue_authenticated(
             $1,'worker',$2,1::bigint,'owner','company_agent',$3,$4)",
    )
    .bind(company_id)
    .bind("f".repeat(64))
    .bind(worker_id)
    .bind(&worker_hash)
    .fetch_one(&pool)
    .await
    .expect_err("worker bearer must not claim to be the owner issuer");
    assert_eq!(database_code(&forged_issue).as_deref(), Some("42501"));

    let delegation_id: Uuid = sqlx::query_scalar(
        "SELECT id FROM company_delegation_grant_authenticated(
             $1,'owner','worker','company_os:tasks',1::bigint,'{}'::jsonb,
             'company_agent',$2,'company_agent',$3,NULL,false,$4)",
    )
    .bind(company_id)
    .bind(owner_id)
    .bind(worker_id)
    .bind(&owner_hash)
    .fetch_one(&pool)
    .await
    .expect("owner bearer grants worker scope");

    let event_actor: String = sqlx::query_scalar(
        "SELECT actor FROM company_authority_events
          WHERE company_id=$1 AND aggregate_kind='delegation' AND aggregate_id=$2
          ORDER BY aggregate_version DESC LIMIT 1",
    )
    .bind(company_id)
    .bind(delegation_id)
    .fetch_one(&pool)
    .await
    .expect("delegation event");
    assert_eq!(event_actor, "owner");

    // Self-rotation revokes the very credential that established the binding
    // before the replacement baseline is inserted. The signed transaction
    // marker, rather than a live-token recheck, must carry attribution across
    // that atomic transition.
    let rotated_id: Uuid = sqlx::query_scalar(
        "SELECT id FROM company_principal_token_rotate_authenticated($1,$2,$3,'owner',$4)",
    )
    .bind(company_id)
    .bind(_owner_token_id)
    .bind("g".repeat(64))
    .bind(&owner_hash)
    .fetch_one(&pool)
    .await
    .expect("owner bearer self-rotation");
    let rotated_event_actor: String = sqlx::query_scalar(
        "SELECT actor FROM company_authority_events
          WHERE company_id=$1 AND aggregate_kind='principal_token' AND aggregate_id=$2
          ORDER BY aggregate_version DESC LIMIT 1",
    )
    .bind(company_id)
    .bind(rotated_id)
    .fetch_one(&pool)
    .await
    .expect("rotated token baseline event");
    assert_eq!(rotated_event_actor, "owner");

    let issue_hash_in_history: bool = sqlx::query_scalar(
        "SELECT EXISTS(
             SELECT 1 FROM company_authority_events
              WHERE company_id=$1 AND aggregate_id=$2
                AND (coalesce(snapshot,'{}'::jsonb)::text LIKE '%'||$3||'%'
                     OR coalesce(from_snapshot,'{}'::jsonb)::text LIKE '%'||$3||'%')
         )",
    )
    .bind(company_id)
    .bind(issued_worker_id)
    .bind(&issued_worker_hash)
    .fetch_one(&pool)
    .await
    .expect("issued token history hash probe");
    assert!(!issue_hash_in_history);
}
