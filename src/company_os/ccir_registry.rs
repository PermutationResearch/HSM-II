//! The CCIR halt registry (bead hsm-doctrine-ccir-halt-registry-scm3).
//!
//! A declared, per-company list of conditions that act when a matching
//! escalation envelope arrives — "events that halt the loop", in one place
//! the runtime consults, instead of env-var kill switches an operator must
//! remember mid-incident. The existing lane switches (worker_kill_switch,
//! HSM_FREEZE_MUTATIONS) stay as break-glass fallbacks; the registry is the
//! declared path.
//!
//! A condition matches an envelope on reason (and optionally source), with a
//! streak threshold for streak reasons. Its action is a closed set:
//! `advise` receipts the trip and changes nothing; the `raise_posture_*`
//! actions raise the company risk-posture dial — never lower it — and the
//! posture's existing enforcement (HITL floor, 423 dispatch gate) is the
//! actuator. That composition is deliberate: a tripped CCIR halts through
//! the same receipted mechanism an operator would use, and un-halting is
//! always a human lowering the posture.
//!
//! Arming, disarming, and ingesting through HTTP are governed (policy-scope
//! principal) and receipted (`ccir_condition_armed` / `ccir_condition_disarmed`
//! / `ccir_tripped` governance events). In-process producers call
//! [`trip_if_armed`] after recording their escalation.

use axum::extract::{Extension, Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use company_os_core::escalation::{EscalationEnvelope, ESCALATION_SCHEMA};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::types::Json as SqlxJson;
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use crate::console::ConsoleState;

use super::risk_posture::{raise_posture_tx, RiskPosture};

/// What an armed condition does when it trips.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CcirAction {
    /// Receipt the trip; change nothing.
    Advise,
    /// Raise the company posture to `elevated` (never lower).
    RaisePostureElevated,
    /// Raise the company posture to `lockdown` (never lower).
    RaisePostureLockdown,
}

impl CcirAction {
    pub fn slug(self) -> &'static str {
        match self {
            Self::Advise => "advise",
            Self::RaisePostureElevated => "raise_posture_elevated",
            Self::RaisePostureLockdown => "raise_posture_lockdown",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "advise" => Some(Self::Advise),
            "raise_posture_elevated" => Some(Self::RaisePostureElevated),
            "raise_posture_lockdown" => Some(Self::RaisePostureLockdown),
            _ => None,
        }
    }

    fn posture_target(self) -> Option<RiskPosture> {
        match self {
            Self::Advise => None,
            Self::RaisePostureElevated => Some(RiskPosture::Elevated),
            Self::RaisePostureLockdown => Some(RiskPosture::Lockdown),
        }
    }
}

/// One trip outcome, receipted and returned to the producer.
#[derive(Clone, Debug)]
pub struct CcirTrip {
    pub condition_key: String,
    pub action: CcirAction,
    /// `Some((from, to))` when the trip raised the posture; `None` for
    /// advise trips and for postures already at or above the target.
    pub posture_change: Option<(RiskPosture, RiskPosture)>,
    pub receipt_id: Uuid,
}

impl CcirTrip {
    pub fn to_json(&self) -> Value {
        json!({
            "condition_key": self.condition_key,
            "action": self.action.slug(),
            "posture_change": self.posture_change.map(|(from, to)| json!({
                "from": from.slug(),
                "to": to.slug(),
            })),
            "receipt_id": self.receipt_id,
        })
    }
}

#[derive(sqlx::FromRow)]
struct ArmedCondition {
    condition_key: String,
    min_streak: Option<i64>,
    action: String,
}

/// Evaluate an envelope against the company's armed conditions and apply the
/// actions of every match. Each trip is receipted as a `ccir_tripped`
/// governance event inside one transaction; posture only ever rises.
///
/// A row whose stored action no longer parses fails closed as
/// `raise_posture_lockdown` — a corrupt halt condition is itself an incident,
/// and the safe reading is the strictest action, receipted as such.
pub async fn trip_if_armed(
    pool: &PgPool,
    company_id: Uuid,
    envelope: &EscalationEnvelope,
) -> Result<Vec<CcirTrip>, sqlx::Error> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id).await?;
    let trips = trip_if_armed_tx(&mut tx, company_id, envelope).await?;
    tx.commit().await?;
    Ok(trips)
}

