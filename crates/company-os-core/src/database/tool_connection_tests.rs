use super::{connect_read_only_tool, connect_runtime_tool};
use sqlx::{ConnectOptions, PgPool};
use uuid::Uuid;

/// Connect as each tool helper does and report the role and time limits the
/// session ended up with.
async fn session(pool: anyhow::Result<PgPool>) -> anyhow::Result<(String, String, String)> {
    let pool = pool?;
    let row = sqlx::query_as(
        "SELECT current_user::text, current_setting('statement_timeout'),
                current_setting('idle_in_transaction_session_timeout')",
    )
    .fetch_one(&pool)
    .await;
    pool.close().await;
    Ok(row?)
}

#[sqlx::test]
async fn tools_take_only_the_role_their_login_was_granted(admin: PgPool) {
    // Roles live at cluster scope, outside SQLx's per-test database cleanup, so
    // collect every result and drop the login before asserting.
    let login = format!("tool_runtime_{}", Uuid::new_v4().simple());
    let password = Uuid::new_v4().simple().to_string();
    sqlx::raw_sql(&format!(
        "CREATE ROLE {login} LOGIN PASSWORD '{password}' NOINHERIT;
         GRANT hsm_company_runtime TO {login} WITH INHERIT FALSE, SET TRUE;"
    ))
    .execute(&admin)
    .await
    .expect("create isolated runtime login");
    let url = admin
        .connect_options()
        .as_ref()
        .clone()
        .username(&login)
        .password(&password)
        .to_url_lossy();

    let runtime = session(connect_runtime_tool(url.as_str(), 1).await).await;
    let read_only = session(connect_read_only_tool(url.as_str(), 1).await).await;
    sqlx::query(&format!("DROP ROLE {login}"))
        .execute(&admin)
        .await
        .expect("remove isolated runtime login");

    assert_eq!(
        runtime.expect("the runtime login takes the runtime role"),
        ("hsm_company_runtime".into(), "0".into(), "1min".into()),
        "tools run as the runtime role with no statement limit"
    );
    let error = read_only.expect_err("a runtime login must not pass as read-only");
    assert!(
        error.to_string().contains("unexpected recursive authority"),
        "unexpected error: {error}"
    );
}
