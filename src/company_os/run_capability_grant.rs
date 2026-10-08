//! Server adapter for the shared harness-independent run capability module.
//!
//! Environment lookup belongs to the Company OS host. Claim construction,
//! signing, parsing, and verification live in `company-os-run-capability` so
//! every harness can depend on one testable contract.

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use company_os_run_capability::{
    decode_base64_key_material, issue, issue_child, verify_encoded, verifying_key_from_signing_key,
    VerificationTime,
};
pub(crate) use company_os_run_capability::{
    ChildGrantRequest as ChildRunCapabilityGrantRequest, Claims as RunCapabilityClaims,
    GrantRequest as RunCapabilityGrantRequest, SignedGrant as SignedRunCapabilityGrant,
};
use ed25519_dalek::{Signer, SigningKey, Verifier, VerifyingKey};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

fn signing_key_from_environment() -> Result<Vec<u8>, String> {
    if let Ok(value) = std::env::var("HSM_RUN_CAPABILITY_SIGNING_KEY") {
        return decode_base64_key_material(&value, "run capability signing key");
    }
    let auth_home = std::env::var("HSM_COMPANY_OS_AUTH_HOME")
        .ok()
        .or_else(|| std::env::var("HSMII_HOME").ok())
        .or_else(|| {
            std::env::var("HOME")
                .ok()
                .map(|home| format!("{home}/.hsmii"))
        })
        .ok_or_else(|| "run capability signing authority home is not configured".to_owned())?;
    let path = std::env::var("HSM_RUN_CAPABILITY_SIGNING_KEY_FILE")
        .unwrap_or_else(|_| format!("{auth_home}/company-os-run-capability-signing.key"));
    let value = read_signing_key_file_no_follow(&path)?;
    decode_base64_key_material(&value, "run capability signing key")
}

/// Open and read the signing key file without ever following a symlink in
/// its final path component. `O_NOFOLLOW` makes the open itself the
/// symlink check, and the same handle is then inspected and read, so there
/// is no window between validating the path and using it (CWE-367 TOCTOU):
/// an attacker able to write into the key file's directory cannot swap in a
/// symlink between a separate check and a later reopen-by-path.
#[cfg(unix)]
fn read_signing_key_file_no_follow(path: &str) -> Result<String, String> {
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;
    let mut file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)
        .map_err(|_| "run capability signing authority is not configured".to_owned())?;
    let metadata = file
        .metadata()
        .map_err(|_| "run capability signing key file could not be read".to_owned())?;
    if !metadata.is_file() {
        return Err("run capability signing key file is not a regular file".to_owned());
    }
    let mut value = String::new();
    file.read_to_string(&mut value)
        .map_err(|_| "run capability signing key file could not be read".to_owned())?;
    Ok(value)
}

#[cfg(not(unix))]
fn read_signing_key_file_no_follow(_path: &str) -> Result<String, String> {
    Err("run capability signing key file requires no-follow open support".to_owned())
}

pub(crate) enum HostProofError {
    Nonce(String),
    Unconfigured(String),
}

/// Sign a client's host-proof nonce with this host's run capability key.
pub(crate) fn sign_host_proof(
    encoded_nonce: &str,
    now_unix: i64,
) -> Result<company_os_run_capability::host_proof::HostProof, HostProofError> {
    company_os_run_capability::host_proof::decode_nonce(encoded_nonce)
        .map_err(HostProofError::Nonce)?;
    let material = signing_key_from_environment().map_err(HostProofError::Unconfigured)?;
    company_os_run_capability::host_proof::sign(&material, encoded_nonce, now_unix)
        .map_err(HostProofError::Unconfigured)
}

const WORKER_LEASE_ASSERTION_SCHEMA: &str = "hsm.company_os.worker_lease_assertion.v1";
const WORKER_LEASE_ASSERTION_MAX_AGE_SECONDS: i64 = 60;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct WorkerLeaseAssertion {
    schema: String,
    pub(crate) company_id: Uuid,
    pub(crate) company_agent_id: Uuid,
    pub(crate) task_id: Uuid,
    pub(crate) run_id: Uuid,
    pub(crate) dispatch_generation: Uuid,
    pub(crate) lease_id: Uuid,
    issued_at_unix: i64,
    expires_at_unix: i64,
}