/// Evaluate and receipt a CCIR envelope on a caller-owned transaction.
///
/// HTTP ingestion uses this form after taking the canonical mutation lock and
/// revalidating the admitted principal. In-process producers keep using
/// [`trip_if_armed`], which supplies its own tenant transaction.
async fn trip_if_armed_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    envelope: &EscalationEnvelope,
) -> Result<Vec<CcirTrip>, sqlx::Error> {
    let reason = envelope.reason.slug();
    let source = envelope.source.slug();
    let streak = envelope.streak.unwrap_or(0) as i64;
    let conditions: Vec<ArmedCondition> = sqlx::query_as(
        r#"SELECT condition_key, min_streak, action
             FROM company_ccir_conditions
            WHERE company_id=$1 AND armed=true AND reason=$2
              AND (source IS NULL OR source=$3)
            ORDER BY condition_key"#,
    )
    .bind(company_id)
    .bind(reason)
    .bind(source)
    .fetch_all(&mut **tx)
    .await?;

    let mut trips = Vec::new();
    for condition in conditions {
        if envelope.streak.is_some() && streak < condition.min_streak.unwrap_or(1) {
            continue;
        }
        let action =
            CcirAction::parse(&condition.action).unwrap_or(CcirAction::RaisePostureLockdown);
        let changed_by = format!("ccir:{}", condition.condition_key);
        let posture_change = match action.posture_target() {
            Some(target) => {
                raise_posture_tx(tx, company_id, target, &changed_by, &envelope.evidence).await?
            }
            None => None,
        };
        let receipt_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO governance_events
               (company_id,actor,action,subject_type,subject_id,payload,severity,origin)
               VALUES ($1,$2,'ccir_tripped','company',$3,$4,'warning','system')
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(&changed_by)
        .bind(company_id.to_string())
        .bind(SqlxJson(json!({
            "schema": "hsm.company_os.ccir_trip.v1",
            "condition_key": condition.condition_key,
            "ccir_action": action.slug(),
            "stored_action_valid": CcirAction::parse(&condition.action).is_some(),
            "envelope": envelope.to_json(),
            "posture_change": posture_change.map(|(from, to)| json!({
                "from": from.slug(), "to": to.slug(),
            })),
        })))
        .fetch_one(&mut **tx)
        .await?;
        trips.push(CcirTrip {
            condition_key: condition.condition_key,
            action,
            posture_change,
            receipt_id,
        });
    }
    Ok(trips)
}

// ── Governed HTTP surface ───────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
struct UpsertConditionBody {
    /// Escalation reason slug the condition matches.
    reason: String,
    /// Optional escalation source slug filter.
    #[serde(default)]
    source: Option<String>,
    /// For streak reasons: minimum streak that trips. Defaults to 1.
    #[serde(default)]
    min_streak: Option<i64>,
    /// "advise" | "raise_posture_elevated" | "raise_posture_lockdown"
    action: String,
    /// Arm (true) or disarm (false). Defaults to armed.
    #[serde(default = "default_armed")]
    armed: bool,
}

fn default_armed() -> bool {
    true
}

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/ccir",
            get(list_conditions),
        )
        .route(
            "/api/company/companies/:company_id/ccir/:condition_key",
            put(upsert_condition),
        )
        .route(
            "/api/company/companies/:company_id/ccir/ingest",
            post(ingest_escalation),
        )
}

