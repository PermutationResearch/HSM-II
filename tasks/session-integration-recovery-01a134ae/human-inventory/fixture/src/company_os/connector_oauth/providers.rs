//! Reviewed OAuth protocol differences. No provider URLs or credential formats
//! are inferred from a connector name or supplied by the browser.
use serde_json::Value;

#[derive(Clone, Copy)]
pub(super) struct Provider {
    pub key: &'static str,
    pub authorize: &'static str,
    pub token: &'static str,
    pub identity: &'static str,
    pub env: &'static str,
    pub secret_required: bool,
    pub pkce: bool,
    pub server_callback: bool,
    pub setup_url: &'static str,
}

pub(super) fn provider(key: &str) -> Option<Provider> {
    let (authorize, token, identity, env, secret_required, pkce, server_callback, setup_url) =
        match key {
            "google" => (
                "https://accounts.google.com/o/oauth2/v2/auth",
                "https://oauth2.googleapis.com/token",
                "https://openidconnect.googleapis.com/v1/userinfo",
                "GOOGLE",
                true,
                true,
                false,
                "https://developers.google.com/identity/protocols/oauth2/native-app",
            ),
            "microsoft" => (
                "https://login.microsoftonline.com/common/oauth2/v2.0/authorize",
                "https://login.microsoftonline.com/common/oauth2/v2.0/token",
                "https://graph.microsoft.com/v1.0/me?$select=id,displayName,mail,userPrincipalName",
                "MICROSOFT",
                false,
                true,
                false,
                "https://learn.microsoft.com/en-us/entra/identity-platform/scenario-desktop-app-registration",
            ),
            "github" => (
                "https://github.com/login/oauth/authorize",
                "https://github.com/login/oauth/access_token",
                "https://api.github.com/user",
                "GITHUB",
                true,
                true,
                false,
                "https://docs.github.com/en/apps/oauth-apps/building-oauth-apps/authorizing-oauth-apps",
            ),
            "slack" => (
                "https://slack.com/oauth/v2/authorize",
                "https://slack.com/api/oauth.v2.access",
                "https://slack.com/api/auth.test",
                "SLACK",
                true,
                false,
                true,
                "https://docs.slack.dev/authentication/installing-with-oauth/",
            ),
            "notion" => (
                "https://api.notion.com/v1/oauth/authorize",
                "https://api.notion.com/v1/oauth/token",
                "https://api.notion.com/v1/users/me",
                "NOTION",
                true,
                false,
                true,
                "https://developers.notion.com/docs/authorization",
            ),
            "stripe" => (
                "https://connect.stripe.com/oauth/authorize",
                "https://connect.stripe.com/oauth/token",
                "https://api.stripe.com/v1/account",
                "STRIPE",
                true,
                false,
                true,
                "https://docs.stripe.com/connect/oauth-reference",
            ),
            _ => return None,
        };
    let key = match key {
        "google" => "google",
        "microsoft" => "microsoft",
        "github" => "github",
        "slack" => "slack",
        "notion" => "notion",
        "stripe" => "stripe",
        _ => unreachable!(),
    };
    Some(Provider {
        key,
        authorize,
        token,
        identity,
        env,
        secret_required,
        pkce,
        server_callback,
        setup_url,
    })
}

pub(super) fn scopes(provider: &str, service_scopes: &[&str]) -> Vec<String> {
    let mut result = service_scopes
        .iter()
        .map(|s| s.to_string())
        .collect::<Vec<_>>();
    if matches!(provider, "google" | "microsoft") {
        result.extend(["openid", "email"].map(str::to_string));
    }
    if provider == "microsoft" {
        result.push("offline_access".into());
    }
    result
}

pub(super) fn valid_secret(value: &str) -> bool {
    !value.is_empty() && value.len() <= 16384 && !value.chars().any(char::is_control)
}

/// Slack's bot and user tokens have different authority. Only the requested
/// bot installation is accepted; authed_user is never used as a fallback.
pub(super) fn validate_tokens(provider: &str, tokens: &Value) -> Result<(), &'static str> {
    if tokens.get("error").is_some() || (provider == "slack" && tokens["ok"] != true) {
        return Err("The provider rejected the authorization request");
    }
    if tokens["access_token"]
        .as_str()
        .is_none_or(|s| !valid_secret(s))
    {
        return Err("OAuth provider returned no valid access token");
    }
    let kind = tokens["token_type"].as_str();
    let valid_kind = if provider == "slack" {
        kind == Some("bot")
    } else {
        kind.is_some_and(|k| k.eq_ignore_ascii_case("bearer"))
    };
    if !valid_kind
        || tokens
            .get("refresh_token")
            .filter(|s| !s.is_null())
            .is_some_and(|s| s.as_str().is_none_or(|s| !valid_secret(s)))
    {
        return Err("OAuth provider returned an invalid credential type");
    }
    Ok(())
}

