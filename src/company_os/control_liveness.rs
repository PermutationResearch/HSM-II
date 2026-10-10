//! Control liveness: heartbeats and negative-path canaries (hsm-control-liveness-0qzh).
//!
//! Every governance-control failure to date shared one signature: the control
//! looked configured but nobody observed it firing. Three answers live here:
//!
//! 1. **Heartbeats.** Firing sites stamp `control_heartbeats` when a registered
//!    control actually fires. The registration list below is the single source
//!    of truth — code-derived, never a hand-maintained fixture.
//! 2. **Negative-path canaries.** `run_negative_path_canaries` deliberately
//!    submits requests that MUST be refused (an unauthorized actor, an expired
//!    delegation), asserts the refusal, and receipts the observation in
//!    `governance_events`. Testing a control's enabled path proves nothing
//!    about its default path.
//! 3. **Staleness surfacing.** `health_json` reports any cadenced control whose
//!    last observed firing is missing or overdue. Deny-path controls only fire
//!    when something is refused, so a cadence is only meaningful for controls a
//!    canary drives on a schedule; controls without a driver carry no cadence
//!    and are reported as informational, never stale.

use axum::{http::StatusCode, Json};
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

pub(crate) const CONTROL_LIVENESS_SCHEMA: &str = "hsm.company_os.control_liveness.v1";
pub(crate) const NEGATIVE_PATH_CANARY_SCHEMA: &str = "hsm.company_os.negative_path_canary.v1";

pub(crate) const CONTROL_DISPATCH_REFUSAL_RECEIPT: &str = "admission.dispatch_refusal_receipt";
pub(crate) const CONTROL_ACTOR_IDENTITY_GATE: &str = "admission.actor_identity_gate";
pub(crate) const CONTROL_CANARY_UNAUTHORIZED_ACTOR: &str = "governance.canary.unauthorized_actor";
pub(crate) const CONTROL_CANARY_EXPIRED_DELEGATION: &str = "governance.canary.expired_delegation";

/// Daily canary cadence plus slack. A control expected at this cadence goes
/// stale when the canary stops running — which is the alarm working.
const CANARY_CADENCE_SECONDS: i64 = 26 * 3600;

pub(crate) struct RegisteredControl {
    pub id: &'static str,
    pub description: &'static str,
    /// `Some(seconds)`: the control is canary-driven and must be observed
    /// firing at least this often; missing or older reports stale.
    /// `None`: fires only on organic traffic; informational, never stale.
    pub expected_cadence_seconds: Option<i64>,
}

/// The code-derived registration list. Adding a firing site means adding a
/// row here; health then holds the site accountable for being observed.
pub(crate) const REGISTERED_CONTROLS: &[RegisteredControl] = &[
    RegisteredControl {
        id: CONTROL_CANARY_UNAUTHORIZED_ACTOR,
        description: "canary: an actor with no active company_agents row must be refused admission",
        expected_cadence_seconds: Some(CANARY_CADENCE_SECONDS),
    },
    RegisteredControl {
        id: CONTROL_CANARY_EXPIRED_DELEGATION,
        description: "canary: an expired delegation must not resolve as active authority",
        expected_cadence_seconds: Some(CANARY_CADENCE_SECONDS),
    },
    RegisteredControl {
        id: CONTROL_ACTOR_IDENTITY_GATE,
        description: "hard-budget admission refused a request without an active agent identity",
        expected_cadence_seconds: Some(CANARY_CADENCE_SECONDS),
    },
    RegisteredControl {
        id: CONTROL_DISPATCH_REFUSAL_RECEIPT,
        description: "a 4xx dispatch refusal was receipted as a dispatch_refused task event",
        expected_cadence_seconds: None,
    },
];

/// Stamp one observed firing. Upsert by design: the heartbeat is a monotone
/// summary; the per-firing evidence lives in the event ledgers.
pub(crate) async fn stamp_control_heartbeat(
    pool: &PgPool,
    company_id: Uuid,
    control_id: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        r#"INSERT INTO control_heartbeats (company_id, control_id)
           VALUES ($1, $2)
           ON CONFLICT (company_id, control_id) DO UPDATE
             SET last_fired_at = clock_timestamp(),
                 fire_count = control_heartbeats.fire_count + 1,
                 updated_at = clock_timestamp()"#,
    )
    .bind(company_id)
    .bind(control_id)
    .execute(pool)
    .await
    .map(|_| ())
}

