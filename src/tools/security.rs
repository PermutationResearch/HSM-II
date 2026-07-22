use std::net::IpAddr;
use std::path::{Component, Path, PathBuf};

fn env_truthy(name: &str) -> bool {
    std::env::var(name)
        .map(|v| {
            let s = v.trim();
            s == "1" || s.eq_ignore_ascii_case("true") || s.eq_ignore_ascii_case("yes")
        })
        .unwrap_or(false)
}

fn private_egress_allowed() -> bool {
    env_truthy("HSM_ALLOW_PRIVATE_EGRESS")
}

fn blocked_hostname(host: &str) -> bool {
    let h = host.trim().to_ascii_lowercase();
    if h.is_empty() {
        return true;
    }
    if h == "localhost" || h.ends_with(".localhost") || h.ends_with(".local") {
        return true;
    }
    if h == "host.docker.internal" || h == "gateway.docker.internal" {
        return true;
    }
    false
}

fn blocked_ip(ip: IpAddr) -> bool {
    if private_egress_allowed() {
        return false;
    }
    match ip {
        IpAddr::V4(v4) => {
            v4.is_private()
                || v4.is_loopback()
                || v4.is_link_local()
                || v4.is_broadcast()
                || v4.is_unspecified()
                || v4.is_multicast()
        }
        IpAddr::V6(v6) => {
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || v6.is_unique_local()
                || v6.is_unicast_link_local()
        }
    }
}

pub fn validate_outbound_url(raw: &str) -> Result<reqwest::Url, String> {
    let url = reqwest::Url::parse(raw.trim()).map_err(|e| format!("invalid URL: {e}"))?;
    let scheme = url.scheme().to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return Err("only http/https URLs are allowed".to_string());
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("URL credentials are forbidden; use a vault reference".to_string());
    }
    let host = url
        .host_str()
        .ok_or_else(|| "URL must include a host".to_string())?;
    if blocked_hostname(host) && !private_egress_allowed() {
        return Err("URL host is blocked by SSRF policy".to_string());
    }
    if let Ok(ip) = host.parse::<IpAddr>() {
        if blocked_ip(ip) {
            return Err("private or local IPs are blocked by SSRF policy".to_string());
        }
    }
    Ok(url)
}

/// Resolves `host` and returns the validated socket addresses, or an error if
/// ANY resolved address is blocked by SSRF policy.
///
/// This closes the SSRF-via-DNS hole that [`validate_outbound_url`] alone
/// leaves open: that function only inspects the host when it is ALREADY a
/// literal IP, so `internal.evil.com` resolving to `127.0.0.1` sails through.
/// Here the name is actually resolved and every answer is checked. Rejecting on
/// ANY blocked address (not just all) is deliberate — a name that resolves to
/// both a public and a private address is exactly the rebinding shape an
/// attacker uses.
///
/// # Errors
///
/// Resolution failure, or any resolved address blocked by policy.
pub async fn resolve_and_validate_host(
    host: &str,
    port: u16,
) -> Result<Vec<std::net::SocketAddr>, String> {
    // A literal IP needs no lookup, but still must pass the block list.
    if let Ok(ip) = host.parse::<IpAddr>() {
        if blocked_ip(ip) {
            return Err("private or local IPs are blocked by SSRF policy".to_string());
        }
        return Ok(vec![std::net::SocketAddr::new(ip, port)]);
    }
    let addrs: Vec<std::net::SocketAddr> = tokio::net::lookup_host((host, port))
        .await
        .map_err(|error| format!("host resolution failed: {error}"))?
        .collect();
    if addrs.is_empty() {
        return Err("host did not resolve to any address".to_string());
    }
    for addr in &addrs {
        if blocked_ip(addr.ip()) {
            return Err(
                "host resolves to a private or local IP (blocked by SSRF policy)".to_string(),
            );
        }
    }
    Ok(addrs)
}