pub(crate) fn worker_lease_assertion_matches_company(
    claims: &WorkerLeaseAssertion,
    company_id: Uuid,
) -> bool {
    claims.company_id == company_id
}

fn signing_key(material: &[u8]) -> Result<SigningKey, String> {
    let bytes: [u8; 32] = material
        .try_into()
        .map_err(|_| "run capability signing key must contain 32 bytes".to_owned())?;
    Ok(SigningKey::from_bytes(&bytes))
}

pub(crate) fn issue_worker_lease_assertion(
    owner: &super::worker_environment_lease::LeaseOwner,
    now_unix: i64,
) -> Result<String, String> {
    let lease_id = owner
        .lease_id
        .ok_or_else(|| "worker lease assertion requires a lease id".to_owned())?;
    let claims = WorkerLeaseAssertion {
        schema: WORKER_LEASE_ASSERTION_SCHEMA.to_owned(),
        company_id: owner.company_id,
        company_agent_id: owner.company_agent_id,
        task_id: owner.task_id,
        run_id: owner.run_id,
        dispatch_generation: owner.dispatch_generation,
        lease_id,
        issued_at_unix: now_unix,
        expires_at_unix: now_unix + WORKER_LEASE_ASSERTION_MAX_AGE_SECONDS,
    };
    sign_worker_lease_assertion(&signing_key(&signing_key_from_environment()?)?, claims)
}

fn sign_worker_lease_assertion(
    key: &SigningKey,
    claims: WorkerLeaseAssertion,
) -> Result<String, String> {
    let payload = serde_json::to_vec(&claims)
        .map_err(|_| "worker lease assertion could not be serialized".to_owned())?;
    let mut message = b"hsm.company_os.worker_lease_assertion.v1\0".to_vec();
    message.extend_from_slice(&payload);
    let signature = key.sign(&message);
    Ok(format!(
        "{}.{}",
        URL_SAFE_NO_PAD.encode(payload),
        URL_SAFE_NO_PAD.encode(signature.to_bytes())
    ))
}

pub(crate) fn verify_worker_lease_assertion_from_environment(
    encoded: &str,
    now_unix: i64,
) -> Result<WorkerLeaseAssertion, String> {
    let key_material = signing_key_from_environment()?;
    let verifying_key_bytes = verifying_key_from_signing_key(&key_material)?;
    let verifying_key = VerifyingKey::from_bytes(&verifying_key_bytes)
        .map_err(|_| "run capability verifying key is malformed".to_owned())?;
    verify_worker_lease_assertion(encoded, &verifying_key, now_unix)
}

fn verify_worker_lease_assertion(
    encoded: &str,
    verifying_key: &ed25519_dalek::VerifyingKey,
    now_unix: i64,
) -> Result<WorkerLeaseAssertion, String> {
    let (payload, signature) = encoded
        .split_once('.')
        .ok_or_else(|| "worker lease assertion is malformed".to_owned())?;
    let payload = URL_SAFE_NO_PAD
        .decode(payload)
        .map_err(|_| "worker lease assertion payload is malformed".to_owned())?;
    let signature_bytes = URL_SAFE_NO_PAD
        .decode(signature)
        .map_err(|_| "worker lease assertion signature is malformed".to_owned())?;
    let signature = ed25519_dalek::Signature::from_slice(&signature_bytes)
        .map_err(|_| "worker lease assertion signature is malformed".to_owned())?;
    let mut message = b"hsm.company_os.worker_lease_assertion.v1\0".to_vec();
    message.extend_from_slice(&payload);
    verifying_key
        .verify(&message, &signature)
        .map_err(|_| "worker lease assertion signature is invalid".to_owned())?;
    let claims: WorkerLeaseAssertion = serde_json::from_slice(&payload)
        .map_err(|_| "worker lease assertion claims are malformed".to_owned())?;
    if claims.schema != WORKER_LEASE_ASSERTION_SCHEMA
        || claims.issued_at_unix > now_unix
        || claims.expires_at_unix <= now_unix
        || claims.expires_at_unix - claims.issued_at_unix > WORKER_LEASE_ASSERTION_MAX_AGE_SECONDS
    {
        return Err("worker lease assertion is expired or outside its validity window".to_owned());
    }
    Ok(claims)
}

