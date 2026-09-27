//! Server adapter for the shared harness-independent run capability module.
//!
//! Environment lookup belongs to the Company OS host. Claim construction,
//! signing, parsing, and verification live in `company-os-run-capability` so
//! every harness can depend on one testable contract.

use company_os_run_capability::{
    decode_base64_key_material, issue, issue_child, verify_encoded, verifying_key_from_signing_key,
    VerificationTime,
};
pub(crate) use company_os_run_capability::{
    ChildGrantRequest as ChildRunCapabilityGrantRequest, Claims as RunCapabilityClaims,
    GrantRequest as RunCapabilityGrantRequest, SignedGrant as SignedRunCapabilityGrant,
};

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
