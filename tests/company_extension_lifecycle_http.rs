use axum::{
    body::Body,
    http::{Method, Request, StatusCode},
};
use hyper_stigmergy::{
    company_os::{extension_registry, extension_trust, work_package_governance},
    console::ConsoleState,
};
use serde_json::{json, Value};
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

#[sqlx::test(migrations = "./migrations")]
async fn lifecycle_command_requires_authority_and_rejects_stale_state(pool: PgPool) {
    let company_id: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) VALUES('extension-lifecycle-http','Extension Lifecycle HTTP') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let agent_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'extension-admin','owner','active') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let token = "hsmp_extension_lifecycle_http_token";
    sqlx::query(
        r#"INSERT INTO company_principal_tokens
           (company_id,principal,token_hash,created_by,principal_kind,principal_id,expires_at)
           VALUES($1,'extension-admin',$2,'extension-admin','company_agent',$3,now()+interval '1 hour')"#,
    )
    .bind(company_id)
    .bind(work_package_governance::hash_principal_token(token))
    .bind(agent_id)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO company_delegations
           (company_id,grantor,grantee,action_scope,expires_at,
            grantor_kind,grantor_id,grantee_kind,grantee_id)
           VALUES($1,'extension-admin','extension-admin','company_os:extensions',
                  now()+interval '1 hour','company_agent',$2,'company_agent',$2)"#,
    )
    .bind(company_id)
    .bind(agent_id)
    .execute(&pool)
    .await
    .unwrap();

    let manifest = json!({
        "extension_id": "com.acme.invoice-helper",
        "version": "1.0.0",
        "publisher": "Acme Finance",
        "capabilities": ["company.tasks.read"]
    });
    let hash = extension_trust::canonical_manifest_hash(&manifest);
    let staged =
        extension_trust::register_extension(&pool, company_id, &manifest, &hash, false, &[])
            .await
            .unwrap();

    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-extension-lifecycle-http"),
        Some(pool.clone()),
    );
    let uri =
        format!("/api/company/companies/{company_id}/extensions/com.acme.invoice-helper/lifecycle");
    let request = |action: &str, epoch: i64, principal: Option<&str>| {
        let mut builder = Request::builder()
            .method(Method::POST)
            .uri(&uri)
            .header("content-type", "application/json");
        if let Some(principal) = principal {
            builder = builder.header(work_package_governance::PRINCIPAL_TOKEN_HEADER, principal);
        }
        builder
            .body(Body::from(
                json!({
                    "version": "1.0.0",
                    "action": action,
                    "expectedGenerationEpoch": epoch,
                })
                .to_string(),
            ))
            .unwrap()
    };

    let app = extension_registry::router().with_state(state);
    let denied = app
        .clone()
        .oneshot(request("review", staged.generation_epoch, None))
        .await
        .unwrap();
    assert_eq!(denied.status(), StatusCode::UNAUTHORIZED);

    let reviewed = app
        .clone()
        .oneshot(request("review", staged.generation_epoch, Some(token)))
        .await
        .unwrap();
    assert_eq!(reviewed.status(), StatusCode::OK);
    let reviewed_body: Value = serde_json::from_slice(
        &axum::body::to_bytes(reviewed.into_body(), usize::MAX)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(reviewed_body["extension"]["status"], "reviewed");
    assert_eq!(
        reviewed_body["extension"]["generationEpoch"],
        staged.generation_epoch + 1
    );

    let stale = app
        .clone()
        .oneshot(request("enable", staged.generation_epoch, Some(token)))
        .await
        .unwrap();
    assert_eq!(stale.status(), StatusCode::CONFLICT);

    let enabled = app
        .oneshot(request("enable", staged.generation_epoch + 1, Some(token)))
        .await
        .unwrap();
    assert_eq!(enabled.status(), StatusCode::OK);
    let enabled_body: Value = serde_json::from_slice(
        &axum::body::to_bytes(enabled.into_body(), usize::MAX)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(enabled_body["extension"]["status"], "trusted");
    assert_eq!(
        enabled_body["extension"]["generationEpoch"],
        staged.generation_epoch + 2
    );

    let (status, generation_epoch, acknowledged_by): (String, i64, Option<String>) =
        sqlx::query_as(
            "SELECT status,generation_epoch,acknowledged_by FROM company_extensions WHERE id=$1",
        )
        .bind(staged.id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(status, "trusted");
    assert_eq!(generation_epoch, staged.generation_epoch + 2);
    assert_eq!(acknowledged_by.as_deref(), Some("extension-admin"));

    let receipts: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM governance_events WHERE company_id=$1 AND action='extension_lifecycle_transitioned' AND subject_id=$2",
    )
    .bind(company_id)
    .bind(staged.id.to_string())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(receipts, 2);
}