/// Expiring providers must supply a valid lifetime. GitHub OAuth and Slack
/// non-rotating installs may issue long-lived tokens; do not invent an expiry.
pub(super) fn expiry_seconds(provider: &str, tokens: &Value) -> Result<Option<i64>, &'static str> {
    match tokens.get("expires_in") {
        Some(v) => v
            .as_i64()
            .filter(|n| *n > 0 && *n <= 31_536_000)
            .map(Some)
            .ok_or("OAuth provider returned an invalid credential expiry"),
        None if matches!(provider, "github" | "slack" | "notion" | "stripe") => Ok(None),
        None => Err("OAuth provider omitted a valid credential expiry"),
    }
}

pub(super) fn granted_scopes(
    provider: &str,
    required: &[&str],
    tokens: &Value,
) -> Result<Vec<String>, &'static str> {
    let expected = scopes(provider, required);
    let Some(raw) = tokens.get("scope") else {
        // RFC 6749 permits omission when unchanged. GitHub and Slack explicitly
        // return scopes; omitting theirs would hide a different permission set.
        return if matches!(provider, "github" | "slack" | "stripe") {
            Err("The provider did not confirm the granted permissions")
        } else {
            Ok(expected)
        };
    };
    let raw = raw
        .as_str()
        .ok_or("OAuth provider returned invalid scopes")?;
    let actual = raw
        .split(|c: char| c.is_whitespace() || c == ',')
        .filter(|s| !s.is_empty())
        .map(|s| match (provider, s) {
            ("google", "https://www.googleapis.com/auth/userinfo.email") => "email",
            ("google", "https://www.googleapis.com/auth/userinfo.profile") => "profile",
            ("microsoft", s) => s.strip_prefix("https://graph.microsoft.com/").unwrap_or(s),
            _ => s,
        })
        .collect::<Vec<_>>();
    if required.iter().any(|s| !actual.contains(s))
        || actual.iter().any(|s| {
            !(required.contains(s)
                || matches!(provider, "google" | "microsoft")
                    && matches!(*s, "openid" | "email" | "profile" | "offline_access"))
        })
    {
        return Err(
            "Provider permissions differ from this connector's requested access. Review the registration and sign in again.",
        );
    }
    Ok(actual.iter().map(|s| s.to_string()).collect())
}

pub(super) fn identity(
    provider: &str,
    data: &Value,
    tokens: &Value,
) -> Result<(String, String), &'static str> {
    let text = |v: &Value| {
        v.as_str()
            .filter(|s| !s.trim().is_empty() && s.len() <= 512 && !s.chars().any(char::is_control))
            .map(str::to_owned)
    };
    let subject = match provider {
        "google" => text(&data["sub"]),
        "github" => data["id"]
            .as_u64()
            .filter(|id| *id > 0)
            .map(|id| id.to_string()),
        "slack" if data["ok"] == true => text(&data["team_id"])
            .zip(text(&data["user_id"]))
            .map(|(team, user)| format!("{team}:{user}")),
        "slack" => None,
        "notion" if data["type"] == "bot" && data["id"] == tokens["bot_id"] => {
            text(&tokens["workspace_id"])
                .zip(text(&data["id"]))
                .map(|(workspace, bot)| format!("{workspace}:{bot}"))
        }
        "notion" => None,
        "stripe" if data["id"] == tokens["stripe_user_id"] => text(&data["id"]),
        "stripe" => None,
        "microsoft" => text(&data["id"]),
        _ => None,
    }
    .ok_or("Provider did not confirm a stable account identity")?;
    let label = match provider {
        "google" if data["email_verified"] == true => text(&data["email"]),
        "microsoft" => text(&data["mail"]).or_else(|| text(&data["userPrincipalName"])),
        "github" => text(&data["login"]),
        "slack" => text(&data["team"]),
        "notion" => text(&tokens["workspace_name"]),
        "stripe" => text(&data["business_profile"]["name"]).or_else(|| text(&data["email"])),
        _ => None,
    }
    .unwrap_or_else(|| subject.clone());
    Ok((subject, label))
}

