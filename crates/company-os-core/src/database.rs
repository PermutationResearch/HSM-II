//! Company OS Postgres ledger bootstrap.

use crate::runtime_policy::is_production_app_env;
use sqlx::postgres::PgPoolOptions;
use sqlx::postgres::{PgConnectOptions, PgConnection};
use sqlx::{Connection, PgPool, Postgres, Transaction};
use std::str::FromStr;
use uuid::Uuid;

const RUNTIME_URL: &str = "HSM_COMPANY_OS_DATABASE_URL";
const MIGRATION_URL: &str = "HSM_COMPANY_OS_MIGRATION_DATABASE_URL";
const EXECUTOR_URL: &str = "HSM_COMPANY_OS_EXECUTOR_DATABASE_URL";
const RECONCILIATION_URL: &str = "HSM_COMPANY_OS_RECONCILIATION_DATABASE_URL";
const READ_ONLY_URL: &str = "HSM_COMPANY_OS_READ_ONLY_DATABASE_URL";

/// Least-privilege Company OS connection lanes.
///
/// Every live lane uses a distinct LOGIN with exactly one capability role.
/// Missing lanes fail at startup in every environment: cloning the runtime
/// pool would advertise executor/reconciler authority that connection cannot
/// exercise and would make local behavior differ from deployment behavior.
#[derive(Clone)]
pub struct CompanyDatabasePools {
    pub runtime: PgPool,
    pub executor: PgPool,
    pub reconciliation: PgPool,
    pub read_only: PgPool,
}

/// Whether the host has configured the full role-separated lane set.
///
/// Callers that record ledger state but do not bootstrap the runtime use this
/// to tell "no Company OS database here" apart from "misconfigured": a partial
/// lane set is a configuration error for the runtime, but for a side process it
/// simply means this environment is not a ledger.
pub fn all_lane_urls_configured() -> bool {
    [RUNTIME_URL, EXECUTOR_URL, RECONCILIATION_URL, READ_ONLY_URL]
        .iter()
        .all(|name| configured_url(name).is_some())
}

/// Connect the Company OS ledger and run migrations when configured.
pub async fn connect_optional() -> anyhow::Result<Option<PgPool>> {
    let run_migrations = !matches!(
        std::env::var("HSM_COMPANY_OS_AUTO_MIGRATE")
            .unwrap_or_else(|_| "1".to_string())
            .trim()
            .to_ascii_lowercase()
            .as_str(),
        "0" | "false" | "no" | "off"
    );
    Ok(connect_optional_pools_with_migrations(run_migrations)
        .await?
        .map(|pools| pools.runtime))
}

/// Connect to Company OS Postgres and explicitly choose whether this process
/// applies ledger migrations.
pub async fn connect_optional_with_migrations(
    run_migrations: bool,
) -> anyhow::Result<Option<PgPool>> {
    Ok(connect_optional_pools_with_migrations(run_migrations)
        .await?
        .map(|pools| pools.runtime))
}

/// Connect all live Company OS database lanes.
pub async fn connect_optional_pools() -> anyhow::Result<Option<CompanyDatabasePools>> {
    let run_migrations = !matches!(
        std::env::var("HSM_COMPANY_OS_AUTO_MIGRATE")
            .unwrap_or_else(|_| "1".to_string())
            .trim()
            .to_ascii_lowercase()
            .as_str(),
        "0" | "false" | "no" | "off"
    );
    connect_optional_pools_with_migrations(run_migrations).await
}

/// Connect with the two connections SQLx migration locking/execution requires.
pub async fn connect_optional_for_migration() -> anyhow::Result<Option<PgPool>> {
    let migration_url = configured_url(MIGRATION_URL);
    let runtime_url = configured_url(RUNTIME_URL);
    if migration_url.is_none() && runtime_url.is_none() {
        return Ok(None);
    }
    let url = migration_url.ok_or_else(|| {
        anyhow::anyhow!(
            "migration requires {MIGRATION_URL}; runtime credentials are never a fallback"
        )
    })?;
    ensure_migration_target_matches_runtime(runtime_url.as_deref(), &url)?;
    let pool =
        connect_role_url(MIGRATION_URL, &url, 2, "hsm_company_migration_owner", true).await?;
    let migrator = sqlx::migrate!("../../migrations");
    guard_unpublished_migrations(&migrator, &pool).await?;
    migrator.run(&pool).await?;
    Ok(Some(pool))
}

/// Refuse to advance shared schema with a migration that is not on origin/main.
///
/// Bead hsm-vmuz. The database only ratchets forward: once a migration is
/// applied, `sqlx` refuses to start any binary whose embedded set lacks it. So a
/// lane auto-migrating from its own working tree takes down every other lane,
/// including main. Both applied and pending migrations are judged so a clean
/// binary cannot attach to a schema whose source artifact it cannot reproduce.
async fn guard_unpublished_migrations(
    migrator: &sqlx::migrate::Migrator,
    pool: &PgPool,
) -> anyhow::Result<()> {
    // A database that has never been migrated has no `_sqlx_migrations` table.
    // That is not an error here: it means nothing is applied yet, so every
    // embedded migration is pending and every one of them gets judged.
    let applied: std::collections::BTreeSet<i64> =
        sqlx::query_scalar::<_, i64>("SELECT version FROM _sqlx_migrations WHERE success")
            .fetch_all(pool)
            .await
            .unwrap_or_default()
            .into_iter()
            .collect();
    let blocked_applied = crate::migration_provenance::unpublished_applied(&applied);
    anyhow::ensure!(
        blocked_applied.is_empty(),
        "{}",
        crate::migration_provenance::refusal_message(&blocked_applied)
    );

    let pending: std::collections::BTreeSet<i64> = migrator
        .iter()
        .map(|migration| migration.version)
        .filter(|version| !applied.contains(version))
        .collect();

    let blocked = crate::migration_provenance::unpublished_pending(&pending);
    anyhow::ensure!(
        blocked.is_empty(),
        "{}",
        crate::migration_provenance::refusal_message(&blocked)
    );
    Ok(())
}

