//! The company risk-posture dial (bead hsm-doctrine-risk-posture-dial-qava).
//!
//! One declared posture per company — `normal`, `elevated`, or `lockdown` —
//! that FLOORS approval behaviour system-wide in a single move, instead of
//! "we're in an incident" meaning an operator flips env vars per lane. The
//! posture is stored on `companies.metadata->'risk_posture'`, changed only
//! through the governed endpoint below (policy-scope principal, receipted),
//! and consulted by the HITL scheduler and the worker dispatch path.
//!
//! Posture is a floor, never a relaxation: it can only make the per-tuple
//! HITL preferences stricter, and `normal` changes nothing. Reading fails
//! closed — a stored level this build does not recognise is treated as
//! `lockdown`, because a corrupt or forged posture document is itself an
//! incident, and the safe reading of "posture unknown" is "assume the
//! strictest one someone may have declared".
//!
//! Raising the posture may later be automated (a tripped CCIR raises it —
//! sibling bead hsm-doctrine-ccir-halt-registry-scm3); lowering it is always
//! a human act through the governed endpoint.

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, put};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::types::Json as SqlxJson;
use sqlx::PgPool;
use uuid::Uuid;

use crate::console::ConsoleState;

/// Key inside `companies.metadata` holding the posture document.
pub const POSTURE_METADATA_KEY: &str = "risk_posture";

/// The three declared postures, strictest last.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum RiskPosture {
    /// Today's behaviour, unchanged. The absent-document default.
    Normal,
    /// Heightened review: HITL `auto` is treated as `ask`. Dispatch still
    /// admits.
    Elevated,
    /// Incident stance: every HITL decision surfaces to a human and worker
    /// dispatch refuses outright (receipted).
    Lockdown,
}

impl RiskPosture {
    pub fn slug(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::Elevated => "elevated",
            Self::Lockdown => "lockdown",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "normal" => Some(Self::Normal),
            "elevated" => Some(Self::Elevated),
            "lockdown" => Some(Self::Lockdown),
            _ => None,
        }
    }

    /// Whether worker dispatch must refuse under this posture.
    pub fn refuses_dispatch(self) -> bool {
        matches!(self, Self::Lockdown)
    }
}

/// Read a company's posture. Absent document → `Normal`; a document whose
/// `level` this build cannot parse → `Lockdown` (fail closed, see module
/// docs). Unknown company → `Normal`, because admission guards own 404s.
pub async fn company_posture(pool: &PgPool, company_id: Uuid) -> Result<RiskPosture, sqlx::Error> {
    let level: Option<Option<String>> = sqlx::query_scalar(&format!(
        "SELECT metadata->'{POSTURE_METADATA_KEY}'->>'level' FROM companies WHERE id = $1"
    ))
    .bind(company_id)
    .fetch_optional(pool)
    .await?;
    Ok(match level.flatten() {
        None => RiskPosture::Normal,
        Some(raw) => RiskPosture::parse(&raw).unwrap_or(RiskPosture::Lockdown),
    })
}

/// Raise (never lower) a company's posture inside the caller's transaction.
///
/// Returns `Some((from, to))` when the posture actually rose and `None` when
/// it was already at or above the target. The caller owns the receipt — this
/// helper only moves the dial, and only upward: automated raisers (a tripped
/// CCIR — bead hsm-doctrine-ccir-halt-registry-scm3) get monotonic authority,
/// while lowering stays a human act on the governed endpoint.
pub async fn raise_posture_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    target: RiskPosture,
    changed_by: &str,
    reason: &str,
) -> Result<Option<(RiskPosture, RiskPosture)>, sqlx::Error> {
    let level: Option<Option<String>> = sqlx::query_scalar(&format!(
        "SELECT metadata->'{POSTURE_METADATA_KEY}'->>'level' FROM companies WHERE id = $1 FOR UPDATE"
    ))
    .bind(company_id)
    .fetch_optional(&mut **tx)
    .await?;
    let current = match level.flatten() {
        None => RiskPosture::Normal,
        Some(raw) => RiskPosture::parse(&raw).unwrap_or(RiskPosture::Lockdown),
    };
    if current >= target {
        return Ok(None);
    }
    let document = json!({
        "level": target.slug(),
        "reason": reason,
        "changed_by": changed_by,
        "changed_at": chrono::Utc::now().to_rfc3339(),
        "previous_level": current.slug(),
    });
    sqlx::query(
        &format!(
            "UPDATE companies SET metadata = jsonb_set(COALESCE(metadata,'{{}}'::jsonb), '{{{POSTURE_METADATA_KEY}}}', $2::jsonb, true) WHERE id = $1"
        ),
    )
    .bind(company_id)
    .bind(SqlxJson(document))
    .execute(&mut **tx)
    .await?;
    Ok(Some((current, target)))
}

/// Apply the posture floor to a resolved HITL decision.
///
/// Returns the (possibly overridden) pause decision and reason. The
/// per-tuple preference decided first; this only ever tightens it.
pub fn floor_hitl_decision(
    posture: RiskPosture,
    decided_pause: bool,
    decided_reason: String,
    mode: &str,
    risk_score: f64,
    risk_threshold: f64,
) -> (bool, String) {
    match posture {
        RiskPosture::Normal => (decided_pause, decided_reason),
        RiskPosture::Elevated => {
            if mode == "auto" && !decided_pause && risk_score >= risk_threshold {
                (
                    true,
                    format!(
                        "posture=elevated floors mode=auto to ask: risk_score={risk_score:.2} >= threshold={risk_threshold:.2}"
                    ),
                )
            } else {
                (decided_pause, decided_reason)
            }
        }
        RiskPosture::Lockdown => (
            true,
            "posture=lockdown: every action surfaces to a human".into(),
        ),
    }
}

