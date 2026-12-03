//! Google desktop OAuth with PKCE, explicit callback verification, and private token files.

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::accounts::{write_private_json, CredentialRef, Secret};
use super::transport::{percent_encode, request_json, validate_endpoint, Body, Request, Transport};
use crate::{Error, Result};

const READONLY_SCOPE: &str = "https://www.googleapis.com/auth/gmail.readonly";
const AUTHORIZATION_ENDPOINT: &str = "https://accounts.google.com/o/oauth2/v2/auth";
const TOKEN_ENDPOINT: &str = "https://oauth2.googleapis.com/token";

/// Desktop OAuth application configuration. Register the loopback redirect with Google.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GoogleOAuthClient {
    pub client_id: String,
    pub redirect_uri: String,
    #[serde(default)]
    pub client_secret: Option<CredentialRef>,
    #[serde(default)]
    pub authorization_endpoint: Option<String>,
    #[serde(default)]
    pub token_endpoint: Option<String>,
}

/// A pending authorization. Its verifier and state must never be printed as credentials.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OAuthPending {
    client: GoogleOAuthClient,
    verifier: String,
    state: String,
    created_at: u64,
}

impl std::fmt::Debug for OAuthPending {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OAuthPending")
            .field("client_id", &self.client.client_id)
            .field("secrets", &"[redacted]")
            .finish()
    }
}

impl OAuthPending {
    /// Start a read-only Gmail authorization without opening a browser or contacting Google.
    pub fn begin(client: GoogleOAuthClient) -> Result<Self> {
        validate_client(&client)?;
        Ok(Self {
            client,
            verifier: random_secret()?,
            state: random_secret()?,
            created_at: unix_now()?,
        })
    }

    /// The only pending-session value intended for display to the person signing in.
    pub fn authorization_url(&self) -> String {
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(self.verifier.as_bytes()));
        let values = [
            ("client_id", self.client.client_id.as_str()),
            ("redirect_uri", self.client.redirect_uri.as_str()),
            ("response_type", "code"),
            ("scope", READONLY_SCOPE),
            ("access_type", "offline"),
            ("prompt", "consent"),
            ("state", self.state.as_str()),
            ("code_challenge", challenge.as_str()),
            ("code_challenge_method", "S256"),
        ];
        format!(
            "{}?{}",
            self.client
                .authorization_endpoint
                .as_deref()
                .unwrap_or(AUTHORIZATION_ENDPOINT),
            values
                .iter()
                .map(|(k, v)| format!("{}={}", percent_encode(k), percent_encode(v)))
                .collect::<Vec<_>>()
                .join("&")
        )
    }

    /// Persist a new pending session with mode 0600; an existing file is preserved.
    pub fn save(&self, path: impl AsRef<Path>) -> Result<()> {
        write_new_private_json(path.as_ref(), self)
    }

    /// Resume a previously saved pending authorization.
    pub fn load(path: impl AsRef<Path>) -> Result<Self> {
        let session: Self = serde_json::from_slice(&fs::read(path)?)?;
        validate_client(&session.client)?;
        if session.verifier.len() < 43 || session.state.len() < 32 {
            return Err(Error::invalid("invalid pending OAuth session"));
        }
        Ok(session)
    }

    /// Verify the exact callback/state, exchange its code, and store a private token file.
    pub fn finish(
        &self,
        callback_url: &str,
        token_file: impl AsRef<Path>,
        transport: &impl Transport,
    ) -> Result<CredentialRef> {
        let age = unix_now()?
            .checked_sub(self.created_at)
            .ok_or_else(|| Error::invalid("OAuth session has a future timestamp"))?;
        if age > 900 {
            return Err(Error::invalid(
                "OAuth session expired; begin a new authorization",
            ));
        }
        let prefix = format!("{}?", self.client.redirect_uri);
        let query = callback_url.strip_prefix(&prefix).ok_or_else(|| {
            Error::invalid("OAuth callback does not match the configured redirect")
        })?;
        if query.contains('#') {
            return Err(Error::invalid("OAuth callback cannot contain a fragment"));
        }
        let fields = query_fields(query)?;
        let returned = fields
            .get("state")
            .ok_or_else(|| Error::invalid("OAuth callback is missing state"))?;
        if !same_secret(returned.as_bytes(), self.state.as_bytes()) {
            return Err(Error::invalid("OAuth callback state does not match"));
        }
        if fields.contains_key("error") {
            return Err(Error::invalid("OAuth authorization was declined"));
        }
        let code = fields
            .get("code")
            .filter(|v| !v.is_empty())
            .ok_or_else(|| Error::invalid("OAuth callback is missing its authorization code"))?;
        let mut form = vec![
            ("grant_type".into(), "authorization_code".into()),
            ("client_id".into(), self.client.client_id.clone()),
            ("redirect_uri".into(), self.client.redirect_uri.clone()),
            ("code".into(), code.clone()),
            ("code_verifier".into(), self.verifier.clone()),
        ];
        if let Some(reference) = &self.client.client_secret {
            form.push((
                "client_secret".into(),
                reference.resolve(transport)?.value().to_owned(),
            ));
        }
        let response = request_json(
            transport,
            Request {
                method: "POST".into(),
                url: self
                    .client
                    .token_endpoint
                    .clone()
                    .unwrap_or_else(|| TOKEN_ENDPOINT.into()),
                headers: Vec::new(),
                body: Body::Form(form),
            },
        )?;
        let tokens = GoogleTokens::from_exchange(response, self.client.clone())?;
        let path = token_file.as_ref();
        // A credential destination must be new, so a mistaken path cannot replace history.
        write_new_private_json(path, &tokens)?;
        Ok(CredentialRef::GoogleOAuth {
            path: path.to_owned(),
        })
    }
}