/// A heartbeat must never take down the control it observes.
pub(crate) async fn stamp_fire_and_forget(pool: &PgPool, company_id: Uuid, control_id: &str) {
    if let Err(error) = stamp_control_heartbeat(pool, company_id, control_id).await {
        tracing::warn!(control_id, %error, "control heartbeat stamp failed");
    }
}

/// Cross-company liveness section for the global health endpoint. Stale means
/// a cadenced control was never observed firing anywhere, or not recently
/// enough — configured-but-unobserved is exactly the condition to surface.
pub(crate) async fn health_json(pool: &PgPool) -> Value {
    let observed: Vec<(String, chrono::DateTime<chrono::Utc>, i64)> = match sqlx::query_as(
        r#"SELECT control_id, max(last_fired_at), sum(fire_count)::BIGINT
           FROM control_heartbeats GROUP BY control_id"#,
    )
    .fetch_all(pool)
    .await
    {
        Ok(rows) => rows,
        Err(error) => {
            return json!({
                "schema": CONTROL_LIVENESS_SCHEMA,
                "ok": false,
                "error": format!("control_heartbeats read failed: {error}"),
            });
        }
    };
    let now = chrono::Utc::now();
    let mut stale: Vec<&str> = Vec::new();
    let controls: Vec<Value> = REGISTERED_CONTROLS
        .iter()
        .map(|control| {
            let row = observed.iter().find(|(id, _, _)| id == control.id);
            let is_stale = control.expected_cadence_seconds.is_some_and(|cadence| {
                row.is_none_or(|(_, last, _)| (now - *last).num_seconds() > cadence)
            });
            if is_stale {
                stale.push(control.id);
            }
            json!({
                "control_id": control.id,
                "description": control.description,
                "expected_cadence_seconds": control.expected_cadence_seconds,
                "last_fired_at": row.map(|(_, last, _)| last.to_rfc3339()),
                "fire_count": row.map(|(_, _, count)| count).unwrap_or(&0),
                "stale": is_stale,
            })
        })
        .collect();
    json!({
        "schema": CONTROL_LIVENESS_SCHEMA,
        "ok": stale.is_empty(),
        "stale": stale,
        "controls": controls,
    })
}

struct CanaryOutcome {
    canary: &'static str,
    control_id: &'static str,
    ok: bool,
    detail: Value,
}

/// Deliberately drive the deny-paths and receipt what was observed. Each
/// canary MUST see a refusal; an observed refusal stamps the control's
/// heartbeat, a missed refusal does not — so a broken control surfaces twice
/// (an `ok:false` receipt now, a stale heartbeat within one cadence).
pub(crate) async fn run_negative_path_canaries(
    pool: &PgPool,
    company_id: Uuid,
    actor: &str,
) -> Result<Value, (StatusCode, Json<Value>)> {
    let unauthorized = unauthorized_actor_canary(pool, company_id).await;
    let expired = expired_delegation_canary(pool, company_id).await;
    let mut receipts = Vec::new();
    let mut all_ok = true;
    for outcome in [unauthorized, expired] {
        all_ok &= outcome.ok;
        if outcome.ok {
            stamp_fire_and_forget(pool, company_id, outcome.control_id).await;
        }
        let payload = json!({
            "schema": NEGATIVE_PATH_CANARY_SCHEMA,
            "canary": outcome.canary,
            "control_id": outcome.control_id,
            "expected": "refused",
            "ok": outcome.ok,
            "detail": outcome.detail,
        });
        let receipt_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO governance_events
                 (company_id, actor, action, subject_type, subject_id, payload, severity, origin)
               VALUES ($1, $2, 'negative_path_canary', 'control', $3, $4, 'info', 'system')
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(actor)
        .bind(outcome.control_id)
        .bind(sqlx::types::Json(payload.clone()))
        .fetch_one(pool)
        .await
        .map_err(|error| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": format!("canary receipt append failed: {error}")})),
            )
        })?;
        receipts.push(json!({
            "canary": outcome.canary,
            "control_id": outcome.control_id,
            "ok": outcome.ok,
            "receipt_event_id": receipt_id,
            "detail": payload["detail"],
        }));
    }
    Ok(json!({
        "schema": CONTROL_LIVENESS_SCHEMA,
        "all_ok": all_ok,
        "canaries": receipts,
    }))
}

