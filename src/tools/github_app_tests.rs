use super::*;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use std::sync::{Arc, Mutex};

/// A throwaway RSA key generated per test run; nothing is committed.
fn app_key() -> (Vec<u8>, Vec<u8>) {
    let rsa = openssl::rsa::Rsa::generate(2048).expect("generate RSA key");
    (
        rsa.private_key_to_pem().expect("private PEM"),
        rsa.public_key_to_pem().expect("public PEM"),
    )
}

#[derive(Clone, Default)]
struct FakeGithub {
    public_pem: Vec<u8>,
    token_requests: Arc<Mutex<Vec<(u64, serde_json::Value)>>>,
    revoked: Arc<Mutex<Vec<String>>>,
}

#[derive(Deserialize)]
struct Claims {
    iss: String,
    iat: u64,
    exp: u64,
}

fn app_jwt_is_valid(fake: &FakeGithub, headers: &HeaderMap) -> bool {
    let Some(jwt) = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
    else {
        return false;
    };
    let key = jsonwebtoken::DecodingKey::from_rsa_pem(&fake.public_pem).unwrap();
    let mut validation = jsonwebtoken::Validation::new(jsonwebtoken::Algorithm::RS256);
    validation.set_required_spec_claims(&["exp", "iss"]);
    jsonwebtoken::decode::<Claims>(jwt, &key, &validation)
        .is_ok_and(|data| data.claims.iss == "4242" && data.claims.exp - data.claims.iat <= 600)
}

async fn fake_github(public_pem: Vec<u8>) -> (String, FakeGithub) {
    let fake = FakeGithub {
        public_pem,
        ..FakeGithub::default()
    };
    let app = Router::new()
        .route(
            "/repos/:owner/:repo/installation",
            get(
                |State(fake): State<FakeGithub>, headers: HeaderMap| async move {
                    if !app_jwt_is_valid(&fake, &headers) {
                        return (StatusCode::UNAUTHORIZED, Json(serde_json::json!({})));
                    }
                    (StatusCode::OK, Json(serde_json::json!({ "id": 77 })))
                },
            ),
        )
        .route(
            "/app/installations/:id/access_tokens",
            post(
                |State(fake): State<FakeGithub>,
                 Path(id): Path<u64>,
                 headers: HeaderMap,
                 Json(body): Json<serde_json::Value>| async move {
                    if !app_jwt_is_valid(&fake, &headers) {
                        return (StatusCode::UNAUTHORIZED, Json(serde_json::json!({})));
                    }
                    fake.token_requests.lock().unwrap().push((id, body));
                    (
                        StatusCode::CREATED,
                        Json(serde_json::json!({
                            "token": "ghs_fake-installation-token",
                            "expires_at": "2026-10-14T05:00:00Z"
                        })),
                    )
                },
            ),
        )
        .route(
            "/installation/token",
            delete(
                |State(fake): State<FakeGithub>, headers: HeaderMap| async move {
                    let bearer = headers
                        .get("authorization")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or_default()
                        .to_owned();
                    fake.revoked.lock().unwrap().push(bearer);
                    StatusCode::NO_CONTENT
                },
            ),
        )
        .with_state(fake.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (format!("http://{addr}"), fake)
}

fn config_for(api_base: &str, key_pem: &[u8], installation: Option<&str>) -> GithubAppConfig {
    let dir = tempfile::tempdir().unwrap();
    let key_path = dir.path().join("app.pem");
    std::fs::write(&key_path, key_pem).unwrap();
    let installation = installation.map(str::to_owned);
    let api_base = api_base.to_owned();
    let config = GithubAppConfig::from_lookup(|name| match name {
        "HSM_GITHUB_APP_ID" => Some("4242".into()),
        "HSM_GITHUB_APP_PRIVATE_KEY_FILE" => Some(key_path.display().to_string()),
        "HSM_GITHUB_APP_INSTALLATION_ID" => installation.clone(),
        "HSM_GITHUB_API_BASE" => Some(api_base.clone()),
        _ => None,
    })
    .unwrap()
    .expect("configured");
    drop(dir);
    config
}

#[tokio::test]
async fn mints_a_token_for_one_repo_with_contents_write_and_revokes_it() {
    let (private_pem, public_pem) = app_key();
    let (base, fake) = fake_github(public_pem).await;
    let config = config_for(&base, &private_pem, None);
    let client = reqwest::Client::new();

    let token = mint_repo_token(&client, &config, "acme", "widgets")
        .await
        .expect("mint");

    assert_eq!(token.token, "ghs_fake-installation-token");
    let requests = fake.token_requests.lock().unwrap().clone();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].0, 77, "installation looked up for the repo");
    assert_eq!(
        requests[0].1,
        serde_json::json!({
            "repositories": ["widgets"],
            "permissions": { "contents": "write" }
        })
    );

    revoke(&client, &config, &token).await.expect("revoke");
    assert_eq!(
        fake.revoked.lock().unwrap().as_slice(),
        ["Bearer ghs_fake-installation-token"],
        "revocation authenticates with the installation token itself"
    );
}

