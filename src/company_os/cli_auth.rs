//! Short-lived access and rotating refresh lifecycle for browser-authorized CLI principals.

use axum::{extract::State, http::StatusCode, routing::post, Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::Row;
use uuid::Uuid;

use crate::console::ConsoleState;

use super::work_package_governance::{
    hash_principal_token, mint_principal_token, verify_principal_token_read_only_tx,
};
use super::{db_err, no_db};

const ACCESS_HOURS: i64 = 1;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RefreshBody {
    company_id: Uuid,
    refresh_token: String,
}

pub(super) fn router() -> Router<ConsoleState> {
    Router::new()
        .route("/api/company/cli-auth/refresh", post(refresh))
        .route("/api/company/cli-auth/session", post(status))
        .route("/api/company/cli-auth/revoke", post(revoke))
}

fn bad_request(message: &str) -> (StatusCode, Json<Value>) {
    (
        StatusCode::BAD_REQUEST,
        Json(json!({ "code":"cli_refresh_invalid", "error": message })),
    )
}

async fn resolve_cli_principal(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    token: &str,
) -> Result<(Uuid, Uuid, String, String, Vec<String>), (StatusCode, Json<Value>)> {
    if token.len() < 32 || token.len() > 512 {
        return Err(bad_request("invalid CLI refresh credential"));
    }
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut **tx)
        .await
        .map_err(|error| db_err("cli auth tenant context", error))?;
    let Some((token_id, principal)) = verify_principal_token_read_only_tx(tx, company_id, token)
        .await
        .map_err(|error| db_err("cli auth principal verification", error))?
    else {
        return Err((
            StatusCode::UNAUTHORIZED,
            Json(
                json!({ "code":"cli_refresh_unauthorized", "error": "invalid, expired, or revoked CLI refresh credential" }),
            ),
        ));
    };
    let identity = sqlx::query(
        r#"SELECT agent.id, company.slug
             FROM company_principal_tokens token
             JOIN company_cli_refresh_credentials refresh
               ON refresh.company_id=token.company_id AND refresh.token_id=token.id
              AND refresh.agent_id=token.principal_id
             JOIN company_agents agent
               ON agent.company_id=token.company_id
              AND agent.id=token.principal_id
              AND token.principal_kind='company_agent'
              AND agent.status='active'
              AND agent.role='worker'
              AND agent.adapter_type='companyos-cli'
             JOIN companies company ON company.id=token.company_id
            WHERE token.company_id=$1 AND token.id=$2
              AND agent.name=$3 AND agent.name LIKE 'companyos-cli-%'"#,
    )
    .bind(company_id)
    .bind(token_id)
    .bind(&principal)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|error| db_err("cli auth isolated principal", error))?
    .ok_or_else(|| {
        (
            StatusCode::FORBIDDEN,
            Json(json!({ "code":"cli_refresh_wrong_type", "error": "credential is not a CLI refresh credential for an isolated Company OS session" })),
        )
    })?;
    let agent_id = identity.get::<Uuid, _>("id");
    let company_slug = identity.get::<String, _>("slug");
    let scopes = sqlx::query_scalar::<_, String>(
        r#"SELECT DISTINCT delegation.action_scope
             FROM company_delegations delegation
             JOIN LATERAL company_active_delegation_read(
                 $1,$3,delegation.action_scope
             ) effective ON effective.id=delegation.id
            WHERE delegation.company_id=$1
              AND delegation.grantee_kind='company_agent'
              AND delegation.grantee_id=$2
              AND delegation.status='active'
            ORDER BY delegation.action_scope"#,
    )
    .bind(company_id)
    .bind(agent_id)
    .bind(&principal)
    .fetch_all(&mut **tx)
    .await
    .map_err(|error| db_err("cli auth scopes", error))?;
    if scopes.is_empty() {
        return Err((
            StatusCode::FORBIDDEN,
            Json(
                json!({ "code":"cli_refresh_no_effective_scope", "error": "CLI session has no active delegated scopes" }),
            ),
        ));
    }
    Ok((token_id, agent_id, principal, company_slug, scopes))
}