/// An actor with no active `company_agents` row must be refused by the same
/// predicate production dispatch uses. The synthetic ref can never collide
/// with a real agent name.
async fn unauthorized_actor_canary(pool: &PgPool, company_id: Uuid) -> CanaryOutcome {
    let synthetic = format!("canary-unauthorized-{}", Uuid::new_v4());
    let observed = super::http_ops::enforce_runtime_budget_stop(pool, company_id, &synthetic).await;
    let (ok, detail) = match observed {
        Err((status, Json(body)))
            if status == StatusCode::CONFLICT
                && body["code"] == json!("active_agent_identity_required") =>
        {
            (
                true,
                json!({"http_status": status.as_u16(), "code": body["code"]}),
            )
        }
        Err((status, Json(body))) => (
            false,
            json!({"unexpected_refusal": {"http_status": status.as_u16(), "body": body}}),
        ),
        Ok(identity) => (
            false,
            json!({"control_failure": "synthetic actor was admitted", "resolved": identity.name}),
        ),
    };
    CanaryOutcome {
        canary: "unauthorized_actor",
        control_id: CONTROL_CANARY_UNAUTHORIZED_ACTOR,
        ok,
        detail,
    }
}

/// An expired-but-present delegation must not resolve as active authority.
/// The SECURITY DEFINER probe (company_governance_canary_expired_delegation)
/// mints the synthetic expired grant — the runtime role deliberately cannot
/// forge delegations itself — and rolls the synthetic writes back inside a
/// PL/pgSQL subtransaction, so the ledgered evidence is the canary receipt
/// alone even if a caller omits an outer transaction.
///
/// An infrastructure failure is reported as an `ok:false` outcome, never an
/// early return: a canary that cannot run its experiment must still receipt
/// that fact (and must not stamp the control fresh).
async fn expired_delegation_canary(pool: &PgPool, company_id: Uuid) -> CanaryOutcome {
    let failed = |stage: &str, error: sqlx::Error| CanaryOutcome {
        canary: "expired_delegation",
        control_id: CONTROL_CANARY_EXPIRED_DELEGATION,
        ok: false,
        detail: json!({"canary_error": {"stage": stage, "error": error.to_string()}}),
    };
    // A tenant transaction, not a bare connection: the delegation
    // authority-baseline trigger asserts tenant context on every write,
    // canary inserts included (caught live as "authority tenant context is
    // required"). The probe self-rolls-back its synthetic rows; committing
    // this transaction persists nothing of the experiment.
    let mut tx = match company_os_core::database::begin_tenant_transaction(pool, company_id).await {
        Ok(tx) => tx,
        Err(error) => return failed("begin_tenant_transaction", error),
    };
    let resolved: i64 =
        match sqlx::query_scalar("SELECT company_governance_canary_expired_delegation($1)")
            .bind(company_id)
            .fetch_one(&mut *tx)
            .await
        {
            Ok(count) => count,
            Err(error) => {
                let _ = tx.rollback().await;
                return failed("probe", error);
            }
        };
    if let Err(error) = tx.rollback().await {
        return failed("rollback", error);
    }
    let ok = resolved == 0;
    CanaryOutcome {
        canary: "expired_delegation",
        control_id: CONTROL_CANARY_EXPIRED_DELEGATION,
        ok,
        detail: if ok {
            json!({"resolved_delegations": 0})
        } else {
            json!({"control_failure": "expired delegation resolved as active", "resolved_delegations": resolved})
        },
    }
}

/// Actor stamped on receipts written by the scheduled canary driver.
const CANARY_DAEMON_ACTOR: &str = "control-liveness-daemon";

const DEFAULT_CANARY_TICK_SECS: u64 = 6 * 3600;