/// Builds a DNS-PINNED, redirect-off HTTP client for one already-validated
/// outbound URL (bead `hsm-typed-worker-external-lane-5dq`).
///
/// Two protections beyond [`validate_outbound_url`]:
///
/// 1. **DNS pinning.** The host is resolved and validated ONCE, then the
///    client's DNS for that host is pinned to the validated addresses via
///    `reqwest`'s `resolve_to_addrs`. A rebinding attack that flips the name to
///    an internal IP between validation and connect cannot take effect, because
///    the client never re-resolves.
/// 2. **Redirects off.** `Policy::none()` — a `30x` to `http://169.254.169.254/`
///    (or any internal target) is returned as a redirect response, never
///    followed, so the validated pin cannot be escaped via a redirect.
///
/// # Errors
///
/// Invalid/blocked URL, resolution failure, blocked resolved address, or client
/// build failure.
pub async fn governed_outbound_client(
    raw: &str,
) -> Result<(reqwest::Client, reqwest::Url), String> {
    let url = validate_outbound_url(raw)?;
    let host = url
        .host_str()
        .ok_or_else(|| "URL must include a host".to_string())?
        .to_owned();
    let port = url
        .port_or_known_default()
        .ok_or_else(|| "URL has no resolvable port".to_string())?;
    let addrs = resolve_and_validate_host(&host, port).await?;

    let mut builder = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none());
    // Pin the resolver for THIS host to the validated addresses only.
    builder = builder.resolve_to_addrs(&host, &addrs);
    let client = builder
        .build()
        .map_err(|error| format!("failed to build governed HTTP client: {error}"))?;
    Ok((client, url))
}

pub fn sanitize_working_dir_input(raw: &str) -> Result<&str, String> {
    let t = raw.trim();
    if t.is_empty() {
        return Err("working_dir is empty".to_string());
    }
    if t.contains('\0') || t.contains('\n') || t.contains('\r') {
        return Err("working_dir contains disallowed control characters".to_string());
    }
    Ok(t)
}

/// When set, [`deny_sensitive_tool_path`] allows home-dir secret locations (not recommended).
pub fn sensitive_paths_allowed() -> bool {
    env_truthy("HSM_ALLOW_SENSITIVE_PATHS")
}

/// Expand `~/` using the process home dir; otherwise return `path` as [`PathBuf`].
pub fn expand_user_path_hint(raw: &str) -> PathBuf {
    let t = raw.trim();
    if let Some(rest) = t.strip_prefix("~/") {
        if let Some(h) = dirs::home_dir() {
            return h.join(rest);
        }
    }
    PathBuf::from(t)
}

/// Block obvious operator-secret paths (`.ssh`, cloud CLIs, `.env`) when tools touch the host FS.
pub fn deny_sensitive_tool_path(p: &Path) -> Result<(), String> {
    if sensitive_paths_allowed() {
        return Ok(());
    }
    let Some(home) = dirs::home_dir() else {
        return Ok(());
    };
    let canon = p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    let Ok(rel) = canon.strip_prefix(&home) else {
        return Ok(());
    };
    let rel_s = rel.to_string_lossy().replace('\\', "/");
    let first = rel
        .components()
        .next()
        .and_then(|c| c.as_os_str().to_str())
        .unwrap_or("");
    let blocked_prefixes = [
        ".ssh",
        ".kube",
        ".aws",
        ".docker",
        ".config/gcloud",
        ".azure",
        ".local/share/keyrings",
    ];
    if blocked_prefixes
        .iter()
        .any(|pre| rel_s == *pre || rel_s.starts_with(&format!("{pre}/")))
    {
        return Err(format!(
            "refusing path under home secret/config area: {} (set HSM_ALLOW_SENSITIVE_PATHS=1 to override — not recommended)",
            canon.display()
        ));
    }
    if first == ".env" || rel_s.ends_with("/.env") || rel_s.contains("/.env/") {
        return Err(format!(
            "refusing .env under home: {} (set HSM_ALLOW_SENSITIVE_PATHS=1 to override)",
            canon.display()
        ));
    }
    if rel_s == ".git-credentials" || rel_s.ends_with("/.git-credentials") {
        return Err(format!(
            "refusing git credentials file: {}",
            canon.display()
        ));
    }
    if rel_s == ".netrc" || rel_s.ends_with("/.netrc") {
        return Err(format!("refusing .netrc: {}", canon.display()));
    }
    Ok(())
}

