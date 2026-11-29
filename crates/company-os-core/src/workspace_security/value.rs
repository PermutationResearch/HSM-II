use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use std::fmt;
use std::net::IpAddr;
use uuid::Uuid;

/// A reason for rejecting a wire contract, without echoing potentially secret input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ContractError(pub(super) &'static str);

impl fmt::Display for ContractError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.0)
    }
}

impl std::error::Error for ContractError {}

/// Canonical lowercase, non-nil UUID. Parsing does not authenticate its owner.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct ObjectId(Uuid);

impl ObjectId {
    /// Return the already-validated, non-nil UUID.
    pub fn as_uuid(&self) -> Uuid {
        self.0
    }
}

impl TryFrom<String> for ObjectId {
    type Error = ContractError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        let id = Uuid::parse_str(&value).map_err(|_| ContractError("invalid object identity"))?;
        if id.is_nil() || id.to_string() != value {
            return Err(ContractError(
                "object identity must be canonical and non-nil",
            ));
        }
        Ok(Self(id))
    }
}

/// SHA-256 digest in `sha256:<64 lowercase hex>` form, never a bearer credential.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct Digest(String);

impl Digest {
    /// Borrow the validated `sha256:<lowercase hex>` representation.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub(super) fn of(bytes: &[u8]) -> Self {
        Self(format!("sha256:{:x}", Sha256::digest(bytes)))
    }
}

impl TryFrom<String> for Digest {
    type Error = ContractError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        let hex = value.strip_prefix("sha256:").unwrap_or("");
        if hex.len() != 64
            || !hex
                .bytes()
                .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
        {
            return Err(ContractError("invalid sha256 digest"));
        }
        Ok(Self(value))
    }
}

/// An exact ASCII DNS hostname; no URL, wildcard, IP literal, or DNS resolution.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct ExactHost(String);

impl TryFrom<String> for ExactHost {
    type Error = ContractError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        let valid_label = |label: &str| {
            !label.is_empty()
                && label.len() <= 63
                && label
                    .bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
                && label.as_bytes()[0].is_ascii_alphanumeric()
                && label.as_bytes()[label.len() - 1].is_ascii_alphanumeric()
        };
        if value.len() > 253
            || !value.contains('.')
            || value.parse::<IpAddr>().is_ok()
            || value.bytes().all(|c| c.is_ascii_digit() || c == b'.')
            || !value.split('.').all(valid_label)
        {
            return Err(ContractError("invalid exact hostname"));
        }
        Ok(Self(value))
    }
}

/// JSON's portable integer boundary; wire timestamps use milliseconds.
pub(super) const MAX_JSON_INTEGER: u64 = 9_007_199_254_740_991;
