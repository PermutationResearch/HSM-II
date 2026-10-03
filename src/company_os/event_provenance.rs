//! Request-to-event provenance for Company OS mutation transactions.
//!
//! Every admitted HTTP mutation carries a complete request identity: a
//! validated (or server-minted) causation UUID and a validated (or
//! server-minted) correlation UUID.  Identity is never opt-in.  Before this
//! change a request without `Idempotency-Key` wrote NULL provenance into every
//! immutable ledger it touched, so the "why did this happen" view could not
//! join those rows back to anything.  The retry key stays optional because it
//! is a client promise ("this is the same request") that the server cannot
//! honestly invent; a minted key would defeat the per-table
//! `(company_id, idempotency_key)` uniqueness it exists to enforce.
//!
//! The immutable event triggers still keep the columns nullable for internal
//! writers (schedulers, reconcilers) that do not pass through HTTP admission.
//! Values are installed with `is_local = true`, so a pooled connection cannot
//! leak one request's identity into another transaction.

use axum::{
    Json,
    http::StatusCode,
    http::{HeaderMap, HeaderValue},
};
use serde_json::{Value, json};
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use super::execution_intent::RequestLineage;

const IDEMPOTENCY_HEADER: &str = "idempotency-key";
const CAUSATION_HEADER: &str = "x-causation-id";
const CORRELATION_HEADER: &str = "x-correlation-id";
const MAX_IDEMPOTENCY_KEY_BYTES: usize = 512;

pub(crate) type ApiError = (StatusCode, Json<Value>);

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct EventProvenance {
    pub(crate) causation_id: Uuid,
    pub(crate) correlation_id: Uuid,
    /// The client's bounded retry key, when it supplied one. `None` means the
    /// request is not replay-protected at the ledger level; identity is still
    /// complete.
    pub(crate) idempotency_key: Option<String>,
}

impl EventProvenance {
    /// Project the canonical normalized intent lineage into the transaction
    /// provenance adapter. Authority and budget remain outside this narrow
    /// event identity projection.
    pub(crate) fn from_lineage(lineage: &RequestLineage) -> Self {
        Self {
            causation_id: lineage.causation_id(),
            correlation_id: lineage.correlation_id(),
            idempotency_key: Some(lineage.idempotency_key().to_string()),
        }
    }

    /// Whether the client supplied a retry key.
    pub(crate) fn is_keyed(&self) -> bool {
        self.idempotency_key.is_some()
    }

    /// Parse the HTTP envelope without touching the database.
    ///
    /// Identity is always complete on return: a missing `X-Causation-Id` or
    /// `X-Correlation-Id` is minted server-side. A malformed header fails
    /// closed rather than being replaced by a minted value, because a client
    /// that tried to chain requests and got a fresh UUID instead would never
    /// learn its chain was broken. `Idempotency-Key` stays optional.
    pub(crate) fn from_headers(headers: &HeaderMap) -> Result<Self, ApiError> {
        let idempotency_key = header_text(headers, IDEMPOTENCY_HEADER)?;
        let causation = header_text(headers, CAUSATION_HEADER)?;
        let correlation = header_text(headers, CORRELATION_HEADER)?;

        if let Some(key) = idempotency_key.as_deref() {
            if key.len() > MAX_IDEMPOTENCY_KEY_BYTES {
                return Err(invalid_header("Idempotency-Key exceeds 512 bytes"));
            }
        }

        let causation_id = parse_uuid(causation, CAUSATION_HEADER)?.unwrap_or_else(Uuid::new_v4);
        let correlation_id =
            parse_uuid(correlation, CORRELATION_HEADER)?.unwrap_or_else(Uuid::new_v4);

        Ok(Self {
            causation_id,
            correlation_id,
            idempotency_key,
        })
    }

    /// Return a request-header snapshot with every lineage field made
    /// explicit. Handler-owned admission may safely parse this snapshot again
    /// without minting different UUIDs from the canonical pre-admission parse.
    pub(crate) fn seal_headers(&self, headers: &HeaderMap) -> Result<HeaderMap, ApiError> {
        let mut sealed = headers.clone();
        let mut pairs = vec![
            (CAUSATION_HEADER, self.causation_id.to_string()),
            (CORRELATION_HEADER, self.correlation_id.to_string()),
        ];
        if let Some(key) = &self.idempotency_key {
            pairs.push((IDEMPOTENCY_HEADER, key.clone()));
        }
        for (name, value) in pairs {
            let value = HeaderValue::from_str(&value).map_err(|_| invalid_header(name))?;
            sealed.insert(name, value);
        }
        Ok(sealed)
    }

    pub(crate) fn redacted_projection(&self) -> Value {
        json!({
            "causation_id": self.causation_id,
            "correlation_id": self.correlation_id,
            "idempotency_key_digest": self.idempotency_key.as_ref().map(|key| {
                use sha2::{Digest, Sha256};
                format!("sha256:{:x}", Sha256::digest(key.as_bytes()))
            }),
        })
    }