/// Deny credential-bearing files inside an agent workspace. Unlike the host
/// escape hatch above, this policy cannot be disabled by process environment:
/// a task-scoped model must never inherit authority from checkout secrets.
pub fn deny_untrusted_workspace_path(p: &Path) -> Result<(), String> {
    for component in p.components() {
        let Component::Normal(name) = component else {
            continue;
        };
        let name = name.to_string_lossy();
        let blocked_directory = matches!(
            name.as_ref(),
            ".git"
                | ".ssh"
                | ".aws"
                | ".kube"
                | ".docker"
                | ".azure"
                | ".claude"
                | ".cursor"
                | ".codex"
        );
        let blocked_file = matches!(name.as_ref(), ".netrc" | ".git-credentials")
            || (name == ".env"
                || (name.starts_with(".env.")
                    && !matches!(
                        name.as_ref(),
                        ".env.example" | ".env.sample" | ".env.template"
                    )));
        if blocked_directory || blocked_file {
            return Err(format!(
                "refusing credential-bearing path inside agent workspace: {}",
                p.display()
            ));
        }
    }
    Ok(())
}

pub fn validate_archive_member_path(entry: &str) -> Result<(), String> {
    let e = entry.trim();
    if e.is_empty() {
        return Ok(());
    }
    let p = Path::new(e);
    if p.is_absolute() {
        return Err(format!("archive entry is absolute path: {e}"));
    }
    for c in p.components() {
        if matches!(
            c,
            Component::ParentDir | Component::RootDir | Component::Prefix(_)
        ) {
            return Err(format!("archive entry escapes destination: {e}"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod ssrf_dns_tests {
    use super::*;

    #[test]
    fn literal_private_ip_url_is_still_rejected() {
        // The pre-existing literal-IP path must keep working.
        assert!(validate_outbound_url("http://127.0.0.1/x").is_err());
        assert!(validate_outbound_url("http://10.0.0.5/x").is_err());
        assert!(validate_outbound_url("http://169.254.169.254/latest").is_err());
    }

    #[test]
    fn outbound_urls_reject_embedded_credentials() {
        let error = validate_outbound_url("https://operator:secret@example.com/wake")
            .expect_err("URL userinfo must not cross an outbound boundary");
        assert!(error.contains("vault reference"), "{error}");
    }

    #[test]
    fn a_public_literal_ip_url_is_allowed() {
        assert!(validate_outbound_url("https://93.184.216.34/").is_ok());
    }

    #[tokio::test]
    async fn a_hostname_resolving_to_loopback_is_blocked_once_resolved() {
        // The SSRF-via-DNS hole: `validate_outbound_url` only inspects LITERAL
        // IPs, so it never resolves a name. A hostname that is not in the
        // string blocklist but resolves to an internal IP therefore passes it —
        // demonstrated by a plain public name sailing through the url-only
        // check (it is not resolved, so no address is examined):
        assert!(
            validate_outbound_url("http://example.com/").is_ok(),
            "the url-only check does not resolve the host — that is the gap"
        );
        // The resolver closes it: `localhost` resolves to 127.0.0.1 / ::1 and is
        // rejected. (`localhost` is a deterministic, offline stand-in for any
        // internal name the string blocklist cannot enumerate.)
        let resolved = resolve_and_validate_host("localhost", 8080).await;
        assert!(
            resolved.is_err(),
            "a loopback-resolving host must be blocked: {resolved:?}"
        );
    }

    #[tokio::test]
    async fn a_literal_private_ip_host_is_blocked_without_resolution() {
        assert!(resolve_and_validate_host("10.1.2.3", 443).await.is_err());
        assert!(resolve_and_validate_host("127.0.0.1", 80).await.is_err());
    }

    #[tokio::test]
    async fn a_literal_public_ip_host_pins_to_exactly_that_address() {
        let addrs = resolve_and_validate_host("93.184.216.34", 443)
            .await
            .expect("public IP validates");
        assert_eq!(addrs.len(), 1);
        assert_eq!(addrs[0].ip().to_string(), "93.184.216.34");
        assert_eq!(addrs[0].port(), 443);
        // The governed client builds for a public literal IP (no network I/O
        // performed — only the resolver is pinned and redirects disabled).
        assert!(governed_outbound_client("https://93.184.216.34/")
            .await
            .is_ok());
    }
}