async fn connect_optional_pools_with_migrations(
    run_migrations: bool,
) -> anyhow::Result<Option<CompanyDatabasePools>> {
    let Some(runtime_url) = configured_url(RUNTIME_URL) else {
        return Ok(None);
    };

    let migration_url = configured_url(MIGRATION_URL);
    let executor_url = configured_url(EXECUTOR_URL);
    let reconciliation_url = configured_url(RECONCILIATION_URL);
    let read_only_url = configured_url(READ_ONLY_URL);

    anyhow::ensure!(
        !run_migrations || migration_url.is_some(),
        "auto-migration requires {MIGRATION_URL}; use a separately authenticated migration principal"
    );
    for (name, value) in [
        (EXECUTOR_URL, executor_url.as_ref()),
        (RECONCILIATION_URL, reconciliation_url.as_ref()),
        (READ_ONLY_URL, read_only_url.as_ref()),
    ] {
        anyhow::ensure!(value.is_some(), "role-separated Company OS requires {name}");
        anyhow::ensure!(
            value.map(String::as_str) != Some(runtime_url.as_str()),
            "{name} must use credentials distinct from {RUNTIME_URL}"
        );
    }
    if let Some(url) = migration_url.as_ref() {
        anyhow::ensure!(
            url != &runtime_url,
            "{MIGRATION_URL} must use credentials distinct from {RUNTIME_URL}"
        );
    }

    // Validate every capability lane before connecting any pool: credentials
    // differ, but all authority lanes must operate on the same ledger.
    for (name, url) in [
        (EXECUTOR_URL, executor_url.as_deref()),
        (RECONCILIATION_URL, reconciliation_url.as_deref()),
        (READ_ONLY_URL, read_only_url.as_deref()),
    ] {
        ensure_lane_target_matches_runtime(&runtime_url, name, url.expect("lane URL checked"))?;
    }

    if let Some(url) = migration_url.as_deref() {
        ensure_migration_target_matches_runtime(Some(&runtime_url), url)?;
        let migration_pool = connect_role_url(
            MIGRATION_URL,
            url,
            2,
            "hsm_company_migration_owner",
            run_migrations,
        )
        .await?;
        let migrator = sqlx::migrate!("../../migrations");
        // Judge provenance even when startup is not applying migrations: a
        // clean binary must not serve a schema whose applied source it cannot
        // reproduce. When applying, this check still runs before `migrator.run`.
        guard_unpublished_migrations(&migrator, &migration_pool).await?;
        if run_migrations {
            migrator.run(&migration_pool).await?;
        }
        migration_pool.close().await;
    }

    let runtime = connect_role_url(
        RUNTIME_URL,
        &runtime_url,
        max_connections("HSM_COMPANY_OS_DB_MAX_CONNECTIONS", 20),
        "hsm_company_runtime",
        false,
    )
    .await?;
    let executor = connect_role_url(
        EXECUTOR_URL,
        executor_url
            .as_deref()
            .expect("executor URL checked before connecting"),
        max_connections("HSM_COMPANY_OS_EXECUTOR_DB_MAX_CONNECTIONS", 4),
        "hsm_company_executor",
        false,
    )
    .await?;
    let reconciliation = connect_role_url(
        RECONCILIATION_URL,
        reconciliation_url
            .as_deref()
            .expect("reconciliation URL checked before connecting"),
        max_connections("HSM_COMPANY_OS_RECONCILIATION_DB_MAX_CONNECTIONS", 4),
        "hsm_company_reconciler",
        false,
    )
    .await?;
    let read_only = connect_role_url(
        READ_ONLY_URL,
        read_only_url
            .as_deref()
            .expect("read-only URL checked before connecting"),
        max_connections("HSM_COMPANY_OS_READ_ONLY_DB_MAX_CONNECTIONS", 10),
        "hsm_company_readonly",
        false,
    )
    .await?;

    let principals = [
        connected_session_user(&runtime).await?,
        connected_session_user(&executor).await?,
        connected_session_user(&reconciliation).await?,
        connected_session_user(&read_only).await?,
    ];
    for left in 0..principals.len() {
        for right in (left + 1)..principals.len() {
            anyhow::ensure!(
                principals[left] != principals[right],
                "database lane LOGIN principals must be pairwise distinct (duplicate: {})",
                principals[left]
            );
        }
    }

    Ok(Some(CompanyDatabasePools {
        runtime,
        executor,
        reconciliation,
        read_only,
    }))
}

