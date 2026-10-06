//! WebAuthn helpers for human approval ceremonies.
//!
//! The `webauthn-rs` crate owns registration, COSE parsing, origin checks,
//! authenticator-data checks, and assertion verification. This adapter only
//! binds an application payload digest to the server-side ceremony state and
//! the browser challenge. Ceremony state is persisted server-side and is
//! consumed by the caller exactly once before an approval is applied.

use base64::{
    engine::general_purpose::{STANDARD as BASE64, URL_SAFE_NO_PAD},
    Engine as _,
};
use openssl::{ec::EcKey, pkey::PKey};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use url::Url;
use webauthn_rs::prelude::{
    Base64UrlSafeData, COSEAlgorithm, COSEKeyType, CredentialID, Passkey, PasskeyAuthentication,
    PasskeyRegistration, PublicKeyCredential, RegisterPublicKeyCredential,
    RequestChallengeResponse, Webauthn, WebauthnBuilder,
};

#[derive(Debug)]
pub enum WebauthnBindingError {
    Library(String),
    StateSerialization(String),
    InvalidState(&'static str),
}

impl std::fmt::Display for WebauthnBindingError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Library(error) => write!(f, "webauthn library: {error}"),
            Self::StateSerialization(error) => write!(f, "webauthn state serialization: {error}"),
            Self::InvalidState(field) => write!(f, "webauthn state missing {field}"),
        }
    }
}

impl std::error::Error for WebauthnBindingError {}

impl From<webauthn_rs::prelude::WebauthnError> for WebauthnBindingError {
    fn from(error: webauthn_rs::prelude::WebauthnError) -> Self {
        Self::Library(error.to_string())
    }
}

fn state_error(error: serde_json::Error) -> WebauthnBindingError {
    WebauthnBindingError::StateSerialization(error.to_string())
}

/// Build the relying-party verifier from explicit deployment configuration.
///
/// The RP id and origin are security parameters. Callers must not infer them
/// from an untrusted request header.
pub fn build_webauthn(rp_id: &str, origin: &str) -> Result<Webauthn, WebauthnBindingError> {
    let origin = Url::parse(origin)
        .map_err(|error| WebauthnBindingError::Library(format!("invalid origin: {error}")))?;
    WebauthnBuilder::new(rp_id, &origin)
        .map_err(WebauthnBindingError::from)?
        .build()
        .map_err(WebauthnBindingError::from)
}

/// Start a registration ceremony. Registration challenges are random and are
/// bound to this server-side state; payload binding belongs to authentication
/// ceremonies because that is the assertion authorising an approval.
pub fn start_registration(
    webauthn: &Webauthn,
    user_unique_id: uuid::Uuid,
    user_name: &str,
    user_display_name: &str,
    existing: &[Passkey],
) -> Result<
    (
        webauthn_rs::prelude::CreationChallengeResponse,
        PasskeyRegistration,
    ),
    WebauthnBindingError,
> {
    let exclude_credentials: Vec<CredentialID> = existing
        .iter()
        .map(|passkey| CredentialID::from(passkey.cred_id().as_ref().to_vec()))
        .collect();
    webauthn
        .start_passkey_registration(
            user_unique_id,
            user_name,
            user_display_name,
            Some(exclude_credentials),
        )
        .map_err(WebauthnBindingError::from)
}

/// Finish registration and require the authenticator's recommended ES256
/// algorithm. The caller still has to persist the returned public credential
/// and consume the ceremony atomically.
pub fn finish_registration(
    webauthn: &Webauthn,
    response: &RegisterPublicKeyCredential,
    state: &PasskeyRegistration,
) -> Result<Passkey, WebauthnBindingError> {
    let passkey = webauthn
        .finish_passkey_registration(response, state)
        .map_err(WebauthnBindingError::from)?;
    if passkey.cred_algorithm() != &COSEAlgorithm::ES256 {
        return Err(WebauthnBindingError::InvalidState("ES256 credential"));
    }
    Ok(passkey)
}

/// Convert an ES256 COSE key into a standard DER SubjectPublicKeyInfo
/// snapshot for the shared signing-key registry.
pub fn public_key_der_base64(passkey: &Passkey) -> Result<String, WebauthnBindingError> {
    let COSEKeyType::EC_EC2(ec2) = &passkey.get_public_key().key else {
        return Err(WebauthnBindingError::InvalidState("EC2 public key"));
    };
    let ec_key = EcKey::<openssl::pkey::Public>::try_from(ec2)
        .map_err(|error| WebauthnBindingError::Library(format!("ES256 public key: {error}")))?;
    let pkey = PKey::from_ec_key(ec_key)
        .map_err(|error| WebauthnBindingError::Library(format!("ES256 public key: {error}")))?;
    let der = pkey
        .public_key_to_der()
        .map_err(|error| WebauthnBindingError::Library(format!("ES256 public key: {error}")))?;
    Ok(BASE64.encode(der))
}

