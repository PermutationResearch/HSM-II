use reqwest::Client;
use serde::de::DeserializeOwned;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::{types::Json as SqlxJson, PgPool, Postgres, Transaction};
use uuid::Uuid;

use crate::company_os::{
    connectors::decrypt_auth_state_stored,
    review_delivery::{
        ConnectorDeliveryReceipt, ConnectorIdentity, ConnectorResolution, DeliveryDestination,
        ReviewDeliveryConnector, ReviewDeliveryPreview,
    },
};

const MAX_CONNECTOR_RESPONSE_BYTES: usize = 64 * 1024;

#[derive(sqlx::FromRow)]
struct ConfigRow {
    connector_id: Uuid,
    provider: String,
    endpoint: String,
    policy: SqlxJson<Value>,
    connector_updated_at: String,
    account_id: Uuid,
    config_meta: SqlxJson<Value>,
    auth_state: SqlxJson<Value>,
    account_updated_at: String,
}

impl ConfigRow {
    fn identity(&self) -> Result<ConnectorIdentity, String> {
        let proof = json!({
            "connector_id": self.connector_id,
            "provider": self.provider,
            "endpoint": self.endpoint,
            "policy": self.policy.0,
            "connector_updated_at": self.connector_updated_at,
            "account_id": self.account_id,
            "config_meta": self.config_meta.0,
            "auth_state": self.auth_state.0,
            "account_updated_at": self.account_updated_at,
        });
        let encoded = serde_json::to_vec(&proof).map_err(|error| error.to_string())?;
        Ok(ConnectorIdentity {
            connector_id: self.connector_id,
            account_id: self.account_id,
            provider: self.provider.clone(),
            config_digest: format!("{:x}", Sha256::digest(encoded)),
        })
    }
}

async fn load_config_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    destination: &DeliveryDestination,
) -> Result<ConfigRow, String> {
    sqlx::query_as(
        r#"SELECT c.id connector_id,c.provider_key provider,c.base_url endpoint,c.policy,
                  c.updated_at::text connector_updated_at,a.id account_id,a.config_meta,
                  a.auth_state,a.updated_at::text account_updated_at
           FROM company_connectors c
           JOIN connector_accounts a ON a.company_id=c.company_id
             AND a.provider=c.provider_key AND a.account_ref=$3 AND a.status='active'
           WHERE c.company_id=$1 AND c.connector_key=$2
             AND c.status IN ('configured','active')
             AND c.policy @> '{"review_delivery_enabled":true}'::jsonb
           FOR SHARE OF c,a"#,
    )
    .bind(company_id)
    .bind(&destination.connector_key)
    .bind(&destination.account_ref)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|error| error.to_string())?
    .ok_or_else(|| "approved server-side review delivery connector is not configured".into())
}

pub(super) async fn current_identity_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    destination: &DeliveryDestination,
) -> Result<ConnectorIdentity, String> {
    load_config_tx(tx, company_id, destination)
        .await?
        .identity()
}

#[derive(Debug)]
pub(super) struct HttpReviewConnector {
    client: Client,
    endpoint: String,
    bearer: Option<String>,
}

async fn bounded_json<T: DeserializeOwned>(mut response: reqwest::Response) -> Result<T, String> {
    if response
        .content_length()
        .is_some_and(|length| length > MAX_CONNECTOR_RESPONSE_BYTES as u64)
    {
        return Err("connector response exceeds 64 KiB".into());
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|error| error.to_string())? {
        if bytes.len().saturating_add(chunk.len()) > MAX_CONNECTOR_RESPONSE_BYTES {
            return Err("connector response exceeds 64 KiB".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).map_err(|error| error.to_string())
}

impl ReviewDeliveryConnector for HttpReviewConnector {
    async fn deliver(
        &mut self,
        idempotency_key: &str,
        preview: &ReviewDeliveryPreview,
    ) -> Result<ConnectorDeliveryReceipt, String> {
        let mut request = self
            .client
            .post(&self.endpoint)
            .header("Idempotency-Key", idempotency_key)
            .json(&json!({"operation":"deliver","preview":preview}));
        if let Some(token) = &self.bearer {
            request = request.bearer_auth(token);
        }
        let response = request.send().await.map_err(|error| error.to_string())?;
        if !response.status().is_success() {
            return Err(format!("connector returned HTTP {}", response.status()));
        }
        bounded_json(response).await
    }

    async fn synchronize(&mut self, remote_id: &str) -> Result<ConnectorResolution, String> {
        let mut request = self
            .client
            .post(&self.endpoint)
            .json(&json!({"operation":"synchronize","remote_id":remote_id}));
        if let Some(token) = &self.bearer {
            request = request.bearer_auth(token);
        }
        let response = request.send().await.map_err(|error| error.to_string())?;
        if !response.status().is_success() {
            return Err(format!("connector returned HTTP {}", response.status()));
        }
        bounded_json(response).await
    }
}

pub(super) async fn configured_connector(
    pool: &PgPool,
    company_id: Uuid,
    destination: &DeliveryDestination,
    expected: &ConnectorIdentity,
) -> Result<HttpReviewConnector, String> {
    let mut tx = pool.begin().await.map_err(|error| error.to_string())?;
    let row = load_config_tx(&mut tx, company_id, destination).await?;
    if row.identity()? != *expected {
        return Err("review delivery connector configuration changed after preview".into());
    }
    tx.commit().await.map_err(|error| error.to_string())?;
    let auth = decrypt_auth_state_stored(
        company_id,
        &row.provider,
        &destination.account_ref,
        &row.auth_state.0,
    )?;
    let bearer = auth
        .get("access_token")
        .and_then(Value::as_str)
        .map(str::to_string);
    let client = crate::company_os::openapi_connector::pinned_public_client(&row.endpoint).await?;
    Ok(HttpReviewConnector {
        client,
        endpoint: row.endpoint,
        bearer,
    })
}