fn configured_url(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

#[derive(Debug, Eq, PartialEq)]
struct DatabaseTarget {
    host: String,
    port: u16,
    database: String,
}

fn database_target(name: &str, url: &str) -> anyhow::Result<DatabaseTarget> {
    anyhow::ensure!(
        url.starts_with("postgres://") || url.starts_with("postgresql://"),
        "{name} must be a PostgreSQL URL"
    );
    let options = PgConnectOptions::from_str(url)
        .map_err(|_| anyhow::anyhow!("{name} must be a valid PostgreSQL URL"))?;
    let database = options
        .get_database()
        .filter(|database| !database.is_empty())
        .ok_or_else(|| anyhow::anyhow!("{name} must name an explicit database"))?;
    Ok(DatabaseTarget {
        host: options.get_host().to_string(),
        port: options.get_port(),
        database: database.to_string(),
    })
}

fn ensure_lane_target_matches_runtime(
    runtime_url: &str,
    name: &str,
    url: &str,
) -> anyhow::Result<()> {
    let runtime_target = database_target(RUNTIME_URL, runtime_url)?;
    let lane_target = database_target(name, url)?;
    anyhow::ensure!(
        lane_target == runtime_target,
        "{name} resolves to a different database target than {RUNTIME_URL} (lane={lane_target:?}, runtime={runtime_target:?})"
    );
    Ok(())
}

fn ensure_migration_target_matches_runtime(
    runtime_url: Option<&str>,
    migration_url: &str,
) -> anyhow::Result<()> {
    let migration_target = database_target(MIGRATION_URL, migration_url)?;
    if let Some(runtime_url) = runtime_url {
        let runtime_target = database_target(RUNTIME_URL, runtime_url)?;
        anyhow::ensure!(
            migration_target == runtime_target,
            "refusing migration: {MIGRATION_URL} resolves to a different database target than {RUNTIME_URL} (migration={migration_target:?}, runtime={runtime_target:?})"
        );
    }
    Ok(())
}

fn max_connections(name: &str, fallback: u32) -> u32 {
    std::env::var(name)
        .ok()
        .and_then(|value| value.parse::<u32>().ok())
        .filter(|value| *value > 0)
        .unwrap_or(fallback)
}

async fn connect_role_url(
    name: &str,
    url: &str,
    max_connections: u32,
    capability_role: &'static str,
    prepare_migration_owner: bool,
) -> anyhow::Result<PgPool> {
    validate_url(name, url)?;
    if prepare_migration_owner {
        // Ownership transfer is a one-time cutover step. Running it in every
        // pool after_connect hook can occupy both connections SQLx needs for
        // its migration lock + execution protocol and starve the pool.
        let mut bootstrap = PgConnection::connect(url).await?;
        validate_and_assume_capability(&mut bootstrap, capability_role, true).await?;
        bootstrap.close().await?;
    }
    connect_as_capability(
        url,
        max_connections,
        capability_role,
        session_timeouts(capability_role),
    )
    .await
}

/// Connect a command-line tool with the runtime login.
///
/// The configured logins are NOINHERIT: they hold no privileges until they take
/// their capability role, so a plain `PgPoolOptions::connect` is refused at its
/// first query. Unlike [`connect_optional`], this needs only the one URL.
pub async fn connect_runtime_tool(url: &str, max_connections: u32) -> anyhow::Result<PgPool> {
    connect_tool(url, max_connections, "hsm_company_runtime").await
}

/// Connect a command-line tool with the read-only login.
/// See [`connect_runtime_tool`].
pub async fn connect_read_only_tool(url: &str, max_connections: u32) -> anyhow::Result<PgPool> {
    connect_tool(url, max_connections, "hsm_company_readonly").await
}

async fn connect_tool(
    url: &str,
    max_connections: u32,
    capability_role: &'static str,
) -> anyhow::Result<PgPool> {
    validate_url("the tool database URL", url)?;
    // The pool retries a refused after_connect until it times out and hides the
    // reason, so check the login once here and report it directly.
    let mut probe = PgConnection::connect(url).await?;
    validate_and_assume_capability(&mut probe, capability_role, false).await?;
    probe.close().await?;
    // Maintenance batches may legitimately outlast the server's statement
    // limit; the idle-in-transaction bound still applies.
    let (_, idle_in_transaction) = session_timeouts(capability_role);
    connect_as_capability(
        url,
        max_connections,
        capability_role,
        ("0", idle_in_transaction),
    )
    .await
}

async fn connect_as_capability(
    url: &str,
    max_connections: u32,
    capability_role: &'static str,
    timeouts: (&'static str, &'static str),
) -> anyhow::Result<PgPool> {
    let pool = PgPoolOptions::new()
        .max_connections(max_connections)
        .after_connect(move |connection, _| {
            Box::pin(async move {
                validate_and_assume_capability(connection, capability_role, false).await?;
                apply_session_timeouts(connection, timeouts).await
            })
        })
        .connect(url)
        .await?;
    Ok(pool)
}

/// Session-level transaction-hygiene backstops
/// (bead hsm-company-os-db-transaction-timeouts-zl9).
///
/// Why here and not a migration: role-level settings apply at CONNECTION time
/// to the authenticated LOGIN principal, and these pools authenticate as a
/// `*_login` principal before assuming their capability role, so
/// `ALTER ROLE hsm_company_<capability> SET ...` is silently inert at runtime.
/// The migration owner also deliberately lacks the privilege to ALTER the
/// login principals. A plain session `SET` at this existing after_connect seam
/// needs no privileges, is version-controlled, and applies on every
/// environment regardless of how the operator provisioned the principals.
///
/// `idle_in_transaction_session_timeout` is the setting that matters: an idle
/// transaction pins dead tuples DATABASE-WIDE against VACUUM. The values are
/// deliberately generous — this is a backstop against a hung session or a
/// future regression holding a transaction across slow work, and a timeout
/// firing in normal operation would be worse than the problem it prevents. A
/// running query is never "idle in transaction", so long analytical reads only
/// need `statement_timeout` headroom: readonly keeps it disabled, and the
/// migration owner disables both because a migration is one long
/// actively-working transaction that may also wait on the sqlx migration lock.
fn session_timeouts(capability_role: &str) -> (&'static str, &'static str) {
    match capability_role {
        "hsm_company_runtime" => ("60s", "60s"),
        "hsm_company_executor" => ("120s", "60s"),
        "hsm_company_reconciler" => ("300s", "120s"),
        "hsm_company_readonly" => ("0", "120s"),
        _ => ("0", "0"),
    }
}

async fn apply_session_timeouts(
    connection: &mut PgConnection,
    (statement_timeout, idle_in_transaction): (&'static str, &'static str),
) -> Result<(), sqlx::Error> {
    // `SET` takes no bind parameters; both values are compile-time constants,
    // never input.
    sqlx::query(&format!("SET statement_timeout = '{statement_timeout}'"))
        .execute(&mut *connection)
        .await?;
    sqlx::query(&format!(
        "SET idle_in_transaction_session_timeout = '{idle_in_transaction}'"
    ))
    .execute(&mut *connection)
    .await?;
    Ok(())
}

fn validate_url(name: &str, url: &str) -> anyhow::Result<()> {
    anyhow::ensure!(
        url.starts_with("postgres://") || url.starts_with("postgresql://"),
        "{name} must be a PostgreSQL URL (got: {}…). For local dev use: postgres://postgres:postgres@localhost:5432/hsm",
        &url[..url.len().min(30)]
    );
    if is_production_app_env() && url.contains("sslmode=disable") {
        anyhow::bail!(
            "refusing to start: APP_ENV/RUST_ENV/HSM_ENV is production but {name} contains sslmode=disable"
        );
    }
    Ok(())
}

async fn validate_and_assume_capability(
    connection: &mut PgConnection,
    capability_role: &'static str,
    prepare_migration_owner: bool,
) -> Result<(), sqlx::Error> {
    let (
        session_user,
        current_user,
        superuser,
        create_role,
        create_db,
        replication,
        bypass_rls,
        inherit,
        login,
    ): (String, String, bool, bool, bool, bool, bool, bool, bool) = sqlx::query_as(
        r#"SELECT session_user::text,current_user::text,role.rolsuper,
                  role.rolcreaterole,role.rolcreatedb,role.rolreplication,
                  role.rolbypassrls,role.rolinherit,role.rolcanlogin
             FROM pg_roles role WHERE role.rolname=session_user"#,
    )
    .fetch_one(&mut *connection)
    .await?;
    if session_user != current_user
        || !login
        || superuser
        || create_role
        || create_db
        || replication
        || bypass_rls
        || inherit
    {
        return Err(sqlx::Error::Protocol(format!(
            "unsafe database LOGIN principal {session_user}: before SET ROLE current_user must equal session_user and LOGIN must be NOINHERIT NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS"
        )));
    }
    let memberships: Vec<String> = sqlx::query_scalar(
        r#"WITH RECURSIVE membership_edges(member,roleid,admin_option,inherit_option,set_option) AS (
               SELECT membership.member,membership.roleid,
                      bool_or(membership.admin_option),
                      bool_or(membership.inherit_option),
                      bool_or(membership.set_option)
                 FROM pg_auth_members membership
                GROUP BY membership.member,membership.roleid
           ), effective(member,roleid,admin_option,inherit_option,set_option) AS (
               SELECT membership.member,membership.roleid,membership.admin_option,
                      membership.inherit_option,membership.set_option
                 FROM membership_edges membership
                WHERE membership.member=(SELECT oid FROM pg_roles WHERE rolname=session_user)
               UNION
               SELECT membership.member,membership.roleid,membership.admin_option,
                      membership.inherit_option,membership.set_option
                 FROM membership_edges membership
                JOIN effective inherited ON membership.member=inherited.roleid
           )
           SELECT format('%s->%s|admin=%s|inherit=%s|set=%s',member_role.rolname,role.rolname,
                         effective.admin_option,effective.inherit_option,effective.set_option)
             FROM effective
           JOIN pg_roles member_role ON member_role.oid=effective.member
           JOIN pg_roles role ON role.oid=effective.roleid
           ORDER BY 1"#,
    )
    .fetch_all(&mut *connection)
    .await?;
    let expected_memberships: Vec<String> = if capability_role == "hsm_company_migration_owner" {
        let mut expected = vec![format!(
            "{session_user}->hsm_company_migration_owner|admin=f|inherit=f|set=t"
        )];
        expected.extend(
            [
                "hsm_company_migration_owner->hsm_review_ledger_owner|admin=t|inherit=t|set=t",
                "hsm_company_migration_owner->hsm_vcs_broker|admin=t|inherit=t|set=t",
                "hsm_company_migration_owner->hsm_vcs_ledger_client|admin=t|inherit=t|set=t",
                "hsm_company_migration_owner->hsm_vcs_ledger_owner|admin=t|inherit=t|set=t",
            ]
            .into_iter()
            .map(str::to_string),
        );
        expected.sort();
        expected
    } else {
        vec![format!(
            "{session_user}->{capability_role}|admin=f|inherit=f|set=t"
        )]
    };
    if memberships != expected_memberships {
        return Err(sqlx::Error::Protocol(format!(
            "database LOGIN {session_user} has unexpected recursive authority for {capability_role}; found {memberships:?}"
        )));
    }
    let safe_capability: bool = sqlx::query_scalar(
        r#"SELECT NOT rolcanlogin AND NOT rolsuper AND NOT rolcreaterole
                  AND NOT rolcreatedb AND NOT rolreplication AND NOT rolbypassrls
             FROM pg_roles WHERE rolname=$1"#,
    )
    .bind(capability_role)
    .fetch_optional(&mut *connection)
    .await?
    .unwrap_or(false);
    if !safe_capability {
        return Err(sqlx::Error::Protocol(format!(
            "capability role {capability_role} is missing or unsafe"
        )));
    }
    let capability_memberships: Vec<String> = sqlx::query_scalar(
        r#"WITH RECURSIVE membership_edges(member,roleid,admin_option,inherit_option,set_option) AS (
               SELECT membership.member,membership.roleid,
                      bool_or(membership.admin_option),
                      bool_or(membership.inherit_option),
                      bool_or(membership.set_option)
                 FROM pg_auth_members membership
                GROUP BY membership.member,membership.roleid
           ), effective(member,roleid,admin_option,inherit_option,set_option) AS (
               SELECT membership.member,membership.roleid,membership.admin_option,
                      membership.inherit_option,membership.set_option
                 FROM membership_edges membership
                WHERE membership.member=(SELECT oid FROM pg_roles WHERE rolname=$1)
               UNION
               SELECT membership.member,membership.roleid,membership.admin_option,
                      membership.inherit_option,membership.set_option
                 FROM membership_edges membership
                JOIN effective inherited ON membership.member=inherited.roleid
           )
           SELECT format('%s->%s|admin=%s|inherit=%s|set=%s',member_role.rolname,role.rolname,
                         effective.admin_option,effective.inherit_option,effective.set_option)
             FROM effective
           JOIN pg_roles member_role ON member_role.oid=effective.member
           JOIN pg_roles role ON role.oid=effective.roleid
           ORDER BY 1"#,
    )
    .bind(capability_role)
    .fetch_all(&mut *connection)
    .await?;
    let expected_capability_memberships: Vec<String> =
        if capability_role == "hsm_company_migration_owner" {
            [
                "hsm_company_migration_owner->hsm_review_ledger_owner|admin=t|inherit=t|set=t",
                "hsm_company_migration_owner->hsm_vcs_broker|admin=t|inherit=t|set=t",
                "hsm_company_migration_owner->hsm_vcs_ledger_client|admin=t|inherit=t|set=t",
                "hsm_company_migration_owner->hsm_vcs_ledger_owner|admin=t|inherit=t|set=t",
            ]
            .into_iter()
            .map(str::to_string)
            .collect()
        } else {
            Vec::new()
        };
    if capability_memberships != expected_capability_memberships {
        return Err(sqlx::Error::Protocol(format!(
            "capability role {capability_role} inherits unexpected authority: {capability_memberships:?}"
        )));
    }
    let public_schema_create_revoked: bool = sqlx::query_scalar(
        r#"SELECT NOT EXISTS (
               SELECT 1
                 FROM pg_namespace namespace
                 CROSS JOIN LATERAL aclexplode(
                   COALESCE(namespace.nspacl, acldefault('n', namespace.nspowner))
                 ) AS grant_row
                WHERE namespace.nspname='public'
                  AND grant_row.grantee=0
                  AND grant_row.privilege_type='CREATE'
           )"#,
    )
    .fetch_one(&mut *connection)
    .await?;
    if !public_schema_create_revoked {
        return Err(sqlx::Error::Protocol(
            "unsafe database schema grants: PUBLIC must not have CREATE on schema public; run the Company OS role bootstrap"
                .into(),
        ));
    }
    if prepare_migration_owner {
        prepare_existing_company_objects(connection).await?;
    }
    let login_still_owns_objects: bool = sqlx::query_scalar(
        r#"SELECT EXISTS(
               SELECT 1 FROM pg_class object
                JOIN pg_namespace namespace ON namespace.oid=object.relnamespace
               WHERE namespace.nspname='public'
                 AND object.relowner=(SELECT oid FROM pg_roles WHERE rolname=session_user)
           ) OR EXISTS(
               SELECT 1 FROM pg_proc routine
                JOIN pg_namespace namespace ON namespace.oid=routine.pronamespace
               WHERE namespace.nspname='public'
                 AND routine.proowner=(SELECT oid FROM pg_roles WHERE rolname=session_user)
           )"#,
    )
    .fetch_one(&mut *connection)
    .await?;
    if login_still_owns_objects {
        return Err(sqlx::Error::Protocol(format!(
            "database LOGIN {session_user} must not retain public object ownership"
        )));
    }
    let set_role = match capability_role {
        "hsm_company_migration_owner" => "SET ROLE hsm_company_migration_owner",
        "hsm_company_runtime" => "SET ROLE hsm_company_runtime",
        "hsm_company_executor" => "SET ROLE hsm_company_executor",
        "hsm_company_reconciler" => "SET ROLE hsm_company_reconciler",
        "hsm_company_readonly" => "SET ROLE hsm_company_readonly",
        _ => {
            return Err(sqlx::Error::Protocol(
                "unknown Company OS capability role".into(),
            ));
        }
    };
    sqlx::query(set_role).execute(&mut *connection).await?;
    let (effective_session, effective_user): (String, String) =
        sqlx::query_as("SELECT session_user::text,current_user::text")
            .fetch_one(&mut *connection)
            .await?;
    if effective_session != session_user || effective_user != capability_role {
        return Err(sqlx::Error::Protocol(format!(
            "database effective identity mismatch: session_user={effective_session}, current_user={effective_user}, expected={capability_role}"
        )));
    }
    Ok(())
}