/// Complete a payload-bound assertion after the caller has loaded the
/// server-owned state. `webauthn-rs` checks origin, RP id, challenge, user
/// verification, credential id, and the authenticator signature.
pub fn finish_authentication(
    webauthn: &Webauthn,
    response: &PublicKeyCredential,
    state: &PasskeyAuthentication,
) -> Result<webauthn_rs::prelude::AuthenticationResult, WebauthnBindingError> {
    webauthn
        .finish_passkey_authentication(response, state)
        .map_err(WebauthnBindingError::from)
}

/// The raw challenge bytes used for a payload-bound ceremony.
///
/// WebAuthn serializes these bytes as base64url in the browser. Keeping the
/// digest bytes as the challenge, rather than a fresh random token that is
/// merely associated with the digest, makes dynamic linking explicit.
pub fn payload_challenge(payload_digest: &str, ceremony_id: uuid::Uuid) -> Vec<u8> {
    let mut hasher = Sha256::new();
    hasher.update(b"hsm.company-os.webauthn-approval.v1\0");
    hasher.update(ceremony_id.as_bytes());
    hasher.update(b"\0");
    hasher.update(payload_digest.as_bytes());
    hasher.finalize().to_vec()
}

pub fn encoded_payload_challenge(payload_digest: &str, ceremony_id: uuid::Uuid) -> String {
    URL_SAFE_NO_PAD.encode(payload_challenge(payload_digest, ceremony_id))
}

fn replace_state_challenge(
    state: PasskeyAuthentication,
    challenge: &Base64UrlSafeData,
) -> Result<PasskeyAuthentication, WebauthnBindingError> {
    // `PasskeyAuthentication` intentionally keeps its fields private. The
    // crate's opted-in server-side state serialization is the supported
    // persistence boundary; this small adapter changes only the challenge
    // field and immediately deserializes the complete state again.
    let mut serialized = serde_json::to_value(state).map_err(state_error)?;
    let ast = serialized
        .as_object_mut()
        .and_then(|root| root.get_mut("ast"))
        .and_then(Value::as_object_mut)
        .ok_or(WebauthnBindingError::InvalidState("ast"))?;
    ast.insert(
        "challenge".to_string(),
        serde_json::to_value(challenge).map_err(state_error)?,
    );
    serde_json::from_value(serialized).map_err(state_error)
}

/// Start authentication with the payload digest as the WebAuthn challenge.
pub fn start_payload_bound_authentication(
    webauthn: &Webauthn,
    passkeys: &[Passkey],
    payload_digest: &str,
    ceremony_id: uuid::Uuid,
) -> Result<(RequestChallengeResponse, PasskeyAuthentication), WebauthnBindingError> {
    let (mut response, state) = webauthn.start_passkey_authentication(passkeys)?;
    let challenge = Base64UrlSafeData::from(payload_challenge(payload_digest, ceremony_id));
    response.public_key.challenge = challenge.clone();
    let state = replace_state_challenge(state, &challenge)?;
    Ok((response, state))
}

/// Serialize a credential for server-side persistence.
pub fn serialize_passkey(passkey: &Passkey) -> Result<Value, WebauthnBindingError> {
    serde_json::to_value(passkey).map_err(state_error)
}

/// Restore a credential from server-side persistence.
pub fn deserialize_passkey(value: Value) -> Result<Passkey, WebauthnBindingError> {
    serde_json::from_value(value).map_err(state_error)
}

/// Serialize an in-progress authentication state for server-side persistence.
pub fn serialize_authentication_state(
    state: &PasskeyAuthentication,
) -> Result<Value, WebauthnBindingError> {
    serde_json::to_value(state).map_err(state_error)
}

/// Serialize an in-progress registration state for server-side persistence.
pub fn serialize_registration_state(
    state: &PasskeyRegistration,
) -> Result<Value, WebauthnBindingError> {
    serde_json::to_value(state).map_err(state_error)
}

/// Restore an in-progress registration state from server-side persistence.
pub fn deserialize_registration_state(
    value: Value,
) -> Result<PasskeyRegistration, WebauthnBindingError> {
    serde_json::from_value(value).map_err(state_error)
}