async fn list_conditions(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    super::http_ops::require_company_read_principal(pool, company_id, &headers).await?;
    let mut tx = company_os_core::database::begin_read_only_tenant_transaction(pool, company_id)
        .await
        .map_err(db_err)?;
    let rows: Vec<(String, String, Option<String>, Option<i64>, String, bool)> = sqlx::query_as(
        r#"SELECT condition_key, reason, source, min_streak, action, armed
             FROM company_ccir_conditions
            WHERE company_id=$1 ORDER BY condition_key"#,
    )
    .bind(company_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(db_err)?;
    tx.commit().await.map_err(db_err)?;
    let conditions: Vec<Value> = rows
        .into_iter()
        .map(
            |(condition_key, reason, source, min_streak, action, armed)| {
                json!({
                    "condition_key": condition_key,
                    "reason": reason,
                    "source": source,
                    "min_streak": min_streak,
                    "action": action,
                    "armed": armed,
                })
            },
        )
        .collect();
    Ok(Json(json!({ "conditions": conditions })))
}

/// Arm, re-arm, retune, or disarm one condition. Governed and receipted in
/// both directions — disarming a halt condition is exactly as consequential
/// as arming one.
async fn upsert_condition(
    State(st): State<ConsoleState>,
    Path((company_id, condition_key)): Path<(Uuid, String)>,
    headers: HeaderMap,
    Json(body): Json<UpsertConditionBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let condition_key = condition_key.trim().to_string();
    if condition_key.is_empty() || condition_key.len() > 120 {
        return Err(bad_request("condition_key must be 1..=120 bytes"));
    }
    if CcirAction::parse(body.action.trim()).is_none() {
        return Err(bad_request(
            "action must be one of: advise, raise_posture_elevated, raise_posture_lockdown",
        ));
    }
    if body.min_streak.is_some_and(|value| value < 1) {
        return Err(bad_request("min_streak must be >= 1"));
    }
    let reason = body.reason.trim().to_string();
    if reason.is_empty() || reason.len() > 120 {
        return Err(bad_request("reason must be 1..=120 bytes"));
    }
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(db_err)?;
    super::http_ops::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_POLICY,
    )
    .await?;
    let (actor, governance) = super::tool_catalog::require_governed_principal_tx(
        &mut tx,
        company_id,
        &headers,
        super::work_package_governance::SCOPE_POLICY,
    )
    .await?;
    sqlx::query(
        r#"INSERT INTO company_ccir_conditions
           (company_id,condition_key,reason,source,min_streak,action,armed,created_by)
           VALUES ($1,$2,$3,$4,$5,$6,$7,$8)
           ON CONFLICT (company_id,condition_key) DO UPDATE SET
             reason=EXCLUDED.reason, source=EXCLUDED.source,
             min_streak=EXCLUDED.min_streak, action=EXCLUDED.action,
             armed=EXCLUDED.armed, updated_at=now()"#,
    )
    .bind(company_id)
    .bind(&condition_key)
    .bind(&reason)
    .bind(
        body.source
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty()),
    )
    .bind(body.min_streak)
    .bind(body.action.trim())
    .bind(body.armed)
    .bind(&actor)
    .execute(&mut *tx)
    .await
    .map_err(db_err)?;
    let receipt_action = if body.armed {
        "ccir_condition_armed"
    } else {
        "ccir_condition_disarmed"
    };
    let receipt_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO governance_events
           (company_id,actor,action,subject_type,subject_id,payload,severity,origin)
           VALUES ($1,$2,$3,'company',$4,$5,'info','system')
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(&actor)
    .bind(receipt_action)
    .bind(company_id.to_string())
    .bind(SqlxJson(json!({
        "condition_key": condition_key,
        "reason": reason,
        "source": body.source,
        "min_streak": body.min_streak,
        "ccir_action": body.action.trim(),
        "armed": body.armed,
        "governance": governance,
    })))
    .fetch_one(&mut *tx)
    .await
    .map_err(db_err)?;
    tx.commit().await.map_err(db_err)?;
    Ok(Json(json!({
        "condition_key": condition_key,
        "armed": body.armed,
        "receipt_id": receipt_id,
    })))
}

