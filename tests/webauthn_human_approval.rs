//! Database invariants for the WebAuthn human-approval lane.

use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

#[test]
fn payload_bound_challenges_are_unique_per_ceremony() {
    let webauthn =
        hyper_stigmergy::company_os::webauthn::build_webauthn("example.com", "https://example.com")
            .expect("WebAuthn config");
    let digest = "a".repeat(64);
    let first_id = Uuid::from_u128(1);
    let second_id = Uuid::from_u128(2);
    let (first, first_state) =
        hyper_stigmergy::company_os::webauthn::start_payload_bound_authentication(
            &webauthn,
            &[],
            &digest,
            first_id,
        )
        .expect("first challenge");
    let (second, _) = hyper_stigmergy::company_os::webauthn::start_payload_bound_authentication(
        &webauthn,
        &[],
        &digest,
        second_id,
    )
    .expect("second challenge");
    let first_challenge =
        serde_json::to_value(first.public_key.challenge).expect("first challenge serialization");
    let second_challenge =
        serde_json::to_value(second.public_key.challenge).expect("second challenge serialization");
    let state_challenge =
        serde_json::to_value(first_state).expect("state serialization")["ast"]["challenge"].clone();

    assert_eq!(first_challenge, state_challenge);
    assert_ne!(
        first_challenge, second_challenge,
        "an assertion must not replay across two ceremonies for identical approval facts"
    );
}

fn database_code(error: &sqlx::Error) -> Option<String> {
    error
        .as_database_error()
        .and_then(|database| database.code())
        .map(|code| code.into_owned())
}

async fn seed_company(pool: &PgPool, label: &str) -> Uuid {
    sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
        .bind(format!("webauthn-{label}-{}", Uuid::new_v4()))
        .fetch_one(pool)
        .await
        .expect("company")
}