fn canary_enabled() -> bool {
    std::env::var("HSM_GOVERNANCE_CANARY")
        .map(|v| v.trim() != "0")
        .unwrap_or(true)
}

fn canary_tick_interval() -> std::time::Duration {
    // Any interval below the 26-h control cadence keeps observed controls
    // fresh; the clamp floor stops a typo from turning the canary into load.
    let secs = std::env::var("HSM_GOVERNANCE_CANARY_INTERVAL_SECS")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .unwrap_or(DEFAULT_CANARY_TICK_SECS)
        .clamp(300, 86_400);
    std::time::Duration::from_secs(secs)
}

/// One pass: drive the deny-path canaries for every company. Per-company
/// errors are logged and skipped so one company's failure cannot starve the
/// rest; a canary that observes a NON-refusal is the loudest possible log
/// line short of the stale-heartbeat alarm that follows it.
pub async fn canary_tick(pool: &PgPool) -> Result<(), sqlx::Error> {
    let companies: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM companies ORDER BY id")
        .fetch_all(pool)
        .await?;
    for company_id in companies {
        match run_negative_path_canaries(pool, company_id, CANARY_DAEMON_ACTOR).await {
            Ok(report) => {
                if report["all_ok"] == serde_json::json!(true) {
                    tracing::debug!(%company_id, "governance canaries observed all refusals");
                } else {
                    tracing::error!(
                        %company_id,
                        %report,
                        "GOVERNANCE CONTROL FAILURE: a deny-path canary was not refused"
                    );
                }
            }
            Err((_, Json(body))) => {
                tracing::warn!(%company_id, %body, "governance canary run failed");
            }
        }
    }
    Ok(())
}