/// Governed out-of-process ingest: a daemon or external producer posts an
/// escalation envelope; matching armed conditions trip. The envelope is
/// re-validated through `EscalationEnvelope::new` so HTTP callers get the
/// same bounds as in-process producers.
async fn ingest_escalation(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(mut body): Json<Value>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    admission.require_company(company_id)?;
    if let Some(schema) = body.get("schema").and_then(Value::as_str) {
        if schema != ESCALATION_SCHEMA {
            return Err(bad_request("unrecognized escalation schema"));
        }
        body.as_object_mut().map(|obj| obj.remove("schema"));
    }
    let parsed: EscalationEnvelope = serde_json::from_value(body)
        .map_err(|error| bad_request(&format!("malformed escalation envelope: {error}")))?;
    let envelope = EscalationEnvelope::new(
        parsed.source,
        parsed.scope,
        &parsed.scope_id,
        parsed.reason,
        parsed.streak,
        parsed.threshold,
        &parsed.evidence,
        parsed.requested_authority,
    )
    .map_err(|rejection| bad_request(&rejection.to_string()))?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(db_err)?;
    super::http_ops::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_POLICY,
    )
    .await?;
    super::tool_catalog::require_governed_principal_revalidation_tx(
        &mut tx,
        company_id,
        &headers,
        super::work_package_governance::SCOPE_POLICY,
    )
    .await?;
    let trips = trip_if_armed_tx(&mut tx, company_id, &envelope)
        .await
        .map_err(db_err)?;
    tx.commit().await.map_err(db_err)?;
    Ok(Json(json!({
        "tripped": trips.iter().map(CcirTrip::to_json).collect::<Vec<_>>(),
    })))
}

fn no_db() -> (StatusCode, Json<Value>) {
    (
        StatusCode::SERVICE_UNAVAILABLE,
        Json(json!({ "error": "company database unavailable" })),
    )
}

fn db_err(error: sqlx::Error) -> (StatusCode, Json<Value>) {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({ "error": error.to_string() })),
    )
}