#[sqlx::test(migrations = "./migrations")]
async fn webauthn_registry_and_ceremony_guards_are_fail_closed(pool: PgPool) {
    let company_id = seed_company(&pool, "guards").await;
    let key: (Uuid, String) = sqlx::query_as(
        "INSERT INTO company_signing_keys(
             company_id,principal,principal_kind,algorithm,public_key_base64,key_id,created_by,
             verification_scheme
         ) VALUES($1,'owner','human','es256','ZXMyNTYtZGVy','webauthn-test-key','owner','webauthn')
         RETURNING id,key_id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("ES256 signing key");
    assert_eq!(key.1, "webauthn-test-key");
    let change_scheme =
        sqlx::query("UPDATE company_signing_keys SET verification_scheme='detached' WHERE id=$1")
            .bind(key.0)
            .execute(&pool)
            .await
            .expect_err("verification scheme must be immutable");
    assert_eq!(database_code(&change_scheme).as_deref(), Some("23514"));

    let credential_id = "credential-guards";
    sqlx::query(
        "INSERT INTO company_webauthn_credentials(
             company_id,signing_key_id,principal,user_unique_id,credential_id,passkey
         ) VALUES($1,$2,'owner',$3,$4,$5)",
    )
    .bind(company_id)
    .bind(key.0)
    .bind(Uuid::new_v4())
    .bind(credential_id)
    .bind(json!({"cred": {
        "cred_id": credential_id,
        "cred": {"type_": "ES256", "key": "test-public-key"},
        "counter": 0,
        "backup_eligible": false,
        "backup_state": false
    }}))
    .execute(&pool)
    .await
    .expect("credential bound to ES256 key");

    let delete_credential =
        sqlx::query("DELETE FROM company_webauthn_credentials WHERE credential_id=$1")
            .bind(credential_id)
            .execute(&pool)
            .await
            .expect_err("credential deletion must be forbidden");
    assert_eq!(database_code(&delete_credential).as_deref(), Some("23514"));

    sqlx::query(
        "UPDATE company_webauthn_credentials
            SET passkey=jsonb_set(passkey,'{cred,counter}','1'::jsonb),counter=1
          WHERE credential_id=$1",
    )
    .bind(credential_id)
    .execute(&pool)
    .await
    .expect("credential counter may advance with serialized state");

    let replace_public_key = sqlx::query(
        "UPDATE company_webauthn_credentials
            SET passkey=jsonb_set(passkey,'{cred,cred}',jsonb_build_object('type_','ES256','key','replacement'))
          WHERE credential_id=$1",
    )
    .bind(credential_id)
    .execute(&pool)
    .await
    .expect_err("credential public key must be immutable");
    assert_eq!(database_code(&replace_public_key).as_deref(), Some("23514"));

    let regress_counter = sqlx::query(
        "UPDATE company_webauthn_credentials
            SET passkey=jsonb_set(passkey,'{cred,counter}','0'::jsonb),counter=0
          WHERE credential_id=$1",
    )
    .bind(credential_id)
    .execute(&pool)
    .await
    .expect_err("credential counter must not regress");
    assert_eq!(database_code(&regress_counter).as_deref(), Some("23514"));

    let bad_algorithm = sqlx::query(
        "INSERT INTO company_signing_keys(
             company_id,principal,principal_kind,algorithm,public_key_base64,key_id,created_by
         ) VALUES($1,'owner','human','rsa','cnNh','webauthn-rsa-key','owner')",
    )
    .bind(company_id)
    .execute(&pool)
    .await
    .expect_err("unsupported signing-key algorithm must be forbidden");
    assert_eq!(database_code(&bad_algorithm).as_deref(), Some("23514"));

    let registration_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_webauthn_ceremonies(
             company_id,principal,user_unique_id,kind,challenge,state,rp_id,origin,expires_at,created_by
         ) VALUES($1,'owner',$2,'registration','challenge',$3,'example.com',
                  'https://example.com',now()+interval '5 minutes','owner')
         RETURNING id",
    )
    .bind(company_id)
    .bind(Uuid::new_v4())
    .bind(json!({"rs": {}}))
    .fetch_one(&pool)
    .await
    .expect("registration ceremony");
    sqlx::query("UPDATE company_webauthn_ceremonies SET consumed_at=now() WHERE id=$1")
        .bind(registration_id)
        .execute(&pool)
        .await
        .expect("consume registration ceremony once");
    let consume_again =
        sqlx::query("UPDATE company_webauthn_ceremonies SET consumed_at=now() WHERE id=$1")
            .bind(registration_id)
            .execute(&pool)
            .await
            .expect_err("a consumed ceremony must not be consumed again");
    assert_eq!(database_code(&consume_again).as_deref(), Some("23514"));

    let half_assertion = sqlx::query(
        "INSERT INTO hitl_override_events(
             company_id,user_ref,action_kind,os_decision,human_override,direction,context,
             webauthn_key_id
         ) VALUES($1,'owner','tool_execution','pause','confirmed','toward_auto','{}','webauthn-test-key')",
    )
    .bind(company_id)
    .execute(&pool)
    .await
    .expect_err("WebAuthn attribution columns must be all-or-none");
    assert_eq!(database_code(&half_assertion).as_deref(), Some("23514"));

    let unlinked_assertion = sqlx::query(
        "INSERT INTO hitl_override_events(
             company_id,user_ref,action_kind,os_decision,human_override,direction,context,
             webauthn_key_id,webauthn_credential_id,webauthn_counter,webauthn_ceremony_id,
             webauthn_payload_digest,webauthn_response
         ) VALUES($1,'owner','tool_execution','pause','confirmed','toward_auto','{}',$2,$3,1,$4,'digest','{}')",
    )
    .bind(company_id)
    .bind("webauthn-test-key")
    .bind(credential_id)
    .bind(Uuid::new_v4())
    .execute(&pool)
    .await
    .expect_err("WebAuthn attribution must reference a durable ceremony");
    assert_eq!(database_code(&unlinked_assertion).as_deref(), Some("23503"));

    let authentication_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_webauthn_ceremonies(
             company_id,principal,user_unique_id,kind,payload_digest,challenge,state,
             rp_id,origin,expires_at,created_by,consumed_at
         ) VALUES($1,'owner',$2,'authentication','digest','challenge',$3,
                  'example.com','https://example.com',now()+interval '5 minutes','owner',now())
         RETURNING id",
    )
    .bind(company_id)
    .bind(Uuid::new_v4())
    .bind(json!({"ast": {"challenge": "challenge"}}))
    .fetch_one(&pool)
    .await
    .expect("consumed authentication ceremony");

    sqlx::query(
        "INSERT INTO hitl_override_events(
             company_id,user_ref,action_kind,os_decision,human_override,direction,context,
             webauthn_key_id,webauthn_credential_id,webauthn_counter,webauthn_ceremony_id,
             webauthn_payload_digest,webauthn_response
         ) VALUES($1,'owner','tool_execution','pause','confirmed','toward_auto','{}',$2,$3,1,$4,'digest',$5)",
    )
    .bind(company_id)
    .bind("webauthn-test-key")
    .bind(credential_id)
    .bind(authentication_id)
    .bind(json!({"id": credential_id, "response": {"clientDataJSON": "evidence"}}))
    .execute(&pool)
    .await
    .expect("complete WebAuthn evidence linked to a consumed ceremony");
}
