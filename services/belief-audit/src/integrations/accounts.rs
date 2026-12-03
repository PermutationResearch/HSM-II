//! Verified account profiles contain credential references, never credential values.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::oauth::GoogleTokens;
use super::providers::{self, SyncBatch};
use super::transport::{validate_endpoint, Transport};
use crate::{Error, Result, Scope};

/// A read-only history source supported by account sync.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Provider {
    Stripe,
    Gmail,
    Hubspot,
}

impl Provider {
    /// Provider API origin used unless an explicit compatible endpoint is supplied.
    pub fn endpoint(self) -> &'static str {
        match self {
            Self::Stripe => "https://api.stripe.com",
            Self::Gmail => "https://gmail.googleapis.com",
            Self::Hubspot => "https://api.hubapi.com",
        }
    }
}

/// A reference to a secret kept outside the evidence log and profile JSON.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum CredentialRef {
    Environment {
        name: String,
    },
    File {
        path: PathBuf,
    },
    #[serde(rename = "google_oauth")]
    GoogleOAuth {
        path: PathBuf,
    },
}

/// A resolved credential intentionally redacted from Debug output.
pub(crate) struct Secret(String);

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret([redacted])")
    }
}

impl Secret {
    pub(crate) fn new(value: String) -> Result<Self> {
        let value = value.trim();
        if value.is_empty()
            || !value.is_ascii()
            || value
                .bytes()
                .any(|b| b.is_ascii_control() || b.is_ascii_whitespace())
        {
            return Err(Error::invalid(
                "credential must contain one nonempty ASCII token",
            ));
        }
        Ok(Self(value.to_owned()))
    }

    pub(crate) fn value(&self) -> &str {
        &self.0
    }
}

impl CredentialRef {
    pub(crate) fn resolve(&self, transport: &impl Transport) -> Result<Secret> {
        match self {
            Self::Environment { name } => {
                if name.is_empty() || name.contains('=') || name.as_bytes().contains(&0) {
                    return Err(Error::invalid(
                        "invalid credential environment variable name",
                    ));
                }
                Secret::new(std::env::var(name).map_err(|_| {
                    Error::invalid("credential environment variable is unavailable")
                })?)
            }
            Self::File { path } => Secret::new(
                fs::read_to_string(path)
                    .map_err(|_| Error::invalid("credential file cannot be read"))?,
            ),
            Self::GoogleOAuth { path } => GoogleTokens::access_token(path, transport),
        }
    }
}

/// One explicit customer/workflow binding for an authenticated source account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Account {
    pub name: String,
    pub provider: Provider,
    pub scope: Scope,
    /// Stripe customer ID, Gmail customer email, or HubSpot contact ID.
    pub remote_customer: String,
    pub credential: CredentialRef,
    #[serde(default)]
    pub base_url: Option<String>,
    #[serde(default)]
    pub verified_identity: Option<String>,
}

impl Account {
    /// Validate scope and selector without resolving or displaying its secret.
    pub fn validate(&self) -> Result<()> {
        self.scope.validate()?;
        if self.name.trim().is_empty() || self.remote_customer.trim().is_empty() {
            return Err(Error::invalid(
                "account name and remote_customer are required",
            ));
        }
        if self.remote_customer != self.remote_customer.trim() {
            return Err(Error::invalid(
                "remote_customer cannot have surrounding whitespace",
            ));
        }
        match self.provider {
            Provider::Stripe if !self.remote_customer.starts_with("cus_") => {
                return Err(Error::invalid(
                    "Stripe remote_customer must be a customer ID",
                ));
            }
            Provider::Gmail if !valid_email_selector(&self.remote_customer) => {
                return Err(Error::invalid(
                    "Gmail remote_customer must be one exact email address",
                ));
            }
            Provider::Hubspot if !self.remote_customer.bytes().all(|b| b.is_ascii_digit()) => {
                return Err(Error::invalid(
                    "HubSpot remote_customer must be a contact ID",
                ));
            }
            _ => {}
        }
        validate_endpoint(self.endpoint())
    }

    /// The configured API base, with no request-specific query or credentials.
    pub fn endpoint(&self) -> &str {
        self.base_url
            .as_deref()
            .unwrap_or_else(|| self.provider.endpoint())
    }

    /// Read history only for the account's explicit customer/workflow binding.
    pub fn sync(&self, transport: &impl Transport) -> Result<SyncBatch> {
        self.validate()?;
        let secret = self.credential.resolve(transport)?;
        providers::sync(self, secret.value(), transport)
    }
}

fn valid_email_selector(value: &str) -> bool {
    let Some((local, domain)) = value.split_once('@') else {
        return false;
    };
    !local.is_empty()
        && !domain.is_empty()
        && !domain.contains('@')
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".!#$%&'*+-/=?^_`{|}~@".contains(&b))
        && !value.contains(['{', '}', '"'])
}

/// Account-profile storage independent of the evidence database.
#[derive(Debug)]
pub struct AccountStore {
    path: PathBuf,
    accounts: Vec<Account>,
}

impl AccountStore {
    /// Read existing profiles or start an empty store without creating a file.
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref().to_owned();
        let accounts = match fs::read(&path) {
            Ok(bytes) => serde_json::from_slice::<Vec<Account>>(&bytes)?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(error) => return Err(error.into()),
        };
        for account in &accounts {
            account.validate()?;
        }
        Ok(Self { path, accounts })
    }

    /// Verify the remote credential and persist a profile containing only its reference.
    pub fn connect(&mut self, mut account: Account, transport: &impl Transport) -> Result<Account> {
        account.validate()?;
        let token = account.credential.resolve(transport)?;
        account.verified_identity = Some(providers::verify(&account, token.value(), transport)?);
        let mut updated = self.accounts.clone();
        updated.retain(|old| old.name != account.name);
        updated.push(account.clone());
        write_private_json(&self.path, &updated)?;
        self.accounts = updated;
        Ok(account)
    }

    /// Profiles may be displayed safely; they contain no resolved credential values.
    pub fn list(&self) -> &[Account] {
        &self.accounts
    }

    /// Return a named profile without looking up any secret.
    pub fn get(&self, name: &str) -> Result<&Account> {
        self.accounts
            .iter()
            .find(|a| a.name == name)
            .ok_or_else(|| Error::invalid("account profile not found"))
    }

    /// Disconnect a profile; evidence and separate credential files are retained.
    pub fn disconnect(&mut self, name: &str) -> Result<bool> {
        let updated: Vec<_> = self
            .accounts
            .iter()
            .filter(|a| a.name != name)
            .cloned()
            .collect();
        if updated.len() == self.accounts.len() {
            return Ok(false);
        }
        write_private_json(&self.path, &updated)?;
        self.accounts = updated;
        Ok(true)
    }
}

pub(crate) fn write_private_json(path: &Path, value: &impl Serialize) -> Result<()> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent)?;
    }
    let mut temporary = path.as_os_str().to_owned();
    temporary.push(format!(".{}.tmp", std::process::id()));
    let temporary = PathBuf::from(temporary);
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&temporary)?;
    let result = (|| -> Result<()> {
        serde_json::to_writer(&mut file, value)?;
        file.write_all(b"\n")?;
        file.sync_all()?;
        fs::rename(&temporary, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}