async fn status(
    State(st): State<ConsoleState>,
    Json(body): Json<RefreshBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| db_err("cli auth status", error))?;
    let (_, agent_id, principal, company_slug, scopes) =
        resolve_cli_principal(&mut tx, body.company_id, body.refresh_token.trim()).await?;
    let refresh_expires_at: Option<String> = sqlx::query_scalar(
        "SELECT expires_at::text FROM company_principal_tokens WHERE company_id=$1 AND token_hash=$2",
    )
    .bind(body.company_id)
    .bind(hash_principal_token(body.refresh_token.trim()))
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| db_err("cli auth status expiry", error))?
    .flatten();
    tx.commit()
        .await
        .map_err(|error| db_err("cli auth status commit", error))?;
    Ok(Json(json!({
        "authenticated": true,
        "session_id": agent_id,
        "company_id": body.company_id,
        "company_slug": company_slug,
        "principal": principal,
        "scopes": scopes,
        "refresh_expires_at": refresh_expires_at,
    })))
}

async fn refresh(
    State(st): State<ConsoleState>,
    Json(body): Json<RefreshBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let refresh_token = body.refresh_token.trim();
    let caller_hash = hash_principal_token(refresh_token);
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, body.company_id)
        .await
        .map_err(|error| db_err("cli auth refresh", error))?;
    let (refresh_id, agent_id, principal, company_slug, scopes) =
        resolve_cli_principal(&mut tx, body.company_id, refresh_token).await?;

    let old_access_ids = sqlx::query_scalar::<_, Uuid>(
        r#"SELECT id FROM company_principal_tokens
            WHERE company_id=$1 AND principal_kind='company_agent' AND principal_id=$2
              AND id<>$3 AND status='active' AND (expires_at IS NULL OR expires_at>now())
            ORDER BY created_at FOR UPDATE"#,
    )
    .bind(body.company_id)
    .bind(agent_id)
    .bind(refresh_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(|error| db_err("cli auth old access lock", error))?;
    for token_id in old_access_ids {
        let _: i64 = sqlx::query_scalar(
            "SELECT company_principal_token_revoke_authenticated($1,$2,$3,'cli_access_replaced',$4)",
        )
        .bind(body.company_id)
        .bind(token_id)
        .bind(&principal)
        .bind(&caller_hash)
        .fetch_one(&mut *tx)
        .await
        .map_err(|error| db_err("cli auth old access revoke", error))?;
    }

    let access_token = mint_principal_token();
    let access = sqlx::query(
        "SELECT id, expires_at FROM company_principal_token_issue_authenticated($1,$2,$3,$4,$2,'company_agent',$5,$6)",
    )
    .bind(body.company_id)
    .bind(&principal)
    .bind(hash_principal_token(&access_token))
    .bind(ACCESS_HOURS)
    .bind(agent_id)
    .bind(&caller_hash)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| db_err("cli auth access issue", error))?;

    let new_refresh_token = mint_principal_token();
    let rotated = sqlx::query(
        "SELECT id, expires_at FROM company_principal_token_rotate_authenticated($1,$2,$3,$4,$5)",
    )
    .bind(body.company_id)
    .bind(refresh_id)
    .bind(hash_principal_token(&new_refresh_token))
    .bind(&principal)
    .bind(&caller_hash)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| db_err("cli auth refresh rotation", error))?;
    sqlx::query("SELECT company_cli_refresh_mark_rotated($1,$2,$3)")
        .bind(body.company_id)
        .bind(refresh_id)
        .bind(rotated.get::<Uuid, _>("id"))
        .execute(&mut *tx)
        .await
        .map_err(|error| db_err("cli auth refresh classification", error))?;
    tx.commit()
        .await
        .map_err(|error| db_err("cli auth refresh commit", error))?;

    Ok(Json(json!({
        "token_type": "Bearer",
        "access_token": access_token,
        "expires_in": ACCESS_HOURS * 3600,
        "access_expires_at": access.get::<Option<String>, _>("expires_at"),
        "refresh_token": new_refresh_token,
        "refresh_expires_at": rotated.get::<Option<String>, _>("expires_at"),
        "session_id": agent_id,
        "company_id": body.company_id,
        "company_slug": company_slug,
        "principal": principal,
        "scopes": scopes,
    })))
}