#[tokio::test]
async fn a_configured_installation_id_skips_the_lookup() {
    let (private_pem, public_pem) = app_key();
    let (base, fake) = fake_github(public_pem).await;
    let config = config_for(&base, &private_pem, Some("9001"));

    mint_repo_token(&reqwest::Client::new(), &config, "acme", "widgets")
        .await
        .expect("mint");

    assert_eq!(fake.token_requests.lock().unwrap()[0].0, 9001);
}

#[tokio::test]
async fn a_jwt_signed_with_another_key_is_refused() {
    let (_, public_pem) = app_key();
    let (other_private, _) = app_key();
    let (base, _fake) = fake_github(public_pem).await;
    let config = config_for(&base, &other_private, None);

    let error = mint_repo_token(&reqwest::Client::new(), &config, "acme", "widgets")
        .await
        .expect_err("GitHub must refuse an App JWT it cannot verify");
    assert!(
        error.contains("not installed") || error.contains("HTTP 401"),
        "{error}"
    );
}

#[test]
fn configuration_is_all_or_nothing() {
    assert!(GithubAppConfig::from_lookup(|_| None).unwrap().is_none());
    let partial = GithubAppConfig::from_lookup(|name| {
        (name == "HSM_GITHUB_APP_ID").then(|| "4242".to_string())
    });
    assert!(
        partial.is_err(),
        "an App ID without a key must not fall back silently"
    );
    assert!(GithubAppConfig::from_lookup(|name| {
        (name == "HSM_GITHUB_APP_ID").then(|| "not-a-number".to_string())
    })
    .is_err());
}

#[test]
fn debug_output_never_contains_secrets() {
    let config = config_for(
        "http://127.0.0.1:1",
        b"-----BEGIN PRIVATE KEY-----secret",
        None,
    );
    let token = RepoToken {
        token: "ghs_secretvalue".into(),
        expires_at: "later".into(),
    };
    let rendered = format!("{config:?} {token:?}");
    assert!(!rendered.contains("secret"), "{rendered}");
}

#[test]
fn https_remotes_on_the_app_host_are_recognised() {
    let parse = |url| parse_https_remote(url, "github.com");
    assert_eq!(
        parse("https://github.com/acme/widgets.git"),
        Some(("acme".into(), "widgets".into()))
    );
    assert_eq!(
        parse("https://github.com/acme/widgets"),
        Some(("acme".into(), "widgets".into()))
    );
    assert_eq!(
        parse("git@github.com:acme/widgets.git"),
        None,
        "SSH is not covered"
    );
    assert_eq!(parse("https://github.com.evil.example/acme/widgets"), None);
    assert_eq!(parse("https://github.com/acme/widgets/extra"), None);
    assert_eq!(parse("https://github.com/../widgets"), None);
}

#[test]
fn git_env_authenticates_only_with_the_token() {
    let env = git_auth_env(
        "github.com",
        &RepoToken {
            token: "ghs_abc".into(),
            expires_at: String::new(),
        },
    );
    let get = |name: &str| {
        env.iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.clone())
    };
    assert_eq!(get("GIT_CONFIG_COUNT").as_deref(), Some("2"));
    assert_eq!(
        get("GIT_CONFIG_KEY_0").as_deref(),
        Some("http.https://github.com/.extraheader")
    );
    let expected = base64::engine::general_purpose::STANDARD.encode("x-access-token:ghs_abc");
    assert_eq!(
        get("GIT_CONFIG_VALUE_0"),
        Some(format!("AUTHORIZATION: basic {expected}"))
    );
    assert_eq!(
        get("GIT_CONFIG_KEY_1").as_deref(),
        Some("credential.helper")
    );
    assert_eq!(
        get("GIT_CONFIG_VALUE_1").as_deref(),
        Some(""),
        "helpers disabled"
    );
}

#[test]
fn requiring_the_app_is_explicit() {
    assert!(!app_required(|_| None));
    assert!(app_required(|name| {
        (name == "HSM_GITHUB_PUSH_REQUIRE_APP").then(|| "1".to_string())
    }));
}