async fn prepare_existing_company_objects(
    connection: &mut PgConnection,
) -> Result<(), sqlx::Error> {
    // One-time cutover for objects created before the owner role existed.  It
    // transfers only public Company OS objects owned by this already-validated
    // migration LOGIN. Dedicated VCS objects move to their own NOLOGIN owner;
    // the remaining Company OS schema moves to the migration owner.
    let owner_can_create: bool = sqlx::query_scalar(
        "SELECT has_schema_privilege('hsm_company_migration_owner','public','USAGE,CREATE')",
    )
    .fetch_one(&mut *connection)
    .await?;
    if !owner_can_create {
        return Err(sqlx::Error::Protocol(
            "hsm_company_migration_owner requires operator-provisioned USAGE, CREATE on schema public"
                .into(),
        ));
    }
    sqlx::query(
        r#"DO $ownership$
           DECLARE object RECORD;
           BEGIN
             FOR object IN
               SELECT c.relkind,n.nspname,c.relname
                 FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace
                WHERE n.nspname='public' AND c.relkind IN ('r','p','S','v','m')
                  AND c.relowner=(SELECT oid FROM pg_roles WHERE rolname=session_user)
                  AND c.relname LIKE 'company_vcs_%'
                  AND (c.relkind<>'S' OR NOT EXISTS (
                      SELECT 1 FROM pg_depend owned
                       WHERE owned.classid='pg_class'::regclass
                         AND owned.objid=c.oid
                         AND owned.refclassid='pg_class'::regclass
                         AND owned.deptype IN ('a','i')
                  ))
                  AND NOT EXISTS (SELECT 1 FROM pg_depend d
                                   WHERE d.classid='pg_class'::regclass
                                     AND d.objid=c.oid AND d.deptype='e')
                ORDER BY CASE c.relkind WHEN 'r' THEN 0 WHEN 'p' THEN 0
                         WHEN 'v' THEN 1 WHEN 'm' THEN 1 ELSE 2 END,
                         n.nspname,c.relname
             LOOP
               IF object.relkind='S' THEN
                 EXECUTE format('ALTER SEQUENCE %I.%I OWNER TO hsm_vcs_ledger_owner',object.nspname,object.relname);
               ELSIF object.relkind='v' THEN
                 EXECUTE format('ALTER VIEW %I.%I OWNER TO hsm_vcs_ledger_owner',object.nspname,object.relname);
               ELSIF object.relkind='m' THEN
                 EXECUTE format('ALTER MATERIALIZED VIEW %I.%I OWNER TO hsm_vcs_ledger_owner',object.nspname,object.relname);
               ELSE
                 EXECUTE format('ALTER TABLE %I.%I OWNER TO hsm_vcs_ledger_owner',object.nspname,object.relname);
               END IF;
             END LOOP;
             FOR object IN
               SELECT p.oid::regprocedure AS identity
                 FROM pg_proc p JOIN pg_namespace n ON n.oid=p.pronamespace
                WHERE n.nspname='public'
                  AND p.proowner=(SELECT oid FROM pg_roles WHERE rolname=session_user)
                  AND p.proname LIKE 'company_vcs_%'
             LOOP
               EXECUTE format('ALTER ROUTINE %s OWNER TO hsm_vcs_ledger_owner',object.identity);
             END LOOP;
             FOR object IN
               SELECT c.relkind,n.nspname,c.relname
                 FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace
                WHERE n.nspname='public' AND c.relkind IN ('r','p','S','v','m')
                  AND c.relowner=(SELECT oid FROM pg_roles WHERE rolname=session_user)
                  AND c.relname NOT LIKE 'company_vcs_%'
                  AND (c.relkind<>'S' OR NOT EXISTS (
                      SELECT 1 FROM pg_depend owned
                       WHERE owned.classid='pg_class'::regclass
                         AND owned.objid=c.oid
                         AND owned.refclassid='pg_class'::regclass
                         AND owned.deptype IN ('a','i')
                  ))
                  AND NOT EXISTS (SELECT 1 FROM pg_depend d
                                   WHERE d.classid='pg_class'::regclass
                                     AND d.objid=c.oid AND d.deptype='e')
                ORDER BY CASE c.relkind WHEN 'r' THEN 0 WHEN 'p' THEN 0
                         WHEN 'v' THEN 1 WHEN 'm' THEN 1 ELSE 2 END,
                         n.nspname,c.relname
             LOOP
               IF object.relkind='S' THEN
                 EXECUTE format('ALTER SEQUENCE %I.%I OWNER TO hsm_company_migration_owner',object.nspname,object.relname);
               ELSIF object.relkind='v' THEN
                 EXECUTE format('ALTER VIEW %I.%I OWNER TO hsm_company_migration_owner',object.nspname,object.relname);
               ELSIF object.relkind='m' THEN
                 EXECUTE format('ALTER MATERIALIZED VIEW %I.%I OWNER TO hsm_company_migration_owner',object.nspname,object.relname);
               ELSE
                 EXECUTE format('ALTER TABLE %I.%I OWNER TO hsm_company_migration_owner',object.nspname,object.relname);
               END IF;
             END LOOP;
             FOR object IN
               SELECT p.oid::regprocedure AS identity
                 FROM pg_proc p JOIN pg_namespace n ON n.oid=p.pronamespace
                WHERE n.nspname='public'
                  AND p.proowner=(SELECT oid FROM pg_roles WHERE rolname=session_user)
                  AND p.proname NOT LIKE 'company_vcs_%'
             LOOP
               EXECUTE format('ALTER ROUTINE %s OWNER TO hsm_company_migration_owner',object.identity);
             END LOOP;
           END $ownership$"#,
    )
    .execute(&mut *connection)
    .await?;
    Ok(())
}

