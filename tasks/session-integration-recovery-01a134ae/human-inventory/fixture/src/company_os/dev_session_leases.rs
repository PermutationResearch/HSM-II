//! Dev-session file leases: interactive Claude Code / Codex sessions on a
//! shared checkout announce the files they edit (bead
//! `hsm-flywheel-guide-adoption-ydfh.4`; design and decisions in
//! `docs/company-os/DEV_SESSION_FILE_LEASES.md`).
//!
//! Thin routes over [`super::agent_file_leases`]; no new lease store.
//! - `ensure` renews the session's live lease on a path, or acquires an
//!   exclusive one. `acquire` is not re-entrant for the same holder, so the
//!   renew-first order is what makes repeated edits by one session succeed.
//!   A conflict is a normal per-path outcome naming the holder, not an error.
//! - `release-session` releases every lease the session holds.
//!
//! Authority: the central mutation guard admits these under
//! `SCOPE_WORKSPACE_FILES` (they live under `/workspace/`), and each handler
//! re-resolves the principal with the workspace routes' own check. The lease
//! holder is `<actor>/dev:<harness>:<session_id>`, so a principal can only
//! renew or release its own sessions' leases.
//!
//! Paths must sit in the `checkouts/<key>/` namespace the hook writes, which
//! keeps dev-session leases apart from runtime workspace leases on plain
//! repo-relative paths.
//!
//! Phase 1 (decided 2026-10-06): the hook only warns on conflict and fails
//! open; nothing here blocks an edit by itself.

use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    routing::post,
    Extension, Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

use crate::console::ConsoleState;

use super::agent_file_leases::{self, AcquireOutcome, AcquireRequest, LeaseMode};
use super::http_api::VerifiedMutationAdmission;
use super::no_db;

type ApiError = (StatusCode, Json<Value>);

const HARNESSES: &[&str] = &["claude", "codex"];
const MAX_PATHS: usize = 32;
const MAX_SESSION_ID: usize = 128;
const MIN_TTL_SECONDS: i64 = 60;
const MAX_TTL_SECONDS: i64 = 3600;
const MAX_AGENT_ID: usize = 256;
const PATH_NAMESPACE: &str = "checkouts/";

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct EnsureBody {
    harness: String,
    session_id: String,
    paths: Vec<String>,
    ttl_seconds: i64,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReleaseBody {
    harness: String,
    session_id: String,
}

fn bad_request(message: impl Into<String>) -> ApiError {
    (
        StatusCode::BAD_REQUEST,
        Json(json!({ "error": message.into() })),
    )
}

fn internal(context: &'static str, error: impl std::fmt::Display) -> ApiError {
    tracing::error!(target: "hsm.company_os.dev_session_leases", context, error = %error);
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({ "error": "dev-session lease service unavailable" })),
    )
}

fn validate_session(harness: &str, session_id: &str) -> Result<(), ApiError> {
    if !HARNESSES.contains(&harness) {
        return Err(bad_request("harness must be claude or codex"));
    }
    let id_ok = !session_id.is_empty()
        && session_id.len() <= MAX_SESSION_ID
        && session_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'));
    if !id_ok {
        return Err(bad_request(
            "session_id must be 1..=128 chars of [A-Za-z0-9._-]",
        ));
    }
    Ok(())
}

fn validate_paths(paths: &[String]) -> Result<(), ApiError> {
    if paths.is_empty() || paths.len() > MAX_PATHS {
        return Err(bad_request(format!(
            "paths must hold 1..={MAX_PATHS} entries"
        )));
    }
    for path in paths {
        if !path.starts_with(PATH_NAMESPACE) || path.len() <= PATH_NAMESPACE.len() {
            return Err(bad_request(format!(
                "dev-session lease paths must be under {PATH_NAMESPACE}<checkout-key>/"
            )));
        }
        hsm_hashline::validate_path(path).map_err(|error| bad_request(error.to_string()))?;
    }
    Ok(())
}

fn session_agent_id(actor: &str, harness: &str, session_id: &str) -> Result<String, ApiError> {
    let agent_id = format!("{actor}/dev:{harness}:{session_id}");
    if agent_id.len() > MAX_AGENT_ID {
        return Err(bad_request(
            "principal and session id are too long together",
        ));
    }
    Ok(agent_id)
}

