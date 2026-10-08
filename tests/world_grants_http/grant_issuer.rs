use super::*;

#[sqlx::test(migrations = "./migrations")]
async fn natural_issuer_token_expiry_preserves_grant_but_revocation_stops_it(pool: PgPool) {
    let _lock = ENV_LOCK.lock().await;
    let _environment = TransportEnvironment::new();
    let f = Fixture::new(pool).await;
    let grant = f.grant("put!", 2, 2, 3600).await;
    sqlx::query("UPDATE company_principal_tokens SET expires_at=clock_timestamp()-interval '1 second' WHERE company_id=$1 AND token_hash=$2")
        .bind(f.company).bind(hash_principal_token(&f.owner_token)).execute(&f.pool).await.unwrap();
    f.ok(
        &f.agent_token,
        "calls",
        json!({"name":"put!","args":["safe/natural",1]}),
    )
    .await;
    assert_eq!(f.value("safe/natural").await, Some(json!(1)));
    assert_eq!(f.budgets(grant).await, (1, 1));
    let (status, receipt) = f.request(&f.owner_token, "grants", json!({"agent_id":f.agent,"name":"put!","key_prefix":"safe/","ttl_seconds":3600,"call_budget":1,"write_budget":1})).await;
    assert!(
        !status.is_success(),
        "expired credential issued new authority: {receipt}"
    );
    sqlx::query("UPDATE company_principal_tokens SET status='revoked',revoked_at=clock_timestamp() WHERE company_id=$1 AND token_hash=$2")
        .bind(f.company).bind(hash_principal_token(&f.owner_token)).execute(&f.pool).await.unwrap();
    assert_lapsed(&f, grant, "safe/revoked").await;
}

#[sqlx::test(migrations = "./migrations")]
async fn issuer_membership_epoch_change_invalidates_standing_grant(pool: PgPool) {
    let _lock = ENV_LOCK.lock().await;
    let _environment = TransportEnvironment::new();
    let f = Fixture::new(pool).await;
    let grant = f.grant("put!", 1, 1, 3600).await;
    sqlx::query("UPDATE company_human_memberships SET authorization_version=authorization_version+1 WHERE company_id=$1 AND id=(SELECT principal_id FROM company_principal_tokens WHERE company_id=$1 AND token_hash=$2)")
        .bind(f.company).bind(hash_principal_token(&f.owner_token)).execute(&f.pool).await.unwrap();
    assert_lapsed(&f, grant, "safe/epoch").await;
}

#[sqlx::test(migrations = "./migrations")]
async fn issuer_device_authorization_expiry_invalidates_standing_grant(pool: PgPool) {
    let _lock = ENV_LOCK.lock().await;
    let _environment = TransportEnvironment::new();
    let f = Fixture::new(pool).await;
    let grant = f.grant("put!", 1, 1, 3600).await;
    sqlx::query("UPDATE company_device_authorizations SET expires_at=clock_timestamp()-interval '1 second' WHERE company_id=$1 AND id=(SELECT device_authorization_id FROM company_principal_tokens WHERE company_id=$1 AND token_hash=$2)")
        .bind(f.company).bind(hash_principal_token(&f.owner_token)).execute(&f.pool).await.unwrap();
    assert_lapsed(&f, grant, "safe/device-expired").await;
}

async fn assert_lapsed(f: &Fixture, grant: Uuid, key: &str) {
    let before = f.budgets(grant).await;
    let (status, receipt) = f
        .request(
            &f.agent_token,
            "calls",
            json!({"name":"put!","args":[key,1]}),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{receipt}");
    assert_eq!(receipt["code"], "world_call_approval_required");
    assert_eq!(f.value(key).await, None);
    assert_eq!(f.budgets(grant).await, before, "lapsed issuer spent grant");
}