async fn connected_session_user(pool: &PgPool) -> anyhow::Result<String> {
    Ok(sqlx::query_scalar("SELECT session_user::text")
        .fetch_one(pool)
        .await?)
}

/// Begin a transaction and install its fail-closed tenant RLS context.
/// All live-lane callers must use this instead of `PgPool::begin`.
pub async fn begin_tenant_transaction<'a>(
    pool: &'a PgPool,
    company_id: Uuid,
) -> Result<Transaction<'a, Postgres>, sqlx::Error> {
    let mut transaction = pool.begin().await?;
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut *transaction)
        .await?;
    Ok(transaction)
}

/// Begin a database-enforced read-only transaction and install its tenant RLS context.
///
/// `SET TRANSACTION READ ONLY` is deliberately the first statement. PostgreSQL requires the
/// transaction mode to be selected before ordinary queries, and executing caller-controlled
/// analytical SQL on the pool after checking it in another transaction would leave a
/// time-of-check/time-of-use gap (including writable functions invoked through `SELECT`).
pub async fn begin_read_only_tenant_transaction<'a>(
    pool: &'a PgPool,
    company_id: Uuid,
) -> Result<Transaction<'a, Postgres>, sqlx::Error> {
    let mut transaction = pool.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
        .execute(&mut *transaction)
        .await?;
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut *transaction)
        .await?;
    Ok(transaction)
}