/// Renew this holder's live lease on `path`, else acquire an exclusive one.
/// Returns the per-path outcome as JSON.
pub(crate) async fn ensure_path(
    pool: &PgPool,
    company_id: Uuid,
    agent_id: &str,
    path: &str,
    ttl_seconds: i64,
) -> anyhow::Result<Value> {
    if let Some(lease) = agent_file_leases::active_lease(pool, company_id, agent_id, path).await? {
        // The lease can expire between the read and the renew; then fall
        // through to a fresh acquisition instead of failing the edit.
        if let Ok(renewed) =
            agent_file_leases::renew(pool, company_id, &lease.fence, ttl_seconds).await
        {
            return Ok(json!({
                "path": path,
                "outcome": "renewed",
                "expires_at": renewed.expires_at,
            }));
        }
    }
    let outcome = agent_file_leases::acquire(
        pool,
        AcquireRequest {
            company_id,
            task_id: None,
            run_id: None,
            agent_id,
            path,
            mode: LeaseMode::Exclusive,
            ttl_seconds,
        },
    )
    .await?;
    Ok(match outcome {
        AcquireOutcome::Acquired(lease) => json!({
            "path": path,
            "outcome": "acquired",
            "expires_at": lease.expires_at,
        }),
        AcquireOutcome::Conflict {
            holder_agent_id,
            holder_mode,
            holder_expires_at,
        } => json!({
            "path": path,
            "outcome": "conflict",
            "holder_agent_id": holder_agent_id,
            "holder_mode": format!("{holder_mode:?}").to_ascii_lowercase(),
            "holder_expires_at": holder_expires_at,
        }),
    })
}

async fn post_ensure(
    State(state): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Json(body): Json<EnsureBody>,
) -> Result<Json<Value>, ApiError> {
    validate_session(&body.harness, &body.session_id)?;
    validate_paths(&body.paths)?;
    if !(MIN_TTL_SECONDS..=MAX_TTL_SECONDS).contains(&body.ttl_seconds) {
        return Err(bad_request(format!(
            "ttl_seconds must be within {MIN_TTL_SECONDS}..={MAX_TTL_SECONDS}"
        )));
    }
    let pool = state.company_db.as_ref().ok_or_else(no_db)?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| internal("begin dev-session lease authorization", error))?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_WORKSPACE_FILES,
    )
    .await?;
    let (actor, _governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_WORKSPACE_FILES,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error| internal("commit dev-session lease authorization", error))?;
    let agent_id = session_agent_id(&actor, &body.harness, &body.session_id)?;

    let mut results = Vec::with_capacity(body.paths.len());
    for path in &body.paths {
        let result = ensure_path(pool, company_id, &agent_id, path, body.ttl_seconds)
            .await
            .map_err(|error| internal("ensure dev-session lease", error))?;
        results.push(result);
    }
    let conflicts = results
        .iter()
        .filter(|result| result["outcome"] == "conflict")
        .count();
    Ok(Json(json!({
        "agent_id": agent_id,
        "results": results,
        "conflicts": conflicts,
    })))
}

async fn post_release_session(
    State(state): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Json(body): Json<ReleaseBody>,
) -> Result<Json<Value>, ApiError> {
    validate_session(&body.harness, &body.session_id)?;
    let pool = state.company_db.as_ref().ok_or_else(no_db)?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| internal("begin dev-session lease authorization", error))?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_WORKSPACE_FILES,
    )
    .await?;
    let (actor, _governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_WORKSPACE_FILES,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error| internal("commit dev-session lease authorization", error))?;
    let agent_id = session_agent_id(&actor, &body.harness, &body.session_id)?;
    let released = agent_file_leases::release_agent(pool, company_id, &agent_id)
        .await
        .map_err(|error| internal("release dev-session leases", error))?;
    Ok(Json(json!({ "agent_id": agent_id, "released": released })))
}