async fn revoke(
    State(st): State<ConsoleState>,
    Json(body): Json<RefreshBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let refresh_token = body.refresh_token.trim();
    let caller_hash = hash_principal_token(refresh_token);
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, body.company_id)
        .await
        .map_err(|error| db_err("cli auth revoke", error))?;
    let (refresh_id, agent_id, principal, _, _) =
        resolve_cli_principal(&mut tx, body.company_id, refresh_token).await?;
    let mut token_ids = sqlx::query_scalar::<_, Uuid>(
        r#"SELECT id FROM company_principal_tokens
            WHERE company_id=$1 AND principal_kind='company_agent' AND principal_id=$2
              AND status='active' AND (expires_at IS NULL OR expires_at>now())
            ORDER BY (id=$3), created_at FOR UPDATE"#,
    )
    .bind(body.company_id)
    .bind(agent_id)
    .bind(refresh_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(|error| db_err("cli auth revoke lock", error))?;
    token_ids.sort_by_key(|id| *id == refresh_id);
    for token_id in token_ids {
        let _: i64 = sqlx::query_scalar(
            "SELECT company_principal_token_revoke_authenticated($1,$2,$3,'cli_logout',$4)",
        )
        .bind(body.company_id)
        .bind(token_id)
        .bind(&principal)
        .bind(&caller_hash)
        .fetch_one(&mut *tx)
        .await
        .map_err(|error| db_err("cli auth token revoke", error))?;
    }
    sqlx::query("UPDATE company_agents SET status='inactive',updated_at=now() WHERE company_id=$1 AND id=$2")
        .bind(body.company_id)
        .bind(agent_id)
        .execute(&mut *tx)
        .await
        .map_err(|error| db_err("cli auth principal retire", error))?;
    tx.commit()
        .await
        .map_err(|error| db_err("cli auth revoke commit", error))?;
    Ok(Json(json!({ "revoked": true, "session_id": agent_id })))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct SeededCliSession {
        company_id: Uuid,
        other_company_id: Uuid,
        agent_id: Uuid,
        refresh_id: Uuid,
        refresh_token: String,
        access_token: String,
        access_id: Uuid,
        owner_token_id: Uuid,
        state: ConsoleState,
    }

    async fn seed_cli_session(pool: &sqlx::PgPool, slug: &str) -> SeededCliSession {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES($1,$2) RETURNING id",
        )
        .bind(slug)
        .bind(format!("{slug} company"))
        .fetch_one(pool)
        .await
        .expect("seed CLI company");
        let other_company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES($1,$2) RETURNING id",
        )
        .bind(format!("{slug}-other"))
        .bind(format!("{slug} other company"))
        .fetch_one(pool)
        .await
        .expect("seed other company");
        let owner_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'owner','owner','active') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .expect("seed CLI owner");
        let agent_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status,adapter_type,adapter_config) VALUES($1,$2,'worker','active','companyos-cli',$3) RETURNING id",
        )
        .bind(company_id)
        .bind(format!("companyos-cli-{slug}"))
        .bind(json!({ "ephemeral_session": true }))
        .fetch_one(pool)
        .await
        .expect("seed isolated CLI principal");
        sqlx::query(
            r#"INSERT INTO company_delegations
               (company_id,grantor,grantee,action_scope,expires_at,
                grantor_kind,grantor_id,grantee_kind,grantee_id)
               VALUES($1,'owner',$2,'company_os:tasks',now()+interval '90 days',
                      'company_agent',$3,'company_agent',$4)"#,
        )
        .bind(company_id)
        .bind(format!("companyos-cli-{slug}"))
        .bind(owner_id)
        .bind(agent_id)
        .execute(pool)
        .await
        .expect("seed CLI scope");

        let refresh_token = format!("hsmp_cli_refresh_{slug}_{}", "r".repeat(48));
        let refresh_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_principal_tokens
               (company_id,principal,token_hash,status,expires_at,created_by,principal_kind,principal_id)
               VALUES($1,$2,$3,'active',now()+interval '90 days','owner','company_agent',$4)
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(format!("companyos-cli-{slug}"))
        .bind(hash_principal_token(&refresh_token))
        .bind(agent_id)
        .fetch_one(pool)
        .await
        .expect("seed CLI refresh token");
        sqlx::query("INSERT INTO company_cli_refresh_credentials(company_id,token_id,agent_id) VALUES($1,$2,$3)")
            .bind(company_id)
            .bind(refresh_id)
            .bind(agent_id)
            .execute(pool)
            .await
            .expect("classify seeded refresh token");
        let access_token = format!("hsmp_cli_access_{slug}_{}", "a".repeat(48));
        let access_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_principal_tokens
               (company_id,principal,token_hash,status,expires_at,created_by,principal_kind,principal_id)
               VALUES($1,$2,$3,'active',now()+interval '1 hour','owner','company_agent',$4)
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(format!("companyos-cli-{slug}"))
        .bind(hash_principal_token(&access_token))
        .bind(agent_id)
        .fetch_one(pool)
        .await
        .expect("seed CLI access token");
        let owner_token_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_principal_tokens
               (company_id,principal,token_hash,status,expires_at,created_by,principal_kind,principal_id)
               VALUES($1,'owner',$2,'active',now()+interval '90 days','owner','company_agent',$3)
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(hash_principal_token(&format!(
            "hsmp_cli_owner_{slug}_{}",
            "o".repeat(48)
        )))
        .bind(owner_id)
        .fetch_one(pool)
        .await
        .expect("seed unrelated owner token");

        SeededCliSession {
            company_id,
            other_company_id,
            agent_id,
            refresh_id,
            refresh_token,
            access_token,
            access_id,
            owner_token_id,
            state: ConsoleState::new(
                std::path::PathBuf::from(format!("/tmp/{slug}")),
                Some(pool.clone()),
            ),
        }
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn refresh_rotates_once_and_preserves_company_scope(pool: sqlx::PgPool) {
        let seeded = seed_cli_session(&pool, "cli-refresh").await;
        let refreshed = refresh(
            State(seeded.state.clone()),
            Json(RefreshBody {
                company_id: seeded.company_id,
                refresh_token: seeded.refresh_token.clone(),
            }),
        )
        .await
        .expect("refresh succeeds")
        .0;
        assert_eq!(refreshed["expires_in"], 3600);
        assert_eq!(refreshed["company_id"], json!(seeded.company_id));
        assert_eq!(refreshed["scopes"], json!(["company_os:tasks"]));
        let rotated = refreshed["refresh_token"]
            .as_str()
            .expect("rotated refresh returned")
            .to_string();
        assert_ne!(rotated, seeded.refresh_token);

        let old_status = status(
            State(seeded.state.clone()),
            Json(RefreshBody {
                company_id: seeded.company_id,
                refresh_token: seeded.refresh_token,
            }),
        )
        .await
        .expect_err("rotated refresh is single use");
        assert_eq!(old_status.0, StatusCode::UNAUTHORIZED);

        let current = status(
            State(seeded.state.clone()),
            Json(RefreshBody {
                company_id: seeded.company_id,
                refresh_token: rotated.clone(),
            }),
        )
        .await
        .expect("rotated refresh remains active")
        .0;
        assert_eq!(current["scopes"], json!(["company_os:tasks"]));

        let cross_tenant = status(
            State(seeded.state.clone()),
            Json(RefreshBody {
                company_id: seeded.other_company_id,
                refresh_token: rotated.clone(),
            }),
        )
        .await
        .expect_err("refresh cannot cross company boundary");
        assert_eq!(cross_tenant.0, StatusCode::UNAUTHORIZED);

        let (old_refresh_status, old_access_status): (String, String) = sqlx::query_as(
            "SELECT r.status,a.status FROM company_principal_tokens r JOIN company_principal_tokens a ON a.id=$2 WHERE r.id=$1",
        )
        .bind(seeded.refresh_id)
        .bind(seeded.access_id)
        .fetch_one(&pool)
        .await
        .expect("read replaced token states");
        assert_eq!(old_refresh_status, "revoked");
        assert_eq!(old_access_status, "revoked");
        let rotated_from: Option<Uuid> = sqlx::query_scalar(
            "SELECT rotated_from FROM company_principal_tokens WHERE company_id=$1 AND token_hash=$2",
        )
        .bind(seeded.company_id)
        .bind(hash_principal_token(&rotated))
        .fetch_one(&pool)
        .await
        .expect("read rotated token lineage");
        assert_eq!(rotated_from, Some(seeded.refresh_id));
        let classified: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM company_cli_refresh_credentials WHERE company_id=$1 AND token_id=(SELECT id FROM company_principal_tokens WHERE token_hash=$2))",
        )
        .bind(seeded.company_id)
        .bind(hash_principal_token(&rotated))
        .fetch_one(&pool)
        .await
        .expect("read rotated refresh classification");
        assert!(
            classified,
            "rotated credential must retain its refresh class"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn access_credential_cannot_status_refresh_or_revoke(pool: sqlx::PgPool) {
        let seeded = seed_cli_session(&pool, "cli-access-not-refresh").await;
        let request = || RefreshBody {
            company_id: seeded.company_id,
            refresh_token: seeded.access_token.clone(),
        };
        for denied in [
            status(State(seeded.state.clone()), Json(request())).await,
            refresh(State(seeded.state.clone()), Json(request())).await,
            revoke(State(seeded.state.clone()), Json(request())).await,
        ] {
            assert_eq!(
                denied.expect_err("access token cannot act as refresh").0,
                StatusCode::FORBIDDEN
            );
        }
        let active: String =
            sqlx::query_scalar("SELECT status FROM company_principal_tokens WHERE id=$1")
                .bind(seeded.refresh_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(
            active, "active",
            "failed refresh attempts must not revoke the real session"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn logout_revokes_only_the_isolated_cli_session(pool: sqlx::PgPool) {
        let seeded = seed_cli_session(&pool, "cli-logout").await;
        let revoked = revoke(
            State(seeded.state.clone()),
            Json(RefreshBody {
                company_id: seeded.company_id,
                refresh_token: seeded.refresh_token.clone(),
            }),
        )
        .await
        .expect("logout succeeds")
        .0;
        assert_eq!(revoked["revoked"], true);
        assert_eq!(revoked["session_id"], json!(seeded.agent_id));

        let after_logout = status(
            State(seeded.state),
            Json(RefreshBody {
                company_id: seeded.company_id,
                refresh_token: seeded.refresh_token,
            }),
        )
        .await
        .expect_err("logged-out refresh is rejected");
        assert_eq!(after_logout.0, StatusCode::UNAUTHORIZED);

        let active_cli_tokens: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM company_principal_tokens WHERE company_id=$1 AND principal_id=$2 AND status='active'",
        )
        .bind(seeded.company_id)
        .bind(seeded.agent_id)
        .fetch_one(&pool)
        .await
        .expect("count active CLI tokens");
        assert_eq!(active_cli_tokens, 0);
        let agent_status: String =
            sqlx::query_scalar("SELECT status FROM company_agents WHERE id=$1")
                .bind(seeded.agent_id)
                .fetch_one(&pool)
                .await
                .expect("read retired CLI principal");
        assert_eq!(agent_status, "inactive");
        let owner_token_status: String =
            sqlx::query_scalar("SELECT status FROM company_principal_tokens WHERE id=$1")
                .bind(seeded.owner_token_id)
                .fetch_one(&pool)
                .await
                .expect("read unrelated owner token");
        assert_eq!(owner_token_status, "active");
    }
}