/// OAuth tokens are serialized only into an explicitly private credential file.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GoogleTokens {
    access_token: String,
    refresh_token: Option<String>,
    expires_at: u64,
    client: GoogleOAuthClient,
}

impl std::fmt::Debug for GoogleTokens {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("GoogleTokens([redacted])")
    }
}

impl GoogleTokens {
    fn from_exchange(response: Value, client: GoogleOAuthClient) -> Result<Self> {
        let access = response["access_token"]
            .as_str()
            .ok_or_else(|| Error::invalid("OAuth response has no access token"))?
            .to_owned();
        Secret::new(access.clone())?;
        if let Some(scope) = response["scope"].as_str() {
            if !scope.split_whitespace().any(|s| s == READONLY_SCOPE) {
                return Err(Error::invalid(
                    "OAuth response did not grant Gmail read access",
                ));
            }
        }
        if response["token_type"]
            .as_str()
            .is_some_and(|v| !v.eq_ignore_ascii_case("bearer"))
        {
            return Err(Error::invalid("OAuth response token type is unsupported"));
        }
        let expires = response["expires_in"]
            .as_u64()
            .ok_or_else(|| Error::invalid("OAuth response has no expiry"))?;
        let expires_at = unix_now()?
            .checked_add(expires)
            .ok_or_else(|| Error::invalid("OAuth expiry is out of range"))?;
        let refresh = response["refresh_token"].as_str().map(str::to_owned);
        if let Some(refresh) = &refresh {
            Secret::new(refresh.clone())?;
        }
        Ok(Self {
            access_token: access,
            refresh_token: refresh,
            expires_at,
            client,
        })
    }