pub(super) fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/workspace/file-leases/ensure",
            post(post_ensure),
        )
        .route(
            "/api/company/companies/:company_id/workspace/file-leases/release-session",
            post(post_release_session),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_and_path_validation_fail_closed() {
        assert!(validate_session("claude", "b5cd6ae0-9f9d-4b69").is_ok());
        assert!(
            validate_session("cursor", "abc").is_err(),
            "unknown harness"
        );
        assert!(validate_session("codex", "").is_err(), "empty session id");
        assert!(
            validate_session("codex", "a/b").is_err(),
            "separator in session id"
        );
        assert!(
            validate_session("codex", &"x".repeat(129)).is_err(),
            "over-long id"
        );

        assert!(validate_paths(&["checkouts/0a1b2c3d4e5f/src/lib.rs".into()]).is_ok());
        assert!(validate_paths(&[]).is_err(), "no paths");
        assert!(
            validate_paths(&["src/lib.rs".into()]).is_err(),
            "outside namespace"
        );
        assert!(
            validate_paths(&["checkouts/".into()]).is_err(),
            "bare namespace"
        );
        assert!(
            validate_paths(&["checkouts/k/../../etc/passwd".into()]).is_err(),
            "traversal"
        );
        let too_many: Vec<String> = (0..33).map(|i| format!("checkouts/k/f{i}")).collect();
        assert!(validate_paths(&too_many).is_err(), "over the path cap");
    }

    #[test]
    fn holder_is_bound_to_the_authenticated_actor() {
        assert_eq!(
            session_agent_id("agent:alice", "codex", "s1").unwrap(),
            "agent:alice/dev:codex:s1"
        );
        assert!(session_agent_id(&"a".repeat(250), "codex", "s1").is_err());
    }

    async fn company(pool: &PgPool) -> Uuid {
        sqlx::query_scalar(
            r#"INSERT INTO companies (slug, display_name, hsmii_home, metadata)
               VALUES ($1, 'Dev Lease Co', '/tmp/dev-session-lease', '{}')
               RETURNING id"#,
        )
        .bind(format!("dev-lease-{}", Uuid::new_v4()))
        .fetch_one(pool)
        .await
        .expect("company")
    }

    const PATH: &str = "checkouts/0a1b2c3d4e5f/src/lib.rs";

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn second_session_gets_a_conflict_naming_the_holder(pool: PgPool) {
        let company_id = company(&pool).await;
        let first = ensure_path(&pool, company_id, "op/dev:claude:a", PATH, 900)
            .await
            .unwrap();
        assert_eq!(first["outcome"], "acquired");
        let second = ensure_path(&pool, company_id, "op/dev:codex:b", PATH, 900)
            .await
            .unwrap();
        assert_eq!(second["outcome"], "conflict", "{second}");
        assert_eq!(second["holder_agent_id"], "op/dev:claude:a");
        assert_eq!(second["holder_mode"], "exclusive");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn same_session_renews_instead_of_conflicting_with_itself(pool: PgPool) {
        let company_id = company(&pool).await;
        for expected in ["acquired", "renewed", "renewed"] {
            let result = ensure_path(&pool, company_id, "op/dev:claude:a", PATH, 900)
                .await
                .unwrap();
            assert_eq!(result["outcome"], expected, "{result}");
        }
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn disjoint_paths_both_proceed(pool: PgPool) {
        let company_id = company(&pool).await;
        let a = ensure_path(&pool, company_id, "op/dev:claude:a", PATH, 900)
            .await
            .unwrap();
        let other = "checkouts/0a1b2c3d4e5f/src/main.rs";
        let b = ensure_path(&pool, company_id, "op/dev:codex:b", other, 900)
            .await
            .unwrap();
        assert_eq!(
            (a["outcome"].as_str(), b["outcome"].as_str()),
            (Some("acquired"), Some("acquired"))
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn released_session_frees_its_paths_and_spares_others(pool: PgPool) {
        let company_id = company(&pool).await;
        let other = "checkouts/0a1b2c3d4e5f/src/main.rs";
        ensure_path(&pool, company_id, "op/dev:claude:a", PATH, 900)
            .await
            .unwrap();
        ensure_path(&pool, company_id, "op/dev:claude:a", other, 900)
            .await
            .unwrap();
        let spared = "checkouts/0a1b2c3d4e5f/README.md";
        ensure_path(&pool, company_id, "op/dev:codex:b", spared, 900)
            .await
            .unwrap();

        let released = agent_file_leases::release_agent(&pool, company_id, "op/dev:claude:a")
            .await
            .unwrap();
        assert_eq!(released, 2);
        let after = ensure_path(&pool, company_id, "op/dev:codex:c", PATH, 900)
            .await
            .unwrap();
        assert_eq!(
            after["outcome"], "acquired",
            "released path is free: {after}"
        );
        let still_held = ensure_path(&pool, company_id, "op/dev:codex:c", spared, 900)
            .await
            .unwrap();
        assert_eq!(
            still_held["outcome"], "conflict",
            "another session's lease survives"
        );
        assert_eq!(
            agent_file_leases::release_agent(&pool, company_id, "op/dev:claude:a")
                .await
                .unwrap(),
            0,
            "releasing again is a no-op"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn crashed_session_lease_expires_and_frees_the_path(pool: PgPool) {
        let company_id = company(&pool).await;
        ensure_path(&pool, company_id, "op/dev:claude:crashed", PATH, 900)
            .await
            .unwrap();
        // Simulate the TTL elapsing rather than sleeping for it.
        sqlx::query(
            "UPDATE company_os_agent_file_leases SET expires_at = now() - interval '1 second'
             WHERE company_id = $1 AND agent_id = $2",
        )
        .bind(company_id)
        .bind("op/dev:claude:crashed")
        .execute(&pool)
        .await
        .unwrap();
        let next = ensure_path(&pool, company_id, "op/dev:codex:b", PATH, 900)
            .await
            .unwrap();
        assert_eq!(
            next["outcome"], "acquired",
            "expired lease no longer blocks: {next}"
        );
    }
}
