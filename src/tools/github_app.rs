//! One-push GitHub credentials from a GitHub App.
//!
//! When an App is configured, `git_push` does not use the host's ambient Git
//! identity. It mints an installation token limited to the one repository
//! being pushed and to `contents: write`, hands it to that single `git`
//! process through env-only config, and revokes it as soon as the push ends.
//! GitHub expires the token after an hour even if revocation never runs.
//!
//! Configuration:
//! - `HSM_GITHUB_APP_ID` (required to enable)
//! - `HSM_GITHUB_APP_PRIVATE_KEY_FILE`: PEM file, readable only by this user
//! - `HSM_GITHUB_APP_INSTALLATION_ID`: optional; looked up per repo when unset
//! - `HSM_GITHUB_API_BASE`: default `https://api.github.com`
//! - `HSM_GITHUB_HOST`: default `github.com`
//! - `HSM_GITHUB_PUSH_REQUIRE_APP=1`: refuse pushes the App cannot cover

use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use serde::{Deserialize, Serialize};

const API_VERSION: &str = "2022-11-28";
const USER_AGENT: &str = "hsm-company-os-git-push";

pub struct GithubAppConfig {
    app_id: String,
    private_key_pem: Vec<u8>,
    installation_id: Option<u64>,
    api_base: String,
    host: String,
}

impl std::fmt::Debug for GithubAppConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GithubAppConfig")
            .field("app_id", &self.app_id)
            .field("installation_id", &self.installation_id)
            .field("api_base", &self.api_base)
            .field("host", &self.host)
            .finish_non_exhaustive()
    }
}

/// Whether a push the App cannot cover must be refused instead of falling
/// back to the host's Git identity.
pub fn app_required(get: impl Fn(&str) -> Option<String>) -> bool {
    get("HSM_GITHUB_PUSH_REQUIRE_APP").is_some_and(|value| {
        matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        )
    })
}

impl GithubAppConfig {
    /// `Ok(None)` when no App is configured; an error when it is configured
    /// incompletely, so a typo never silently means "use the host identity".
    pub fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Result<Option<Self>, String> {
        let value = |name: &str| {
            get(name)
                .map(|v| v.trim().to_owned())
                .filter(|v| !v.is_empty())
        };
        let Some(app_id) = value("HSM_GITHUB_APP_ID") else {
            return Ok(None);
        };
        if !app_id.chars().all(|c| c.is_ascii_digit()) {
            return Err("HSM_GITHUB_APP_ID must be numeric".into());
        }
        let key_path = value("HSM_GITHUB_APP_PRIVATE_KEY_FILE")
            .ok_or("HSM_GITHUB_APP_PRIVATE_KEY_FILE is required when HSM_GITHUB_APP_ID is set")?;
        let private_key_pem = std::fs::read(&key_path)
            .map_err(|_| "GitHub App private key file could not be read".to_string())?;
        let installation_id = match value("HSM_GITHUB_APP_INSTALLATION_ID") {
            Some(raw) => Some(
                raw.parse::<u64>()
                    .map_err(|_| "HSM_GITHUB_APP_INSTALLATION_ID must be numeric".to_string())?,
            ),
            None => None,
        };
        Ok(Some(Self {
            app_id,
            private_key_pem,
            installation_id,
            api_base: value("HSM_GITHUB_API_BASE")
                .unwrap_or_else(|| "https://api.github.com".into())
                .trim_end_matches('/')
                .to_owned(),
            host: value("HSM_GITHUB_HOST").unwrap_or_else(|| "github.com".into()),
        }))
    }

    pub fn host(&self) -> &str {
        &self.host
    }
}

/// `(owner, repo)` for an HTTPS remote on `host`, else `None`.
pub fn parse_https_remote(url: &str, host: &str) -> Option<(String, String)> {
    let rest = url.trim().strip_prefix("https://")?;
    let rest = rest.strip_prefix(&format!("{host}/"))?;
    let mut parts = rest.trim_end_matches('/').splitn(3, '/');
    let owner = parts.next()?;
    let repo = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    let repo = repo.strip_suffix(".git").unwrap_or(repo);
    let valid = |s: &str| {
        !s.is_empty()
            && !s.starts_with('.')
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    };
    (valid(owner) && valid(repo)).then(|| (owner.to_owned(), repo.to_owned()))
}

#[derive(Serialize)]
struct AppClaims {
    iat: u64,
    exp: u64,
    iss: String,
}

