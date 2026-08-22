//! Request-to-event provenance for Company OS mutation transactions.
//!
//! The immutable event triggers intentionally keep provenance nullable for
//! historical and internal callers that predate command envelopes.  HTTP
//! callers that opt into `Idempotency-Key` get a complete transaction-local
//! envelope: a validated (or server-generated) causation UUID, a validated (or
//! server-generated) correlation UUID, and the bounded retry key.  The values
//! are installed with `is_local = true`, so a pooled connection cannot leak one
//! request's identity into another transaction.

use axum::{http::HeaderMap, http::StatusCode, Json};
use serde_json::{json, Value};
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

const IDEMPOTENCY_HEADER: &str = "idempotency-key";
const CAUSATION_HEADER: &str = "x-causation-id";
const CORRELATION_HEADER: &str = "x-correlation-id";
const MAX_IDEMPOTENCY_KEY_BYTES: usize = 512;

pub(crate) type ApiError = (StatusCode, Json<Value>);

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct EventProvenance {
    pub(crate) causation_id: Uuid,
    pub(crate) correlation_id: Uuid,
    pub(crate) idempotency_key: String,
}

impl EventProvenance {
    /// Parse the opt-in HTTP envelope without touching the database.
    ///
    /// A request that does not provide `Idempotency-Key` remains a legacy
    /// nullable-provenance request.  Supplying either UUID header without the
    /// key is rejected rather than silently recording a misleading partial
    /// envelope.
    pub(crate) fn from_headers(headers: &HeaderMap) -> Result<Option<Self>, ApiError> {
        let idempotency_key = header_text(headers, IDEMPOTENCY_HEADER)?;
        let causation = header_text(headers, CAUSATION_HEADER)?;
        let correlation = header_text(headers, CORRELATION_HEADER)?;

        let Some(idempotency_key) = idempotency_key else {
            if causation.is_some() || correlation.is_some() {
                return Err(invalid_header(
                    "X-Causation-Id and X-Correlation-Id require Idempotency-Key",
                ));
            }
            return Ok(None);
        };
        if idempotency_key.len() > MAX_IDEMPOTENCY_KEY_BYTES {
            return Err(invalid_header("Idempotency-Key exceeds 512 bytes"));
        }

        let causation_id = parse_uuid(causation, CAUSATION_HEADER)?.unwrap_or_else(Uuid::new_v4);
        let correlation_id =
            parse_uuid(correlation, CORRELATION_HEADER)?.unwrap_or_else(Uuid::new_v4);

        Ok(Some(Self {
            causation_id,
            correlation_id,
            idempotency_key,
        }))
    }

    /// Install the complete envelope in the current transaction only.
    pub(crate) async fn install_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
    ) -> Result<(), sqlx::Error> {
        company_os_core::tenant::set_event_provenance_guc(
            tx,
            self.causation_id,
            self.correlation_id,
            &self.idempotency_key,
        )
        .await
    }
}

/// Parse and, when opted in, install request provenance on a transaction.
///
/// Returning the parsed value lets callers reuse the normalized retry key for
/// an older per-route idempotency table while the cross-ledger trigger binds
/// the same key to every immutable event written in this transaction.
pub(crate) async fn install_from_headers_tx(
    tx: &mut Transaction<'_, Postgres>,
    headers: &HeaderMap,
) -> Result<Option<EventProvenance>, ApiError> {
    let provenance = EventProvenance::from_headers(headers)?;
    if let Some(ref provenance) = provenance {
        provenance.install_tx(tx).await.map_err(|error| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({
                    "error": format!("event provenance context failed: {error}"),
                })),
            )
        })?;
    }
    Ok(provenance)
}

fn header_text(headers: &HeaderMap, name: &str) -> Result<Option<String>, ApiError> {
    let Some(value) = headers.get(name) else {
        return Ok(None);
    };
    let value = value.to_str().map_err(|_| invalid_header(name))?;
    let value = value.trim();
    if value.is_empty() {
        return Ok(None);
    }
    Ok(Some(value.to_owned()))
}

fn parse_uuid(value: Option<String>, header: &str) -> Result<Option<Uuid>, ApiError> {
    value
        .map(|value| {
            Uuid::parse_str(&value)
                .map_err(|_| invalid_header(&format!("{header} must contain a UUID")))
        })
        .transpose()
}

fn invalid_header(message: &str) -> ApiError {
    (
        StatusCode::BAD_REQUEST,
        Json(json!({
            "error": "invalid event provenance header",
            "message": message,
        })),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    #[test]
    fn no_idempotency_key_preserves_legacy_nullable_provenance() {
        assert_eq!(
            EventProvenance::from_headers(&HeaderMap::new()).unwrap(),
            None
        );
    }

    #[test]
    fn idempotency_key_generates_missing_uuid_fields() {
        let mut headers = HeaderMap::new();
        headers.insert(IDEMPOTENCY_HEADER, HeaderValue::from_static("request-1"));

        let provenance = EventProvenance::from_headers(&headers).unwrap().unwrap();

        assert_eq!(provenance.idempotency_key, "request-1");
        assert_ne!(provenance.causation_id, Uuid::nil());
        assert_ne!(provenance.correlation_id, Uuid::nil());
    }

    #[test]
    fn explicit_uuid_fields_are_preserved() {
        let causation_id = Uuid::new_v4();
        let correlation_id = Uuid::new_v4();
        let mut headers = HeaderMap::new();
        headers.insert(IDEMPOTENCY_HEADER, HeaderValue::from_static("request-2"));
        headers.insert(
            CAUSATION_HEADER,
            HeaderValue::from_str(&causation_id.to_string()).unwrap(),
        );
        headers.insert(
            CORRELATION_HEADER,
            HeaderValue::from_str(&correlation_id.to_string()).unwrap(),
        );

        let provenance = EventProvenance::from_headers(&headers).unwrap().unwrap();

        assert_eq!(provenance.causation_id, causation_id);
        assert_eq!(provenance.correlation_id, correlation_id);
    }

    #[test]
    fn uuid_headers_require_an_idempotency_key() {
        let mut headers = HeaderMap::new();
        headers.insert(
            CAUSATION_HEADER,
            HeaderValue::from_static("00000000-0000-0000-0000-000000000001"),
        );

        let error = EventProvenance::from_headers(&headers).unwrap_err();

        assert_eq!(error.0, StatusCode::BAD_REQUEST);
    }

    #[test]
    fn malformed_or_oversized_headers_fail_closed() {
        let mut malformed = HeaderMap::new();
        malformed.insert(IDEMPOTENCY_HEADER, HeaderValue::from_static("request-3"));
        malformed.insert(CAUSATION_HEADER, HeaderValue::from_static("not-a-uuid"));
        assert_eq!(
            EventProvenance::from_headers(&malformed).unwrap_err().0,
            StatusCode::BAD_REQUEST
        );

        let mut oversized = HeaderMap::new();
        oversized.insert(
            IDEMPOTENCY_HEADER,
            HeaderValue::from_str(&"x".repeat(MAX_IDEMPOTENCY_KEY_BYTES + 1)).unwrap(),
        );
        assert_eq!(
            EventProvenance::from_headers(&oversized).unwrap_err().0,
            StatusCode::BAD_REQUEST
        );
    }
}