pub(super) fn public_callback(base: &str, provider: &str) -> Option<String> {
    let parsed = url::Url::parse(base).ok()?;
    let host = parsed.host_str()?;
    if parsed.scheme() != "https"
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
        || parsed.path() != "/"
        || host == "localhost"
        || host.ends_with(".localhost")
        // `Url::host_str` returns IPv6 literals bracketed (e.g. "[::1]"),
        // which `IpAddr::from_str` rejects, so parsing `host` as an `IpAddr`
        // misses IPv6 loopback/literal hosts entirely. `Url::host()` returns
        // the parsed `url::Host` directly and catches both families.
        || matches!(parsed.host(), Some(url::Host::Ipv4(_)) | Some(url::Host::Ipv6(_)))
        || self::provider(provider).is_none()
    {
        return None;
    }
    Some(format!(
        "{}/api/company/connectors/oauth/callback/{provider}",
        parsed.origin().ascii_serialization()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn new_account_catalog_routes_to_the_registered_provider() {
        for key in ["github", "slack", "notion", "stripe"] {
            let spec = crate::company_os::account_connectors::connector(key)
                .unwrap_or_else(|| panic!("{key} must be connectable from the account catalog"));
            let descriptor = provider(spec.provider).unwrap();
            assert_eq!(descriptor.key, key);
            assert_eq!(spec.account_provider, key);
            assert!(!crate::company_os::account_connectors::tools(spec).is_empty());
        }
    }

    #[test]
    fn non_oidc_providers_do_not_request_google_sign_in_scopes() {
        assert_eq!(scopes("github", &["read:user"]), ["read:user"]);
        assert_eq!(scopes("slack", &["channels:read"]), ["channels:read"]);
        assert!(scopes("notion", &[]).is_empty());
        assert_eq!(scopes("stripe", &["read_only"]), ["read_only"]);
        assert!(scopes("microsoft", &["Mail.Read"]).contains(&"offline_access".into()));
        assert!(
            !scopes("google", &[]).contains(&"offline_access".into()),
            "Google requests offline access as an authorization parameter"
        );
    }

    #[test]
    fn provider_errors_and_user_tokens_cannot_become_slack_bot_connections() {
        assert!(validate_tokens("slack", &json!({"ok":false,"error":"invalid_code"})).is_err());
        assert!(validate_tokens(
            "slack",
            &json!({"ok":true,"authed_user":{"access_token":"secret","token_type":"user"}})
        )
        .is_err());
        assert!(validate_tokens(
            "slack",
            &json!({"ok":true,"access_token":"token","token_type":"bot"})
        )
        .is_ok());
        assert!(validate_tokens(
            "github",
            &json!({"access_token":"token","token_type":"bearer","error":"bad_verification_code"})
        )
        .is_err());
    }

    #[test]
    fn long_lived_tokens_are_accepted_without_fabricating_lifetime_or_refresh() {
        let tokens = json!({"access_token":"token","token_type":"bearer"});
        assert!(validate_tokens("github", &tokens).is_ok());
        assert!(validate_tokens(
            "notion",
            &json!({"access_token":"token","token_type":"bearer","refresh_token":null})
        )
        .is_ok());
        assert_eq!(expiry_seconds("github", &tokens), Ok(None));
        assert!(expiry_seconds("google", &tokens).is_err());
        assert!(expiry_seconds("slack", &json!({"expires_in":0})).is_err());
        assert_eq!(
            expiry_seconds("slack", &json!({"expires_in":43200})),
            Ok(Some(43200))
        );
        assert!(
            validate_tokens(
                "google",
                &json!({"access_token":"refreshed","token_type":"Bearer","expires_in":3600})
            )
            .is_ok(),
            "A refresh response may omit the unchanged refresh token"
        );
    }

    #[test]
    fn comma_scopes_are_checked_without_accepting_wider_or_reduced_access() {
        assert!(granted_scopes(
            "slack",
            &["channels:read", "channels:history"],
            &json!({"scope":"channels:read,channels:history"})
        )
        .is_ok());
        assert!(granted_scopes(
            "slack",
            &["channels:read", "channels:history"],
            &json!({"scope":"channels:read"})
        )
        .is_err());
        assert!(
            granted_scopes("github", &["read:user"], &json!({"scope":"read:user,repo"})).is_err()
        );
        assert!(granted_scopes("stripe", &["read_only"], &json!({"scope":"read_write"})).is_err());
        assert!(granted_scopes("github", &["read:user"], &json!({})).is_err());
    }

    #[test]
    fn provider_identity_is_bound_to_the_token_account() {
        assert_eq!(
            identity("github", &json!({"id":42,"login":"operator"}), &json!({})),
            Ok(("42".into(), "operator".into()))
        );
        assert!(identity(
            "stripe",
            &json!({"id":"acct_b"}),
            &json!({"stripe_user_id":"acct_a"})
        )
        .is_err());
        assert!(identity(
            "notion",
            &json!({"type":"bot","id":"bot_b"}),
            &json!({"bot_id":"bot_a","workspace_id":"ws"})
        )
        .is_err());
        assert_eq!(
            identity(
                "slack",
                &json!({"ok":true,"team_id":"T1","user_id":"U1","team":"Operations"}),
                &json!({})
            ),
            Ok(("T1:U1".into(), "Operations".into()))
        );
        assert!(identity(
            "slack",
            &json!({"ok":false,"team_id":"T1","user_id":"U1"}),
            &json!({})
        )
        .is_err());
    }

    #[test]
    fn callback_registration_requires_a_public_https_origin() {
        assert_eq!(
            public_callback("https://company.example", "slack"),
            Some("https://company.example/api/company/connectors/oauth/callback/slack".into())
        );
        for base in [
            "http://company.example",
            "https://user:password@company.example",
            "https://localhost",
            "https://127.0.0.1",
            "https://company.example/other",
            "https://company.example/?token=secret",
        ] {
            assert!(
                public_callback(base, "slack").is_none(),
                "must reject {base}"
            );
        }
    }
}
