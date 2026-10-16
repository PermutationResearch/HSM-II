// External principal credential authentication is intentionally a fixture seam.

use axum::{http::StatusCode, Json};
use serde_json::{json, Value};
fn db_err(context: &str, error: sqlx::Error) -> (StatusCode, Json<Value>) {
    eprintln!("{context}: {error}");
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({"error":"database"})),
    )
}
fn no_db() -> (StatusCode, Json<Value>) {
    (
        StatusCode::SERVICE_UNAVAILABLE,
        Json(json!({"error":"no_database"})),
    )
}
mod work_package_governance {
    use sqlx::{Postgres, Transaction};
    use uuid::Uuid;
    pub fn hash_principal_token(value: &str) -> String {
        use sha2::{Digest, Sha256};
        format!("{:x}", Sha256::digest(value.as_bytes()))
    }
    pub fn mint_principal_token() -> String {
        format!(
            "hsmp_{}{}",
            Uuid::new_v4().simple(),
            Uuid::new_v4().simple()
        )
    }
    pub async fn verify_principal_token_read_only_tx(
        tx: &mut Transaction<'_, Postgres>,
        company: Uuid,
        token: &str,
    ) -> Result<Option<(Uuid, String)>, sqlx::Error> {
        let id = match token {
            "human-test" => "10000000-0000-0000-0000-000000000006",
            "bridge-test" => "10000000-0000-0000-0000-000000000009",
            _ => return Ok(None),
        };
        let row:Option<Uuid>=sqlx::query_scalar("SELECT id FROM company_principal_tokens WHERE company_id=$1 AND id=$2::uuid AND status='active' AND expires_at>clock_timestamp()").bind(company).bind(id).fetch_optional(&mut **tx).await?;
        Ok(row.map(|id| {
            (
                id,
                if token == "human-test" {
                    "human-membership:owner"
                } else {
                    "mcp-bridge"
                }
                .to_owned(),
            )
        }))
    }
}
#[cfg(test)]
#[path = "lifecycle.rs"]
mod lifecycle;
#[path = "../../src/company_os/outside_agents.rs"]
mod outside_agents;