/// Restore an in-progress authentication state from server-side persistence.
pub fn deserialize_authentication_state(
    value: Value,
) -> Result<PasskeyAuthentication, WebauthnBindingError> {
    serde_json::from_value(value).map_err(state_error)
}

/// Return a stable, browser-compatible credential identifier.
pub fn credential_id(passkey: &Passkey) -> String {
    let encoded = Base64UrlSafeData::from(passkey.cred_id().as_ref().to_vec());
    serde_json::from_value::<String>(serde_json::to_value(encoded).expect("base64 serializes"))
        .expect("base64url serializes as a string")
}

/// Return the browser-supplied credential identifier from an assertion.
pub fn response_credential_id(response: &PublicKeyCredential) -> String {
    response.id.clone()
}

/// Return the public COSE key snapshot used to bind a WebAuthn registry row.
pub fn public_key_snapshot(passkey: &Passkey) -> Value {
    serde_json::to_value(passkey.get_public_key()).expect("COSE public key serializes")
}

/// Return a JSON object suitable for a durable credential record.
pub fn credential_snapshot(passkey: &Passkey) -> Value {
    let mut snapshot = Map::new();
    snapshot.insert(
        "credential_id".into(),
        Value::String(credential_id(passkey)),
    );
    snapshot.insert(
        "passkey".into(),
        serialize_passkey(passkey).expect("passkey serializes"),
    );
    snapshot.insert("public_key".into(), public_key_snapshot(passkey));
    Value::Object(snapshot)
}

/// Read the public credential counter from the crate-owned serialized state.
/// The wrapper intentionally does not expose its internals, while the state
/// serialization feature gives applications a stable persistence boundary.
/// This reaches past the crate's public API through its serde representation,
/// so a webauthn-rs upgrade that renames or renests the pointed-at field must
/// fail loudly here rather than silently degrading callers (registration
/// persistence and the authentication clone-detection check) to a constant.
pub fn passkey_counter(passkey: &Passkey) -> Result<u64, WebauthnBindingError> {
    serde_json::to_value(passkey)
        .map_err(|error| WebauthnBindingError::StateSerialization(error.to_string()))?
        .pointer("/cred/counter")
        .and_then(Value::as_u64)
        .ok_or(WebauthnBindingError::InvalidState("cred.counter"))
}

pub fn passkey_backup_eligible(passkey: &Passkey) -> Result<bool, WebauthnBindingError> {
    serde_json::to_value(passkey)
        .map_err(|error| WebauthnBindingError::StateSerialization(error.to_string()))?
        .pointer("/cred/backup_eligible")
        .and_then(Value::as_bool)
        .ok_or(WebauthnBindingError::InvalidState("cred.backup_eligible"))
}

pub fn passkey_backup_state(passkey: &Passkey) -> Result<bool, WebauthnBindingError> {
    serde_json::to_value(passkey)
        .map_err(|error| WebauthnBindingError::StateSerialization(error.to_string()))?
        .pointer("/cred/backup_state")
        .and_then(Value::as_bool)
        .ok_or(WebauthnBindingError::InvalidState("cred.backup_state"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loopback_console_configuration_is_valid() {
        // Must mirror the shipped default in scripts/company-os-up.sh. An IP
        // literal is not a valid RP id, so this asserts the loopback lane the
        // launcher actually configures rather than one that cannot work.
        build_webauthn("localhost", "http://localhost:3050")
            .expect("loopback WebAuthn configuration");
    }

    #[test]
    fn payload_challenge_is_bound_in_response_and_state() {
        let webauthn = build_webauthn("example.com", "https://example.com").expect("config");
        let digest = "a".repeat(64);
        let ceremony_id = uuid::Uuid::from_u128(1);
        let (response, state) =
            start_payload_bound_authentication(&webauthn, &[], &digest, ceremony_id)
                .expect("challenge");
        let expected = serde_json::to_value(Base64UrlSafeData::from(payload_challenge(
            &digest,
            ceremony_id,
        )))
        .expect("challenge serializes");
        let response_challenge = serde_json::to_value(response.public_key.challenge)
            .expect("response challenge serializes");
        let state_challenge =
            serde_json::to_value(state).expect("state serializes")["ast"]["challenge"].clone();
        assert_eq!(response_challenge, expected);
        assert_eq!(state_challenge, expected);

        let (second, _) =
            start_payload_bound_authentication(&webauthn, &[], &digest, uuid::Uuid::from_u128(2))
                .expect("second challenge");
        assert_ne!(
            serde_json::to_value(second.public_key.challenge).expect("challenge serializes"),
            expected,
            "identical approval facts must still produce single-ceremony assertions"
        );
    }
}