#[derive(Debug, Deserialize)]
struct SetPostureBody {
    /// "normal" | "elevated" | "lockdown"
    level: String,
    #[serde(default)]
    reason: String,
}

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/risk-posture",
            get(get_posture),
        )
        .route(
            "/api/company/companies/:company_id/risk-posture",
            put(put_posture),
        )
}

async fn get_posture(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let doc: Option<Option<SqlxJson<Value>>> = sqlx::query_scalar(&format!(
        "SELECT metadata->'{POSTURE_METADATA_KEY}' FROM companies WHERE id = $1"
    ))
    .bind(company_id)
    .fetch_optional(pool)
    .await
    .map_err(db_err)?;
    let Some(doc) = doc else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "company not found" })),
        ));
    };
    let posture = company_posture(pool, company_id).await.map_err(db_err)?;
    Ok(Json(json!({
        "level": posture.slug(),
        "document": doc.map(|SqlxJson(v)| v),
    })))
}

/// Change the posture. Governed: policy-scope principal, mutation-authority
/// lock, and a `governance_events` receipt for every change — raising and
/// lowering alike. There is deliberately no ungoverned path: "a non-operator
/// attempt to lower posture" fails here at the principal gate.
async fn put_posture(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<SetPostureBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let Some(level) = RiskPosture::parse(body.level.trim()) else {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": "level must be one of: normal, elevated, lockdown",
                "code": "posture_level_unknown",
            })),
        ));
    };
    let reason = body.reason.trim();
    if reason.len() > 1024 {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "reason exceeds 1024 bytes" })),
        ));
    }
    let mut tx = pool.begin().await.map_err(db_err)?;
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
    let previous = company_posture(pool, company_id).await.map_err(db_err)?;
    let document = json!({
        "level": level.slug(),
        "reason": reason,
        "changed_by": actor,
        "changed_at": chrono::Utc::now().to_rfc3339(),
        "previous_level": previous.slug(),
    });
    let updated = sqlx::query(
        &format!(
            "UPDATE companies SET metadata = jsonb_set(COALESCE(metadata,'{{}}'::jsonb), '{{{POSTURE_METADATA_KEY}}}', $2::jsonb, true) WHERE id = $1"
        ),
    )
    .bind(company_id)
    .bind(SqlxJson(document.clone()))
    .execute(&mut *tx)
    .await
    .map_err(db_err)?;
    if updated.rows_affected() == 0 {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "company not found" })),
        ));
    }
    let receipt_id = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO governance_events
           (company_id,actor,action,subject_type,subject_id,payload,severity,origin)
           VALUES ($1,$2,'risk_posture_changed','company',$3,$4,'info','system')
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(&actor)
    .bind(company_id.to_string())
    .bind(SqlxJson(json!({
        "from": previous.slug(),
        "to": level.slug(),
        "reason": reason,
        "governance": governance,
    })))
    .fetch_one(&mut *tx)
    .await
    .map_err(db_err)?;
    tx.commit().await.map_err(db_err)?;
    Ok(Json(json!({
        "level": level.slug(),
        "previous_level": previous.slug(),
        "receipt_id": receipt_id,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_round_trips_and_orders() {
        for posture in [
            RiskPosture::Normal,
            RiskPosture::Elevated,
            RiskPosture::Lockdown,
        ] {
            assert_eq!(RiskPosture::parse(posture.slug()), Some(posture));
        }
        assert!(RiskPosture::Normal < RiskPosture::Elevated);
        assert!(RiskPosture::Elevated < RiskPosture::Lockdown);
        assert_eq!(RiskPosture::parse("panic"), None);
    }

    #[test]
    fn floor_normal_changes_nothing() {
        let (pause, reason) = floor_hitl_decision(
            RiskPosture::Normal,
            false,
            "mode=auto: always proceed".into(),
            "auto",
            0.9,
            0.5,
        );
        assert!(!pause);
        assert_eq!(reason, "mode=auto: always proceed");
    }

    #[test]
    fn floor_elevated_treats_auto_as_ask() {
        // Above threshold: the floor pauses what auto would have waved through.
        let (pause, reason) = floor_hitl_decision(
            RiskPosture::Elevated,
            false,
            "auto".into(),
            "auto",
            0.9,
            0.5,
        );
        assert!(pause);
        assert!(reason.contains("posture=elevated"));
        // Below threshold: ask semantics proceed, floor stays silent.
        let (pause, _) = floor_hitl_decision(
            RiskPosture::Elevated,
            false,
            "auto".into(),
            "auto",
            0.2,
            0.5,
        );
        assert!(!pause);
        // Non-auto modes are untouched: the floor never relaxes ask/always_ask.
        let (pause, reason) = floor_hitl_decision(
            RiskPosture::Elevated,
            true,
            "ask paused".into(),
            "ask",
            0.9,
            0.5,
        );
        assert!(pause);
        assert_eq!(reason, "ask paused");
    }

    #[test]
    fn floor_lockdown_always_pauses() {
        for mode in ["auto", "ask", "always_ask"] {
            let (pause, reason) = floor_hitl_decision(
                RiskPosture::Lockdown,
                false,
                "proceed".into(),
                mode,
                0.0,
                0.5,
            );
            assert!(pause, "mode {mode} must pause under lockdown");
            assert!(reason.contains("lockdown"));
        }
    }
}