    pub(crate) fn access_token(path: &Path, transport: &impl Transport) -> Result<Secret> {
        let mut tokens: Self = serde_json::from_slice(
            &fs::read(path).map_err(|_| Error::invalid("OAuth credential file cannot be read"))?,
        )?;
        validate_client(&tokens.client)?;
        if tokens.expires_at > unix_now()?.saturating_add(30) {
            return Secret::new(tokens.access_token);
        }
        let refresh = tokens.refresh_token.as_ref().ok_or_else(|| {
            Error::invalid("OAuth access expired without a refresh token; reconnect the account")
        })?;
        Secret::new(refresh.clone())?;
        let mut form = vec![
            ("grant_type".into(), "refresh_token".into()),
            ("client_id".into(), tokens.client.client_id.clone()),
            ("refresh_token".into(), refresh.clone()),
        ];
        if let Some(reference) = &tokens.client.client_secret {
            form.push((
                "client_secret".into(),
                reference.resolve(transport)?.value().to_owned(),
            ));
        }
        let response = request_json(
            transport,
            Request {
                method: "POST".into(),
                url: tokens
                    .client
                    .token_endpoint
                    .clone()
                    .unwrap_or_else(|| TOKEN_ENDPOINT.into()),
                headers: Vec::new(),
                body: Body::Form(form),
            },
        )?;
        let fresh = Self::from_exchange(response, tokens.client.clone())?;
        tokens.access_token = fresh.access_token;
        tokens.expires_at = fresh.expires_at;
        if fresh.refresh_token.is_some() {
            tokens.refresh_token = fresh.refresh_token;
        }
        write_private_json(path, &tokens)?;
        Secret::new(tokens.access_token)
    }
}

fn validate_client(client: &GoogleOAuthClient) -> Result<()> {
    if client.client_id.trim().is_empty() {
        return Err(Error::invalid("Google OAuth client_id is required"));
    }
    validate_endpoint(&client.redirect_uri)?;
    let loopback = client
        .redirect_uri
        .strip_prefix("http://127.0.0.1:")
        .or_else(|| client.redirect_uri.strip_prefix("http://localhost:"));
    if loopback.is_none() || client.redirect_uri.contains(['?', '#']) {
        return Err(Error::invalid(
            "desktop OAuth requires a loopback HTTP redirect with an explicit port",
        ));
    }
    if matches!(
        client.client_secret,
        Some(CredentialRef::GoogleOAuth { .. })
    ) {
        return Err(Error::invalid(
            "client_secret must reference a client secret, not an OAuth access token",
        ));
    }
    for endpoint in [&client.authorization_endpoint, &client.token_endpoint]
        .into_iter()
        .flatten()
    {
        validate_endpoint(endpoint)?;
        if endpoint.contains(['?', '#']) {
            return Err(Error::invalid(
                "OAuth endpoints cannot contain query parameters or fragments",
            ));
        }
    }
    Ok(())
}

fn unix_now() -> Result<u64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|v| v.as_secs())
        .map_err(|_| Error::invalid("system clock precedes the Unix epoch"))
}

fn random_secret() -> Result<String> {
    let mut bytes = [0_u8; 32];
    File::open("/dev/urandom")
        .and_then(|mut file| file.read_exact(&mut bytes))
        .map_err(|_| Error::invalid("OAuth nonce generation requires an OS random source"))?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

fn query_fields(query: &str) -> Result<BTreeMap<String, String>> {
    let mut fields = BTreeMap::new();
    for pair in query.split('&') {
        let (name, value) = pair
            .split_once('=')
            .ok_or_else(|| Error::invalid("invalid OAuth callback query"))?;
        if fields.insert(decode(name)?, decode(value)?).is_some() {
            return Err(Error::invalid("duplicate OAuth callback parameter"));
        }
    }
    Ok(fields)
}

fn decode(input: &str) -> Result<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => out.push(b' '),
            b'%' => {
                if i + 2 >= bytes.len() {
                    return Err(Error::invalid("invalid OAuth callback encoding"));
                }
                let value = std::str::from_utf8(&bytes[i + 1..i + 3])
                    .ok()
                    .and_then(|v| u8::from_str_radix(v, 16).ok())
                    .ok_or_else(|| Error::invalid("invalid OAuth callback encoding"))?;
                out.push(value);
                i += 2;
            }
            byte => out.push(byte),
        }
        i += 1;
    }
    String::from_utf8(out).map_err(|_| Error::invalid("OAuth callback must be UTF-8"))
}

fn same_secret(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    left.iter()
        .zip(right)
        .fold(0_u8, |difference, (a, b)| difference | (a ^ b))
        == 0
}

fn write_new_private_json(path: &Path, value: &impl Serialize) -> Result<()> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent)?;
    }
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    let result = (|| -> Result<()> {
        serde_json::to_writer(&mut file, value)?;
        file.write_all(b"\n")?;
        file.sync_all()?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(path);
    }
    result
}