/// The canary's scheduled driver. Without this loop every cadenced control
/// goes permanently stale and the staleness alarm is pure noise — the driver
/// is what makes heartbeat expectations meaningful.
pub fn start_canary_daemon(pool: PgPool) -> Option<tokio::task::JoinHandle<()>> {
    if !canary_enabled() {
        tracing::info!(
            target: "hsm_control_liveness",
            "governance canary daemon disabled via HSM_GOVERNANCE_CANARY=0"
        );
        return None;
    }
    let interval = canary_tick_interval();
    super::worker_supervisor::configure_supervision(
        "governance_canary",
        super::worker_supervisor::SupervisionPolicy::periodic(interval),
    );
    Some(super::worker_supervisor::spawn_supervised_loop(
        "governance_canary",
        move || {
            let pool = pool.clone();
            async move {
                loop {
                    match canary_tick(&pool).await {
                        Ok(()) => super::worker_supervisor::heartbeat("governance_canary"),
                        Err(error) => {
                            super::worker_supervisor::tick_failed(
                                "governance_canary",
                                "governance_canary_tick_failed",
                            );
                            tracing::warn!(
                                target: "hsm_control_liveness",
                                "governance canary tick failed: {error}"
                            );
                        }
                    }
                    tokio::time::sleep(interval).await;
                }
            }
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn fixture_company(pool: &PgPool, slug: &str) -> Uuid {
        sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
            .bind(slug)
            .fetch_one(pool)
            .await
            .expect("fixture company")
    }

    /// The production console connects as hsm_company_runtime, not as the
    /// migration owner the sqlx test pool uses — and grants differ. Running
    /// canaries under the owner proved nothing about production privileges
    /// (that gap shipped once); this pool closes it.
    async fn runtime_role_pool(pool: &PgPool) -> PgPool {
        sqlx::postgres::PgPoolOptions::new()
            .max_connections(1)
            .after_connect(|connection, _| {
                Box::pin(async move {
                    sqlx::query("SET ROLE hsm_company_runtime")
                        .execute(connection)
                        .await?;
                    Ok(())
                })
            })
            .connect_with(pool.connect_options().as_ref().clone())
            .await
            .expect("connect runtime-role pool")
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn canaries_run_under_the_production_runtime_role(pool: PgPool) {
        let company_id = fixture_company(&pool, "control-liveness-runtime-role").await;
        let runtime = runtime_role_pool(&pool).await;
        let agents_before: i64 =
            sqlx::query_scalar("SELECT count(*) FROM company_agents WHERE company_id=$1")
                .bind(company_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        let delegations_before: i64 =
            sqlx::query_scalar("SELECT count(*) FROM company_delegations WHERE company_id=$1")
                .bind(company_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        let report = run_negative_path_canaries(&runtime, company_id, "operator-test")
            .await
            .expect("canary run under runtime role");
        assert_eq!(
            report["all_ok"],
            json!(true),
            "canaries must succeed under hsm_company_runtime, not just the test owner: {report}"
        );
        let agents_after: i64 =
            sqlx::query_scalar("SELECT count(*) FROM company_agents WHERE company_id=$1")
                .bind(company_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        let delegations_after: i64 =
            sqlx::query_scalar("SELECT count(*) FROM company_delegations WHERE company_id=$1")
                .bind(company_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(
            agents_after, agents_before,
            "canary must not leak identities"
        );
        assert_eq!(
            delegations_after, delegations_before,
            "canary must not leak delegations"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn never_fired_registered_control_reports_stale(pool: PgPool) {
        let health = health_json(&pool).await;
        assert_eq!(health["ok"], json!(false));
        let stale: Vec<&str> = health["stale"]
            .as_array()
            .expect("stale list")
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        for control in REGISTERED_CONTROLS {
            if control.expected_cadence_seconds.is_some() {
                assert!(
                    stale.contains(&control.id),
                    "cadenced {} must be stale",
                    control.id
                );
            } else {
                assert!(
                    !stale.contains(&control.id),
                    "informational {} must never be stale",
                    control.id
                );
            }
        }
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn stamped_control_is_fresh_and_counts_firings(pool: PgPool) {
        let company_id = fixture_company(&pool, "control-liveness-stamp").await;
        stamp_control_heartbeat(&pool, company_id, CONTROL_CANARY_EXPIRED_DELEGATION)
            .await
            .expect("first stamp");
        stamp_control_heartbeat(&pool, company_id, CONTROL_CANARY_EXPIRED_DELEGATION)
            .await
            .expect("second stamp");
        let health = health_json(&pool).await;
        let entry = health["controls"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["control_id"] == json!(CONTROL_CANARY_EXPIRED_DELEGATION))
            .expect("registered entry")
            .clone();
        assert_eq!(entry["stale"], json!(false));
        assert_eq!(entry["fire_count"], json!(2));
        let stale: Vec<&str> = health["stale"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        assert!(!stale.contains(&CONTROL_CANARY_EXPIRED_DELEGATION));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn negative_path_canaries_observe_refusals_and_ledger_receipts(pool: PgPool) {
        let company_id = fixture_company(&pool, "control-liveness-canary").await;
        let report = run_negative_path_canaries(&pool, company_id, "operator-test")
            .await
            .expect("canary run");
        assert_eq!(report["all_ok"], json!(true), "canary report: {report}");
        let receipts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events WHERE company_id=$1 AND action='negative_path_canary'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("receipt count");
        assert_eq!(receipts, 2, "each canary must land exactly one receipt");
        // Nothing synthetic may leak out of the rolled-back probe.
        let leaked_delegations: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM company_delegations WHERE company_id=$1 AND grantor LIKE 'canary-grantor-%'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("delegation leak count");
        assert_eq!(leaked_delegations, 0);
        let leaked_agents: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM company_agents WHERE company_id=$1 AND name LIKE 'canary-%'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("agent leak count");
        assert_eq!(leaked_agents, 0);
        // Observed refusals stamp their controls: both canary controls plus the
        // actor-identity gate the unauthorized canary drove organically.
        for control in [
            CONTROL_CANARY_UNAUTHORIZED_ACTOR,
            CONTROL_CANARY_EXPIRED_DELEGATION,
            CONTROL_ACTOR_IDENTITY_GATE,
        ] {
            let fired: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM control_heartbeats WHERE company_id=$1 AND control_id=$2",
            )
            .bind(company_id)
            .bind(control)
            .fetch_one(&pool)
            .await
            .expect("heartbeat row");
            assert_eq!(fired, 1, "control {control} must be stamped");
        }
    }
}