    /// Install the envelope in the current transaction only. An absent retry
    /// key is installed as the empty string, which every ledger trigger reads
    /// as NULL via `NULLIF(btrim(...), '')`.
    pub(crate) async fn install_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
    ) -> Result<(), sqlx::Error> {
        company_os_core::tenant::set_event_provenance_guc(
            tx,
            self.causation_id,
            self.correlation_id,
            self.idempotency_key.as_deref().unwrap_or(""),
        )
        .await
    }
}

/// Parse and install request provenance on a transaction. Always installs:
/// identity is minted when the client did not supply it.
///
/// Returning the parsed value lets callers reuse the normalized retry key for
/// an older per-route idempotency table while the cross-ledger trigger binds
/// the same key to every immutable event written in this transaction.
pub(crate) async fn install_from_headers_tx(
    tx: &mut Transaction<'_, Postgres>,
    headers: &HeaderMap,
) -> Result<EventProvenance, ApiError> {
    let provenance = EventProvenance::from_headers(headers)?;
    provenance.install_tx(tx).await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({
                "error": format!("event provenance context failed: {error}"),
            })),
        )
    })?;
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

    /// The invariant this module now carries: a bare request still gets a
    /// complete identity, and only the retry key is absent.
    #[test]
    fn bare_request_is_minted_a_complete_identity_without_a_retry_key() {
        let provenance = EventProvenance::from_headers(&HeaderMap::new()).unwrap();

        assert_ne!(provenance.causation_id, Uuid::nil());
        assert_ne!(provenance.correlation_id, Uuid::nil());
        assert_eq!(provenance.idempotency_key, None);
        assert!(!provenance.is_keyed());
    }

    #[test]
    fn two_bare_requests_never_share_an_identity() {
        let first = EventProvenance::from_headers(&HeaderMap::new()).unwrap();
        let second = EventProvenance::from_headers(&HeaderMap::new()).unwrap();
        assert_ne!(first.causation_id, second.causation_id);
        assert_ne!(first.correlation_id, second.correlation_id);
    }

    #[test]
    fn idempotency_key_generates_missing_uuid_fields() {
        let mut headers = HeaderMap::new();
        headers.insert(IDEMPOTENCY_HEADER, HeaderValue::from_static("request-1"));

        let provenance = EventProvenance::from_headers(&headers).unwrap();

        assert_eq!(provenance.idempotency_key.as_deref(), Some("request-1"));
        assert!(provenance.is_keyed());
        assert_ne!(provenance.causation_id, Uuid::nil());
        assert_ne!(provenance.correlation_id, Uuid::nil());
    }

    /// A client chaining requests may carry correlation without promising
    /// idempotency. That used to be rejected as a "partial envelope"; with
    /// minted identity there is no partial envelope to mislead anyone.
    #[test]
    fn correlation_without_a_retry_key_is_preserved_not_rejected() {
        let correlation_id = Uuid::new_v4();
        let mut headers = HeaderMap::new();
        headers.insert(
            CORRELATION_HEADER,
            HeaderValue::from_str(&correlation_id.to_string()).unwrap(),
        );

        let provenance = EventProvenance::from_headers(&headers).unwrap();

        assert_eq!(provenance.correlation_id, correlation_id);
        assert_eq!(provenance.idempotency_key, None);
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

        let provenance = EventProvenance::from_headers(&headers).unwrap();

        assert_eq!(provenance.causation_id, causation_id);
        assert_eq!(provenance.correlation_id, correlation_id);
    }

    #[test]
    fn sealed_headers_preserve_server_minted_lineage_on_reparse() {
        let mut headers = HeaderMap::new();
        headers.insert(
            IDEMPOTENCY_HEADER,
            HeaderValue::from_static("request-sealed"),
        );
        let first = EventProvenance::from_headers(&headers).unwrap();

        let sealed = first.seal_headers(&headers).unwrap();
        let reparsed = EventProvenance::from_headers(&sealed).unwrap();

        assert_eq!(reparsed, first);
    }

    /// Sealing a minted identity is what lets handler-owned admission re-parse
    /// the same headers without minting a second, different identity.
    #[test]
    fn sealed_minted_identity_survives_reparse_without_inventing_a_key() {
        let headers = HeaderMap::new();
        let first = EventProvenance::from_headers(&headers).unwrap();

        let sealed = first.seal_headers(&headers).unwrap();
        assert!(sealed.get(IDEMPOTENCY_HEADER).is_none());
        let reparsed = EventProvenance::from_headers(&sealed).unwrap();

        assert_eq!(reparsed, first);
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

    #[test]
    fn normalized_intent_lineage_projects_without_identity_drift() {
        let lineage = RequestLineage::new(Uuid::from_u128(1), Uuid::from_u128(2), "intent-1");

        let provenance = EventProvenance::from_lineage(&lineage);

        assert_eq!(provenance.causation_id, lineage.causation_id());
        assert_eq!(provenance.correlation_id, lineage.correlation_id());
        assert_eq!(
            provenance.idempotency_key.as_deref(),
            Some(lineage.idempotency_key())
        );
    }
}