#[cfg(test)]
mod worker_lease_assertion_tests {
    use super::*;

    fn claims() -> WorkerLeaseAssertion {
        WorkerLeaseAssertion {
            schema: WORKER_LEASE_ASSERTION_SCHEMA.to_owned(),
            company_id: Uuid::from_u128(1),
            company_agent_id: Uuid::from_u128(2),
            task_id: Uuid::from_u128(3),
            run_id: Uuid::from_u128(4),
            dispatch_generation: Uuid::from_u128(5),
            lease_id: Uuid::from_u128(6),
            issued_at_unix: 100,
            expires_at_unix: 160,
        }
    }

    #[test]
    fn worker_lease_assertion_rejects_tampering_and_expiry() {
        let key = SigningKey::from_bytes(&[7; 32]);
        let verifying_key = key.verifying_key();
        let encoded = sign_worker_lease_assertion(&key, claims()).expect("sign assertion");
        assert!(verify_worker_lease_assertion(&encoded, &verifying_key, 159).is_ok());
        assert!(verify_worker_lease_assertion(&encoded, &verifying_key, 160).is_err());

        let mut tampered = encoded.into_bytes();
        let last = tampered.len() - 1;
        tampered[last] = if tampered[last] == b'A' { b'B' } else { b'A' };
        let tampered = String::from_utf8(tampered).expect("base64 token is UTF-8");
        assert!(verify_worker_lease_assertion(&tampered, &verifying_key, 120).is_err());
    }

    #[test]
    fn worker_lease_assertion_is_bound_to_its_company() {
        let claims = claims();
        assert!(worker_lease_assertion_matches_company(
            &claims,
            Uuid::from_u128(1)
        ));
        assert!(!worker_lease_assertion_matches_company(
            &claims,
            Uuid::from_u128(99)
        ));
    }
}

pub(crate) fn issue_run_capability_grant_from_environment(
    request: RunCapabilityGrantRequest,
) -> Result<SignedRunCapabilityGrant, String> {
    let signing_key = signing_key_from_environment()?;
    issue(&signing_key, request)
}

pub(crate) fn issue_desktop_capability_grant_from_environment(
    request: RunCapabilityGrantRequest,
    desktop_control_enabled: bool,
) -> Result<SignedRunCapabilityGrant, String> {
    if !desktop_control_enabled {
        return issue_run_capability_grant_from_environment(request);
    }
    company_os_run_capability::desktop::issue_with_desktop_control(
        &signing_key_from_environment()?,
        request,
        desktop_control_enabled,
    )
}

pub(crate) fn issue_child_run_capability_grant_from_environment(
    parent: &RunCapabilityClaims,
    request: ChildRunCapabilityGrantRequest,
) -> Result<SignedRunCapabilityGrant, String> {
    let signing_key = signing_key_from_environment()?;
    issue_child(&signing_key, parent, request)
}

pub(crate) fn verify_encoded_run_capability_grant_from_environment(
    payload: &str,
    signature: &str,
    now_unix: i64,
) -> Result<RunCapabilityClaims, String> {
    let signing_key = signing_key_from_environment()?;
    let verifying_key = verifying_key_from_signing_key(&signing_key)?;
    verify_encoded(
        &verifying_key,
        payload,
        signature,
        VerificationTime::ActiveAt(now_unix),
    )
}

pub(crate) fn verify_encoded_run_capability_grant_signature_from_environment(
    payload: &str,
    signature: &str,
) -> Result<RunCapabilityClaims, String> {
    let signing_key = signing_key_from_environment()?;
    let verifying_key = verifying_key_from_signing_key(&signing_key)?;
    verify_encoded(
        &verifying_key,
        payload,
        signature,
        VerificationTime::SignatureOnly,
    )
}