#[cfg(test)]
mod session_timeout_tests {
    use super::session_timeouts;

    /// Pins the backstop table (hsm-company-os-db-transaction-timeouts-zl9):
    /// readonly must keep statement_timeout disabled so long analytical reads
    /// survive, the migration owner must keep both disabled so a migration
    /// waiting on the sqlx lock is never killed mid-flight, and every pooled
    /// writer role must carry an idle-in-transaction bound, because an idle
    /// transaction pins dead tuples database-wide against VACUUM.
    #[test]
    fn backstop_values_hold_their_constraints() {
        assert_eq!(session_timeouts("hsm_company_runtime"), ("60s", "60s"));
        assert_eq!(session_timeouts("hsm_company_executor"), ("120s", "60s"));
        assert_eq!(session_timeouts("hsm_company_reconciler"), ("300s", "120s"));
        assert_eq!(session_timeouts("hsm_company_readonly"), ("0", "120s"));
        assert_eq!(
            session_timeouts("hsm_company_migration_owner"),
            ("0", "0"),
            "a migration is one long actively-working transaction; killing it is worse than a pinned snapshot"
        );
        for role in [
            "hsm_company_runtime",
            "hsm_company_executor",
            "hsm_company_reconciler",
            "hsm_company_readonly",
        ] {
            assert_ne!(
                session_timeouts(role).1,
                "0",
                "{role} must bound idle-in-transaction time"
            );
        }
    }
}

