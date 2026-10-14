//! Dispatches verifier-backed terminal outcomes to reputation-api.

use reqwest::{redirect::Policy as RedirectPolicy, Client};
use serde_json::Value;
use sqlx::{FromRow, PgPool};
use std::time::Duration;
use uuid::Uuid;

#[derive(Debug, FromRow)]
struct ReadyOutcome {
    id: Uuid,
    payload: Value,
    idempotency_key: String,
}

fn enabled() -> bool {
    super::reputation_v1::enabled()
        && std::env::var("HSM_REPUTATION_API_KEY")
            .map(|value| !value.trim().is_empty())
            .unwrap_or(false)
}

/// Validate the service's acceptance evidence before acknowledging delivery.
fn acceptance_receipt(body: &Value) -> Result<String, String> {
    body.get("receiptId")
        .and_then(Value::as_str)
        .filter(|id| !id.trim().is_empty())
        .map(str::to_owned)
        .ok_or_else(|| "verified-outcome acceptance missing a non-empty receiptId".to_owned())
}

async fn dispatch_tick(pool: &PgPool) -> Result<(), sqlx::Error> {
    if !enabled() {
        return Ok(());
    }
    let rows = sqlx::query_as::<_, ReadyOutcome>(
        r#"SELECT id,payload,idempotency_key FROM company_reputation_outbox
           WHERE delivered_at IS NULL AND available_at<=NOW()
           ORDER BY created_at LIMIT 20"#,
    )
    .fetch_all(pool)
    .await?;
    let base = std::env::var("HSM_REPUTATION_API_URL")
        .or_else(|_| std::env::var("HSM_SENTINEL_REPUTATION_URL"))
        .unwrap_or_else(|_| "http://127.0.0.1:8091".into())
        .trim_end_matches('/')
        .to_string();
    let api_key = std::env::var("HSM_REPUTATION_API_KEY").unwrap_or_default();
    let client = match Client::builder()
        .timeout(Duration::from_secs(5))
        .redirect(RedirectPolicy::none())
        .build()
    {
        Ok(client) => client,
        Err(error) => {
            // A default-constructed fallback client would follow redirects,
            // carrying the x-api-key header to an attacker-controlled host.
            // Fail closed: skip this tick rather than dispatch with a client
            // that lacks the redirect hardening.
            tracing::error!(
                target: "hsm_reputation",
                %error,
                "failed to build reputation outbox HTTP client with redirect hardening; skipping dispatch tick"
            );
            return Ok(());
        }
    };
    for row in rows {
        let response = client
            .post(format!("{base}/v1/verified-outcomes"))
            .header("x-api-key", &api_key)
            .header("idempotency-key", &row.idempotency_key)
            .json(&row.payload)
            .send()
            .await;
        let delivery = match response {
            Ok(response) if response.status().is_success() => {
                match response.json::<Value>().await {
                    Ok(body) => acceptance_receipt(&body),
                    Err(_) => Err("invalid verified-outcome acceptance JSON".to_owned()),
                }
            }
            Ok(response) => Err(format!("HTTP {}", response.status())),
            Err(error) => Err(error.to_string()),
        };
        match delivery {
            Ok(receipt_id) => {
                sqlx::query(
                    "UPDATE company_reputation_outbox SET delivered_at=NOW(),delivery_receipt_id=$2,last_error=NULL WHERE id=$1",
                )
                .bind(row.id)
                .bind(receipt_id)
                .execute(pool)
                .await?;
            }
            Err(error) => {
                sqlx::query(
                    "UPDATE company_reputation_outbox SET attempts=attempts+1,available_at=NOW()+LEAST(interval '5 minutes',interval '5 seconds'*power(2,LEAST(attempts,6))),last_error=$2 WHERE id=$1",
                )
                .bind(row.id)
                .bind(error)
                .execute(pool)
                .await?;
            }
        }
    }
    Ok(())
}

pub fn start(pool: PgPool) -> Option<tokio::task::JoinHandle<()>> {
    if !enabled() {
        return None;
    }
    Some(super::worker_supervisor::spawn_supervised_loop(
        "reputation-outbox",
        move || {
            let pool = pool.clone();
            async move {
                loop {
                    match dispatch_tick(&pool).await {
                        Ok(()) => super::worker_supervisor::heartbeat("reputation-outbox"),
                        Err(error) => {
                            tracing::warn!(target: "hsm_reputation", %error, "reputation outbox tick failed")
                        }
                    }
                    tokio::time::sleep(Duration::from_secs(15)).await;
                }
            }
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn delivery_requires_acceptance_evidence() {
        for body in [
            json!({}),
            json!({"receiptId": null}),
            json!({"receiptId": 42}),
            json!({"receiptId": ""}),
            json!({"receiptId": "  "}),
        ] {
            assert!(
                acceptance_receipt(&body).is_err(),
                "response {body} must remain pending"
            );
        }
        assert_eq!(
            acceptance_receipt(&json!({"receiptId": "receipt-1"})).unwrap(),
            "receipt-1"
        );
    }
}
