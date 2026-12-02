//! Company-wide business-data policies for the server-owned reporting operation.

use super::domain::DomainRequest;
use axum::{http::StatusCode, Json};
use serde_json::{json, Value};
use sqlx::{types::Json as SqlxJson, Postgres, Transaction};
use uuid::Uuid;

use super::super::db_err;

pub(super) const PURPOSE: &str = "external_report";

pub(super) fn refusal(code: &str, status: StatusCode, message: &str) -> (StatusCode, Json<Value>) {
    (
        status,
        Json(json!({"error": message, "code": code, "reason_code": code})),
    )
}

/// Scope is company/action authority plus tenant-wide entity/use policies. No
/// principal-specific source or field grant is implied by this existing schema.
pub(super) async fn admit_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    request: &DomainRequest,
) -> Result<Value, (StatusCode, Json<Value>)> {
    if request.context().company_id != company_id {
        return Err(refusal(
            "compiler_company_mismatch",
            StatusCode::FORBIDDEN,
            "compiled tenant differs from the admitted company",
        ));
    }
    let source_exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM company_business_sources WHERE company_id=$1 AND id=$2)",
    )
    .bind(company_id)
    .bind(request.context().source_id)
    .fetch_one(&mut **tx)
    .await
    .map_err(|error| db_err("compiled analytics source ownership", error))?;
    if !source_exists {
        return Err(refusal(
            "business_source_not_found",
            StatusCode::NOT_FOUND,
            "business source not found in the admitted company",
        ));
    }
    let mut scopes = request.policy_scopes();
    scopes.sort_unstable();
    let policies: Vec<SqlxJson<Value>> = sqlx::query_scalar(
        r#"SELECT jsonb_build_object('id',policy.id,'scope_kind',policy.scope_kind,
                  'purpose',policy.purpose,'effect',policy.effect,'version',policy.version)
             FROM company_business_data_policy_heads head
             JOIN company_business_data_policy_versions policy
               ON policy.company_id=head.company_id AND policy.id=head.policy_id
            WHERE head.company_id=$1 AND head.scope_kind=ANY($2::text[])
              AND head.purpose IN ($3,'*')
            ORDER BY policy.scope_kind,policy.purpose,policy.id"#,
    )
    .bind(company_id)
    .bind(&scopes)
    .bind(PURPOSE)
    .fetch_all(&mut **tx)
    .await
    .map_err(|error| db_err("compiled analytics purpose policies", error))?;
    for scope in &scopes {
        let matching: Vec<_> = policies
            .iter()
            .filter(|policy| policy.0["scope_kind"] == *scope)
            .collect();
        if matching.iter().any(|policy| policy.0["effect"] == "deny") {
            return Err(refusal(
                "business_data_policy_denied",
                StatusCode::FORBIDDEN,
                &format!("{scope} data is denied for {PURPOSE}"),
            ));
        }
        if !matching.iter().any(|policy| policy.0["effect"] == "allow") {
            return Err(refusal(
                "business_data_policy_required",
                StatusCode::FORBIDDEN,
                &format!("an explicit {scope} allow policy is required for {PURPOSE}"),
            ));
        }
    }
    Ok(json!({
        "purpose": PURPOSE, "scopes": scopes, "source_id": request.context().source_id,
        "policy_versions": policies.into_iter().map(|policy| policy.0).collect::<Vec<_>>()
    }))
}