#[cfg(test)]
mod database_target_tests {
    use super::ensure_migration_target_matches_runtime;

    #[tokio::test]
    async fn all_capability_lanes_share_runtime_database_before_connecting() {
        struct RestoreEnv(Vec<(&'static str, Option<std::ffi::OsString>)>);
        impl Drop for RestoreEnv {
            fn drop(&mut self) {
                for (name, value) in &self.0 {
                    match value {
                        Some(value) => std::env::set_var(name, value),
                        None => std::env::remove_var(name),
                    }
                }
            }
        }
        let names = [
            super::RUNTIME_URL,
            super::MIGRATION_URL,
            super::EXECUTOR_URL,
            super::RECONCILIATION_URL,
            super::READ_ONLY_URL,
        ];
        let _restore = RestoreEnv(
            names
                .into_iter()
                .map(|name| (name, std::env::var_os(name)))
                .collect(),
        );
        std::env::remove_var(super::MIGRATION_URL);
        std::env::set_var(
            super::RUNTIME_URL,
            "postgres://runtime:secret@127.0.0.1:9/ledger",
        );
        for mismatched in [
            super::EXECUTOR_URL,
            super::RECONCILIATION_URL,
            super::READ_ONLY_URL,
        ] {
            for (name, login) in [
                (super::EXECUTOR_URL, "executor"),
                (super::RECONCILIATION_URL, "reconciler"),
                (super::READ_ONLY_URL, "reader"),
            ] {
                let database = if name == mismatched {
                    "wrong_ledger"
                } else {
                    "ledger"
                };
                std::env::set_var(
                    name,
                    format!("postgres://{login}:other_secret@127.0.0.1:9/{database}"),
                );
            }
            let result = tokio::time::timeout(
                std::time::Duration::from_millis(250),
                super::connect_optional_with_migrations(false),
            )
            .await
            .expect("mismatched lane must be refused before any network connection");
            let error = match result {
                Err(error) => error,
                Ok(_) => panic!("mismatched lane accepted"),
            };
            assert!(error.to_string().contains(mismatched), "{error}");
            assert!(
                error.to_string().contains("different database target"),
                "{error}"
            );
            assert!(!error.to_string().contains("other_secret"));
        }
    }

    #[test]
    fn distinct_credentials_can_address_the_same_target() {
        ensure_migration_target_matches_runtime(
            Some("postgres://runtime_login:runtime_secret@db.internal:5432/company_lane"),
            "postgresql://migration_login:migration_secret@db.internal:5432/company_lane",
        )
        .expect("login credentials are not part of database target identity");
    }

    #[test]
    fn different_database_is_refused() {
        const RUNTIME_SECRET: &str = "runtime_secret";
        const MIGRATION_SECRET: &str = "migration_secret";
        let error = ensure_migration_target_matches_runtime(
            Some("postgres://runtime:runtime_secret@db.internal:5432/operating"),
            "postgres://migration:migration_secret@db.internal:5432/release_lane",
        )
        .expect_err("migration must not target a different database");
        let message = error.to_string();
        assert!(
            message.contains("different database target"),
            "unexpected error: {error}"
        );
        assert!(
            !message.contains(RUNTIME_SECRET) && !message.contains(MIGRATION_SECRET),
            "database target mismatch must not expose credentials: {message}"
        );
    }

    #[test]
    fn different_host_or_port_is_refused() {
        for migration_url in [
            "postgres://migration@other.internal:5432/release_lane",
            "postgres://migration@db.internal:6432/release_lane",
        ] {
            let error = ensure_migration_target_matches_runtime(
                Some("postgres://runtime@db.internal:5432/release_lane"),
                migration_url,
            )
            .expect_err("migration must not target a different server endpoint");
            assert!(
                error.to_string().contains("different database target"),
                "unexpected error for {migration_url}: {error}"
            );
        }
    }

    #[test]
    fn malformed_url_is_refused() {
        const SECRET: &str = "migration_parser_secret";
        let error = ensure_migration_target_matches_runtime(
            Some("postgres://runtime@db.internal:5432/release_lane"),
            "postgres://migration:migration_parser_secret@db.internal:5432/release_lane?sslmode=migration_parser_secret",
        )
        .expect_err("malformed migration URL must fail before connection");
        let message = error.to_string();
        assert!(
            message.contains("valid PostgreSQL URL"),
            "unexpected error: {error}"
        );
        assert!(
            !message.contains(SECRET),
            "credential-like URL values must be redacted: {message}"
        );
    }

    #[test]
    fn migration_only_mode_has_no_runtime_target_to_compare() {
        ensure_migration_target_matches_runtime(
            None,
            "postgres://migration@db.internal:5432/release_lane",
        )
        .expect("an explicit migration-only invocation may omit the runtime URL");
    }
}

#[cfg(test)]
mod read_only_tenant_transaction_tests {
    use super::begin_read_only_tenant_transaction;
    use sqlx::PgPool;
    use uuid::Uuid;

    #[sqlx::test]
    async fn side_effecting_select_is_rolled_back_by_database_policy(pool: PgPool) {
        sqlx::query(
            r#"CREATE FUNCTION company_set_tenant_context(tenant_id uuid) RETURNS void
               LANGUAGE plpgsql AS $$
               BEGIN
                   PERFORM set_config('app.current_company_id', tenant_id::text, true);
               END
               $$"#,
        )
        .execute(&pool)
        .await
        .expect("create tenant-context function");
        sqlx::query("CREATE TABLE analytics_side_effect_probe(value integer NOT NULL)")
            .execute(&pool)
            .await
            .expect("create side-effect table");
        sqlx::query(
            r#"CREATE FUNCTION analytics_mutating_probe() RETURNS integer
               LANGUAGE plpgsql AS $$
               BEGIN
                   INSERT INTO analytics_side_effect_probe(value) VALUES (1);
                   RETURN 1;
               END
               $$"#,
        )
        .execute(&pool)
        .await
        .expect("create side-effecting function");

        let mut tx = begin_read_only_tenant_transaction(&pool, Uuid::new_v4())
            .await
            .expect("begin read-only tenant transaction");
        let error = sqlx::query_scalar::<_, i32>("SELECT analytics_mutating_probe()")
            .fetch_one(&mut *tx)
            .await
            .expect_err("database must reject a write hidden behind SELECT");
        assert!(
            error
                .as_database_error()
                .is_some_and(|database| database.message().contains("read-only transaction")),
            "unexpected database error: {error}"
        );
        tx.rollback().await.expect("rollback aborted transaction");

        let side_effects: i64 =
            sqlx::query_scalar("SELECT count(*) FROM analytics_side_effect_probe")
                .fetch_one(&pool)
                .await
                .expect("count side effects");
        assert_eq!(
            side_effects, 0,
            "refused SELECT must not mutate the database"
        );
    }
}

#[cfg(test)]
mod security_regression_tests;

#[cfg(test)]
mod tool_connection_tests;
