//! Company OS host identity proof.
//!
//! Before a client sends a bearer, principal or device credential to an API
//! base, it asks that base to sign a fresh client nonce with the run
//! capability signing key and checks the signature against the verifying key
//! it already trusts. Whatever else answers on the port (a squatter after the
//! host stopped, a stale tunnel, a misconfigured base URL) cannot produce the
//! signature, so it never receives a credential.
//!
//! The proof proves possession of the key, not the transport: an active
//! relay between client and host still needs HTTPS (or loopback) to stop it.
//!
//! The signed bytes are `DOMAIN || nonce (32 bytes) || signed_at (i64 BE)`.
//! The NUL-terminated domain differs from every other message this key signs
//! (`run_capability_grant.v1\0`, `worker_lease_assertion.v1\0`), so a proof can
//! never be replayed as a grant or assertion, and the fixed-width layout
//! leaves the client nothing to inject.

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use ed25519_dalek::{Signature, Signer, Verifier};
use serde::{Deserialize, Serialize};

pub const SCHEMA: &str = "hsm.company_os.host_proof.v1";
const DOMAIN: &[u8] = b"hsm.company_os.host_proof.v1\0";
/// Clock skew tolerated between client and host, in either direction.
pub const MAX_SKEW_SECONDS: i64 = 300;
pub const NONCE_BYTES: usize = 32;

/// Response body of `GET /api/company/host-proof?nonce=<base64url>`.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct HostProof {
    pub schema: String,
    /// The client's nonce, echoed as sent (base64url, no padding).
    pub nonce: String,
    pub signed_at_unix: i64,
    /// Ed25519 signature over the domain-separated message, base64url.
    pub signature: String,
}

fn message(nonce: &[u8; NONCE_BYTES], signed_at_unix: i64) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(DOMAIN.len() + NONCE_BYTES + 8);
    bytes.extend_from_slice(DOMAIN);
    bytes.extend_from_slice(nonce);
    bytes.extend_from_slice(&signed_at_unix.to_be_bytes());
    bytes
}

/// Decode a client nonce: base64url without padding, exactly 32 bytes.
pub fn decode_nonce(encoded: &str) -> Result<[u8; NONCE_BYTES], String> {
    URL_SAFE_NO_PAD
        .decode(encoded.trim())
        .ok()
        .and_then(|bytes| <[u8; NONCE_BYTES]>::try_from(bytes).ok())
        .ok_or_else(|| "host proof nonce must be 32 bytes of base64url".to_owned())
}

pub fn encode_nonce(nonce: &[u8; NONCE_BYTES]) -> String {
    URL_SAFE_NO_PAD.encode(nonce)
}

/// Host side: sign the client's nonce at `now_unix`.
pub fn sign(
    signing_material: &[u8],
    encoded_nonce: &str,
    now_unix: i64,
) -> Result<HostProof, String> {
    let nonce = decode_nonce(encoded_nonce)?;
    let key = super::signing_key(signing_material)?;
    Ok(HostProof {
        schema: SCHEMA.to_owned(),
        nonce: encode_nonce(&nonce),
        signed_at_unix: now_unix,
        signature: URL_SAFE_NO_PAD.encode(key.sign(&message(&nonce, now_unix)).to_bytes()),
    })
}

/// Client side: accept `proof` only if it answers `expected_nonce`, is fresh
/// at `now_unix`, and verifies under the trusted run capability key.
pub fn verify(
    verifying_material: &[u8],
    expected_nonce: &[u8; NONCE_BYTES],
    proof: &HostProof,
    now_unix: i64,
) -> Result<(), String> {
    if proof.schema != SCHEMA {
        return Err("host proof schema is not recognised".to_owned());
    }
    if decode_nonce(&proof.nonce)? != *expected_nonce {
        return Err("host proof answers a different nonce".to_owned());
    }
    if proof.signed_at_unix.abs_diff(now_unix) > MAX_SKEW_SECONDS as u64 {
        return Err("host proof is outside the allowed clock skew".to_owned());
    }
    let signature = URL_SAFE_NO_PAD
        .decode(&proof.signature)
        .ok()
        .and_then(|bytes| Signature::from_slice(&bytes).ok())
        .ok_or_else(|| "host proof signature is malformed".to_owned())?;
    super::verifying_key(verifying_material)?
        .verify(&message(expected_nonce, proof.signed_at_unix), &signature)
        .map_err(|_| "host proof signature does not verify under the trusted key".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: [u8; 32] = *b"0123456789abcdef0123456789abcdef";
    const OTHER: [u8; 32] = *b"fedcba9876543210fedcba9876543210";
    const NONCE: [u8; NONCE_BYTES] = [7; NONCE_BYTES];
    const NOW: i64 = 1_790_000_000;

    fn trusted() -> [u8; 32] {
        crate::verifying_key_from_signing_key(&KEY).unwrap()
    }

    #[test]
    fn signed_proof_verifies_under_the_trusted_key() {
        let proof = sign(&KEY, &encode_nonce(&NONCE), NOW).unwrap();
        verify(&trusted(), &NONCE, &proof, NOW + 10).expect("fresh proof from the trusted key");
    }

    #[test]
    fn proof_from_another_key_is_refused() {
        let proof = sign(&OTHER, &encode_nonce(&NONCE), NOW).unwrap();
        let err = verify(&trusted(), &NONCE, &proof, NOW).unwrap_err();
        assert!(err.contains("does not verify"), "{err}");
    }

    #[test]
    fn replayed_or_edited_proofs_are_refused() {
        let proof = sign(&KEY, &encode_nonce(&NONCE), NOW).unwrap();
        let err = verify(&trusted(), &[8; NONCE_BYTES], &proof, NOW).unwrap_err();
        assert!(err.contains("different nonce"), "{err}");

        let mut moved = proof.clone();
        moved.signed_at_unix += 1;
        let err = verify(&trusted(), &NONCE, &moved, NOW).unwrap_err();
        assert!(err.contains("does not verify"), "{err}");

        let err = verify(&trusted(), &NONCE, &proof, NOW + MAX_SKEW_SECONDS + 1).unwrap_err();
        assert!(err.contains("clock skew"), "{err}");
    }

    #[test]
    fn extreme_untrusted_timestamps_are_refused_without_overflow() {
        let mut proof = sign(&KEY, &encode_nonce(&NONCE), NOW).unwrap();
        for (signed_at, now) in [(i64::MIN, NOW), (i64::MAX, i64::MIN)] {
            proof.signed_at_unix = signed_at;
            let err = verify(&trusted(), &NONCE, &proof, now).unwrap_err();
            assert!(err.contains("clock skew"), "{err}");
        }
    }

    #[test]
    fn nonce_must_be_exactly_32_bytes() {
        for bad in [
            "",
            "AAAA",
            "not base64!",
            &URL_SAFE_NO_PAD.encode([0u8; 33]),
        ] {
            assert!(sign(&KEY, bad, NOW).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn proof_domain_differs_from_grant_and_assertion_domains() {
        assert!(!message(&NONCE, NOW).starts_with(super::super::DOMAIN));
        assert!(!message(&NONCE, NOW).starts_with(b"hsm.company_os.worker_lease_assertion.v1\0"));
    }
}