/// The App's own short JWT, used only to ask GitHub for an installation token.
fn app_jwt(config: &GithubAppConfig, now_secs: u64) -> Result<String, String> {
    let key = jsonwebtoken::EncodingKey::from_rsa_pem(&config.private_key_pem)
        .map_err(|_| "GitHub App private key is not a valid RSA PEM".to_string())?;
    let claims = AppClaims {
        // Backdated for clock skew, and well under GitHub's 10-minute cap.
        iat: now_secs.saturating_sub(60),
        exp: now_secs + 9 * 60,
        iss: config.app_id.clone(),
    };
    jsonwebtoken::encode(
        &jsonwebtoken::Header::new(jsonwebtoken::Algorithm::RS256),
        &claims,
        &key,
    )
    .map_err(|_| "GitHub App JWT could not be signed".to_string())
}

pub struct RepoToken {
    pub token: String,
    pub expires_at: String,
}

impl std::fmt::Debug for RepoToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RepoToken")
            .field("expires_at", &self.expires_at)
            .finish_non_exhaustive()
    }
}

#[derive(Deserialize)]
struct InstallationRef {
    id: u64,
}

#[derive(Deserialize)]
struct AccessTokenResponse {
    token: String,
    expires_at: String,
}

fn github_request(
    client: &reqwest::Client,
    method: reqwest::Method,
    url: String,
    bearer: &str,
) -> reqwest::RequestBuilder {
    client
        .request(method, url)
        .bearer_auth(bearer)
        .header("accept", "application/vnd.github+json")
        .header("x-github-api-version", API_VERSION)
        .header("user-agent", USER_AGENT)
}

/// Mint an installation token for exactly `owner/repo` with `contents: write`.
pub async fn mint_repo_token(
    client: &reqwest::Client,
    config: &GithubAppConfig,
    owner: &str,
    repo: &str,
) -> Result<RepoToken, String> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let jwt = app_jwt(config, now)?;
    let installation_id = match config.installation_id {
        Some(id) => id,
        None => {
            let response = github_request(
                client,
                reqwest::Method::GET,
                format!("{}/repos/{owner}/{repo}/installation", config.api_base),
                &jwt,
            )
            .send()
            .await
            .map_err(|_| "GitHub installation lookup failed".to_string())?;
            if !response.status().is_success() {
                return Err(format!(
                    "the GitHub App is not installed on {owner}/{repo} (HTTP {})",
                    response.status().as_u16()
                ));
            }
            response
                .json::<InstallationRef>()
                .await
                .map_err(|_| "GitHub installation lookup returned an unexpected body".to_string())?
                .id
        }
    };
    let response = github_request(
        client,
        reqwest::Method::POST,
        format!(
            "{}/app/installations/{installation_id}/access_tokens",
            config.api_base
        ),
        &jwt,
    )
    .json(&serde_json::json!({
        "repositories": [repo],
        "permissions": { "contents": "write" },
    }))
    .send()
    .await
    .map_err(|_| "GitHub installation token request failed".to_string())?;
    if !response.status().is_success() {
        return Err(format!(
            "GitHub refused an installation token for {owner}/{repo} (HTTP {})",
            response.status().as_u16()
        ));
    }
    let body = response
        .json::<AccessTokenResponse>()
        .await
        .map_err(|_| "GitHub installation token response was unexpected".to_string())?;
    Ok(RepoToken {
        token: body.token,
        expires_at: body.expires_at,
    })
}

/// Revoke an installation token early. GitHub answers 204.
pub async fn revoke(
    client: &reqwest::Client,
    config: &GithubAppConfig,
    token: &RepoToken,
) -> Result<(), String> {
    let response = github_request(
        client,
        reqwest::Method::DELETE,
        format!("{}/installation/token", config.api_base),
        &token.token,
    )
    .send()
    .await
    .map_err(|_| "GitHub token revocation failed".to_string())?;
    if response.status().as_u16() == 204 {
        Ok(())
    } else {
        Err(format!(
            "GitHub token revocation returned HTTP {}",
            response.status().as_u16()
        ))
    }
}

/// Env-only Git config for one process: authenticate to `host` with the
/// token and disable every credential helper, so the host identity cannot
/// be used instead. Env values do not appear in the process argument list.
pub fn git_auth_env(host: &str, token: &RepoToken) -> Vec<(String, String)> {
    let basic =
        base64::engine::general_purpose::STANDARD.encode(format!("x-access-token:{}", token.token));
    vec![
        ("GIT_CONFIG_COUNT".into(), "2".into()),
        (
            "GIT_CONFIG_KEY_0".into(),
            format!("http.https://{host}/.extraheader"),
        ),
        (
            "GIT_CONFIG_VALUE_0".into(),
            format!("AUTHORIZATION: basic {basic}"),
        ),
        ("GIT_CONFIG_KEY_1".into(), "credential.helper".into()),
        ("GIT_CONFIG_VALUE_1".into(), String::new()),
        ("GIT_TERMINAL_PROMPT".into(), "0".into()),
    ]
}

#[cfg(test)]
#[path = "github_app_tests.rs"]
mod tests;
