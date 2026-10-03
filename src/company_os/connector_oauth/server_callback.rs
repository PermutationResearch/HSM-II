//! HTTPS callback only deposits a short-lived provider result. An authenticated
//! company principal must poll /complete before any token exchange or vault write.
use super::*;

pub(crate) fn public_path(path: &str) -> bool {
    path.strip_prefix("/api/company/connectors/oauth/callback/")
        .and_then(providers::provider)
        .is_some_and(|p| p.server_callback)
}

pub(super) async fn receive(
    Path(provider): Path<String>,
    RawQuery(raw): RawQuery,
    Extension(sessions): Extension<PendingSessions>,
) -> Response {
    let accepted = (|| {
        if !providers::provider(&provider).is_some_and(|p| p.server_callback) {
            return false;
        }
        let Some(raw) = raw.filter(|s| s.len() <= 16384) else {
            return false;
        };
        let mut values = std::collections::HashMap::new();
        for (key, value) in url::form_urlencoded::parse(raw.as_bytes()) {
            if matches!(key.as_ref(), "state" | "code" | "error")
                && (!valid_config_value(&value, 8192)
                    || values
                        .insert(key.into_owned(), value.into_owned())
                        .is_some())
            {
                return false;
            }
        }
        let Some(state) = values.remove("state").filter(|s| s.len() == 43) else {
            return false;
        };
        let callback = ProviderCallback {
            code: values.remove("code"),
            error: values.remove("error"),
        };
        if callback.code.is_some() == callback.error.is_some() {
            return false;
        }
        let Ok(mut sessions) = sessions.lock() else {
            return false;
        };
        sessions.receive(&state, Instant::now(), |grant| {
            if grant.client.provider != provider || grant.callback.is_some() {
                return false;
            }
            grant.callback = Some(callback);
            true
        })
    })();
    let (status, message) = if accepted {
        (
            StatusCode::OK,
            "Approval received. Return to Company OS to finish connecting your account.",
        )
    } else {
        (
            StatusCode::BAD_REQUEST,
            "This sign-in has ended or could not be verified. Return to Company OS and connect again.",
        )
    };
    (
        status,
        [
            ("cache-control", "no-store"),
            ("referrer-policy", "no-referrer"),
            (
                "content-security-policy",
                "default-src 'none'; frame-ancestors 'none'",
            ),
        ],
        Html(message),
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> (PendingSessions, session_core::Binding, String) {
        let sessions = Arc::new(Mutex::new(session_core::Sessions::new(2, 2)));
        let binding = session_core::Binding {
            company: "company".into(),
            principal: "person".into(),
            connector: "slack".into(),
        };
        let state = "a".repeat(43);
        let now = Instant::now();
        sessions.lock().unwrap().insert("session".into(), binding.clone(), state.clone(), now + Duration::from_secs(60), PendingGrant {
            client: OAuthClient { provider: "slack".into(), connector_key: "slack".into(), client_id: "fixture".into(), client_secret: None, token_url: "https://slack.com/api/oauth.v2.access".into(), granted_scopes: None },
            redirect_uri: "https://company.example/api/company/connectors/oauth/callback/slack".into(), verifier: "".into(), deadline: now + Duration::from_secs(60), callback: None,
        }, now).unwrap();
        (sessions, binding, state)
    }

    #[tokio::test]
    async fn callback_only_deposits_once_and_cannot_settle_a_company_account() {
        let (sessions, binding, state) = fixture();
        let response = receive(
            Path("slack".into()),
            RawQuery(Some(format!("state={state}&code=provider-code"))),
            Extension(sessions.clone()),
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()["cache-control"], "no-store");
        let duplicate = receive(
            Path("slack".into()),
            RawQuery(Some(format!("state={state}&code=replacement"))),
            Extension(sessions.clone()),
        )
        .await;
        assert_eq!(duplicate.status(), StatusCode::BAD_REQUEST);
        let mut sessions = sessions.lock().unwrap();
        assert_eq!(
            sessions
                .saved("session", &binding, &state, Instant::now())
                .unwrap(),
            None,
            "A browser callback never saves credentials or settles the account"
        );
        assert_eq!(
            sessions
                .pending_mut("session", &binding, &state, Instant::now())
                .unwrap()
                .callback
                .as_ref()
                .unwrap()
                .code
                .as_deref(),
            Some("provider-code")
        );
        let foreign = session_core::Binding {
            principal: "other".into(),
            ..binding.clone()
        };
        assert!(
            sessions
                .pending_mut("session", &foreign, &state, Instant::now())
                .is_err()
        );
    }

    #[tokio::test]
    async fn wrong_provider_state_and_duplicate_query_keys_preserve_the_pending_grant() {
        let (sessions, binding, state) = fixture();
        for (provider, query) in [
            ("notion", format!("state={state}&code=wrong-provider")),
            (
                "slack",
                format!("state={}&code=wrong-state", "b".repeat(43)),
            ),
            ("slack", format!("state={state}&code=one&code=two")),
            (
                "slack",
                format!("state={state}&code=one&error=access_denied"),
            ),
        ] {
            assert_eq!(
                receive(
                    Path(provider.into()),
                    RawQuery(Some(query)),
                    Extension(sessions.clone())
                )
                .await
                .status(),
                StatusCode::BAD_REQUEST
            );
        }
        assert!(
            sessions
                .lock()
                .unwrap()
                .pending_mut("session", &binding, &state, Instant::now())
                .unwrap()
                .callback
                .is_none()
        );
    }

    #[test]
    fn public_transport_exception_is_exact() {
        for provider in ["slack", "notion", "stripe"] {
            assert!(public_path(&format!(
                "/api/company/connectors/oauth/callback/{provider}"
            )));
        }
        for path in [
            "/api/company/connectors/oauth/callback/google",
            "/api/company/connectors/oauth/callback/slack/complete",
            "/api/company/connectors/oauth/callback/slack/",
            "/api/company/companies/id/connectors/oauth/slack/complete",
        ] {
            assert!(!public_path(path));
        }
    }
}