fn bad_request(detail: &str) -> (StatusCode, Json<Value>) {
    (
        StatusCode::BAD_REQUEST,
        Json(json!({ "error": detail, "code": "ccir_request_invalid" })),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use company_os_core::escalation::{
        EscalationReason, EscalationScope, EscalationSource, RequestedAuthority,
    };

    fn streak_envelope(streak: u64) -> EscalationEnvelope {
        EscalationEnvelope::new(
            EscalationSource::AgentToolReceipts,
            EscalationScope::Company,
            "company-test",
            EscalationReason::ConsecutiveFailureStreak,
            Some(streak),
            Some(2),
            "governance_event:receipt-test",
            RequestedAuthority::Advise,
        )
        .unwrap()
    }

    async fn seed_company(pool: &PgPool, slug: &str) -> Uuid {
        sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
            .bind(slug)
            .fetch_one(pool)
            .await
            .unwrap()
    }

    async fn arm_directly(
        pool: &PgPool,
        company_id: Uuid,
        key: &str,
        reason: &str,
        min_streak: Option<i64>,
        action: &str,
    ) {
        sqlx::query(
            r#"INSERT INTO company_ccir_conditions
               (company_id,condition_key,reason,source,min_streak,action,created_by)
               VALUES ($1,$2,$3,NULL,$4,$5,'test')"#,
        )
        .bind(company_id)
        .bind(key)
        .bind(reason)
        .bind(min_streak)
        .bind(action)
        .execute(pool)
        .await
        .unwrap();
    }

    async fn posture_level(pool: &PgPool, company_id: Uuid) -> Option<String> {
        sqlx::query_scalar("SELECT metadata->'risk_posture'->>'level' FROM companies WHERE id=$1")
            .bind(company_id)
            .fetch_one(pool)
            .await
            .unwrap()
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn armed_ccir_trips_raises_posture_and_receipts(pool: PgPool) {
        let company_id = seed_company(&pool, "ccir-trip-lockdown").await;
        arm_directly(
            &pool,
            company_id,
            "tool-failure-streak",
            "consecutive_failure_streak",
            Some(3),
            "raise_posture_lockdown",
        )
        .await;

        // Below threshold: no trip, posture untouched.
        let below = trip_if_armed(&pool, company_id, &streak_envelope(2))
            .await
            .unwrap();
        assert!(below.is_empty());
        assert_eq!(posture_level(&pool, company_id).await, None);

        // At threshold: trips, raises posture to lockdown, receipts.
        let trips = trip_if_armed(&pool, company_id, &streak_envelope(3))
            .await
            .unwrap();
        assert_eq!(trips.len(), 1);
        assert_eq!(trips[0].action, CcirAction::RaisePostureLockdown);
        assert_eq!(
            trips[0].posture_change,
            Some((RiskPosture::Normal, RiskPosture::Lockdown))
        );
        assert_eq!(
            posture_level(&pool, company_id).await.as_deref(),
            Some("lockdown")
        );
        let receipts: Vec<SqlxJson<Value>> = sqlx::query_scalar(
            "SELECT payload FROM governance_events WHERE company_id=$1 AND action='ccir_tripped'",
        )
        .bind(company_id)
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(receipts.len(), 1);
        assert_eq!(receipts[0].0["condition_key"], "tool-failure-streak");
        assert_eq!(
            receipts[0].0["envelope"]["reason"],
            "consecutive_failure_streak"
        );

        // A second trip at an already-raised posture still receipts, but
        // reports no posture change: the trip is a fact even when the dial
        // is already at the ceiling.
        let again = trip_if_armed(&pool, company_id, &streak_envelope(5))
            .await
            .unwrap();
        assert_eq!(again.len(), 1);
        assert_eq!(again[0].posture_change, None);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn advise_trips_receipt_without_touching_posture(pool: PgPool) {
        let company_id = seed_company(&pool, "ccir-advise").await;
        arm_directly(
            &pool,
            company_id,
            "sla-watch",
            "sla_deadline_elapsed",
            None,
            "advise",
        )
        .await;
        let envelope = EscalationEnvelope::new(
            EscalationSource::TaskSla,
            EscalationScope::Task,
            "task-x",
            EscalationReason::SlaDeadlineElapsed,
            None,
            None,
            "/api/company/tasks/x/sla",
            RequestedAuthority::Pause,
        )
        .unwrap();
        let trips = trip_if_armed(&pool, company_id, &envelope).await.unwrap();
        assert_eq!(trips.len(), 1);
        assert_eq!(trips[0].action, CcirAction::Advise);
        assert_eq!(trips[0].posture_change, None);
        assert_eq!(posture_level(&pool, company_id).await, None);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn disarmed_condition_never_trips(pool: PgPool) {
        let company_id = seed_company(&pool, "ccir-disarmed").await;
        arm_directly(
            &pool,
            company_id,
            "streaks",
            "consecutive_failure_streak",
            Some(1),
            "raise_posture_lockdown",
        )
        .await;
        sqlx::query("UPDATE company_ccir_conditions SET armed=false WHERE company_id=$1")
            .bind(company_id)
            .execute(&pool)
            .await
            .unwrap();
        let trips = trip_if_armed(&pool, company_id, &streak_envelope(10))
            .await
            .unwrap();
        assert!(trips.is_empty());
        assert_eq!(posture_level(&pool, company_id).await, None);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn ungoverned_arm_and_ingest_are_refused(pool: PgPool) {
        use axum::body::{to_bytes, Body};
        use axum::http::{Method, Request};
        use tower::ServiceExt;

        let company_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO companies (slug,display_name,metadata)
               VALUES ('ccir-auth-gate','ccir-auth-gate',
                 jsonb_build_object('work_package_policy',jsonb_build_object(
                   'require_principal_token',true,'enforce_delegation',true)))
               RETURNING id"#,
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-ccir-auth-gate"),
            Some(pool.clone()),
        );
        for (method, uri, body) in [
            (
                Method::PUT,
                format!("/api/company/companies/{company_id}/ccir/streaks"),
                json!({"reason":"consecutive_failure_streak","action":"advise"}),
            ),
            (
                Method::POST,
                format!("/api/company/companies/{company_id}/ccir/ingest"),
                streak_envelope(3).to_json(),
            ),
        ] {
            let response = crate::console::console_router(state.clone())
                .oneshot(
                    Request::builder()
                        .method(method)
                        .uri(uri.as_str())
                        .header("content-type", "application/json")
                        .body(Body::from(body.to_string()))
                        .unwrap(),
                )
                .await
                .unwrap();
            let status = response.status();
            let bytes = to_bytes(response.into_body(), 1 << 20).await.unwrap();
            assert_eq!(
                status,
                StatusCode::UNAUTHORIZED,
                "{uri} must refuse ungoverned callers: {}",
                String::from_utf8_lossy(&bytes)
            );
        }
        let count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*)::bigint FROM company_ccir_conditions WHERE company_id=$1",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(count, 0, "no condition may land ungoverned");
    }
}
