/// A legitimate retry — same credential, same key, same label — must converge on the one
/// registered identity rather than minting a second attempt.
#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn legitimate_retry_preserves_exactly_one_registered_identity(pool: PgPool) {
    let (state, company_id, operation_id, headers) =
        executor_lane(&pool, "bead-outbox-retry-identity").await;
    let body = || BeginBody {
        execution_key: "identity-retry-attempt".into(),
        executor_version: "v1".into(),
    };
    let first = post_begin(
        State(state.clone()),
        Path((company_id, operation_id)),
        headers.clone(),
        Json(body()),
    )
    .await
    .unwrap()
    .0;
    let replay = post_begin(
        State(state),
        Path((company_id, operation_id)),
        headers,
        Json(body()),
    )
    .await
    .unwrap()
    .0;
    assert_eq!(first["attempt"]["id"], replay["attempt"]["id"]);
    assert_eq!(replay["attempt"]["executor_identity"], "owner");
    let attempts: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_bead_outbox_attempts WHERE operation_id=$1",
    )
    .bind(operation_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(attempts, 1, "a retry must not mint a second attempt");
}

/// The executor header alone is not authority: identity comes from a registered principal, so
/// revoking or expiring that principal must close the lane even though the executor credential
/// still verifies. Both are checked, because they fail through different columns.
#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn revoked_principal_cannot_begin_an_attempt(pool: PgPool) {
    for (slug, invalidate) in [
        (
            "bead-outbox-revoked-principal",
            "UPDATE company_principal_tokens SET status='revoked', revoked_at=now() WHERE company_id=$1",
        ),
        (
            "bead-outbox-expired-principal",
            "UPDATE company_principal_tokens SET expires_at=now() - interval '1 hour' WHERE company_id=$1",
        ),
    ] {
        revoked_or_expired_principal_is_refused(&pool, slug, invalidate).await;
    }
}

async fn revoked_or_expired_principal_is_refused(pool: &PgPool, slug: &str, invalidate: &str) {
    let (state, company_id, operation_id, headers) = executor_lane(pool, slug).await;
    sqlx::query(invalidate)
        .bind(company_id)
        .execute(pool)
        .await
        .unwrap();
    let refused = post_begin(
        State(state),
        Path((company_id, operation_id)),
        headers,
        Json(BeginBody {
            execution_key: "revoked-attempt".into(),
            executor_version: "v1".into(),
        }),
    )
    .await
    .unwrap_err();
    assert_eq!(
        refused.0,
        StatusCode::UNAUTHORIZED,
        "{slug} must be refused"
    );
    let attempts: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_bead_outbox_attempts WHERE operation_id=$1",
    )
    .bind(operation_id)
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(attempts, 0, "{slug} must leave no attempt");
}
