use std::net::{IpAddr, SocketAddr};
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

/// Explicit trust posture for one outbound integration destination. Callers
/// choose the profile; untrusted endpoint input can never choose its own
/// exceptions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OutboundTrustProfile {
    /// Arbitrary OpenAPI/provider destinations: public addresses only, no
    /// redirects, and DNS pinned before authority is consumed.
    PublicInternet,
    /// Operator-registered MCP destination with exact managed exceptions.
    RegisteredMcp {
        allowed_origins: Vec<String>,
        allow_private: bool,
        allow_insecure_http: bool,
    },
    /// Process-configured infrastructure such as the local Executor. Loopback
    /// is intentional, but URL credentials and foreign schemes remain banned.
    TrustedInfrastructure,
}

#[derive(Clone, Debug)]
pub struct VettedEndpoint {
    pub url: reqwest::Url,
    pub hostname: String,
    pub addresses: Vec<SocketAddr>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RedirectPosture {
    Refuse,
    Follow,
}

fn redirect_posture(profile: &OutboundTrustProfile) -> RedirectPosture {
    match profile {
        OutboundTrustProfile::TrustedInfrastructure => RedirectPosture::Follow,
        OutboundTrustProfile::PublicInternet | OutboundTrustProfile::RegisteredMcp { .. } => {
            RedirectPosture::Refuse
        }
    }
}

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

fn blocked_profile_ip(ip: IpAddr, profile: &OutboundTrustProfile) -> bool {
    match profile {
        OutboundTrustProfile::TrustedInfrastructure => false,
        OutboundTrustProfile::RegisteredMcp { allow_private, .. } if *allow_private => false,
        OutboundTrustProfile::RegisteredMcp { .. } => match ip {
            IpAddr::V4(ip) => {
                let [a, b, c, _] = ip.octets();
                ip.is_private()
                    || ip.is_loopback()
                    || ip.is_link_local()
                    || ip.is_unspecified()
                    || ip.is_multicast()
                    || a == 0
                    || (a == 100 && (64..=127).contains(&b))
                    || (a == 192 && b == 0 && c == 0)
                    || (a == 198 && matches!(b, 18 | 19))
                    || a >= 240
            }
            IpAddr::V6(ip) => {
                ip.is_loopback()
                    || ip.is_unspecified()
                    || ip.is_multicast()
                    || (ip.segments()[0] & 0xfe00) == 0xfc00
                    || (ip.segments()[0] & 0xffc0) == 0xfe80
                    || ip
                        .to_ipv4_mapped()
                        .is_some_and(|mapped| blocked_profile_ip(mapped.into(), profile))
            }
        },
        OutboundTrustProfile::PublicInternet => match ip {
            IpAddr::V4(v4) => {
                v4.is_private()
                    || v4.is_loopback()
                    || v4.is_link_local()
                    || v4.is_multicast()
                    || v4.is_broadcast()
                    || v4.is_unspecified()
                    || v4.is_documentation()
                    || v4.octets()[0] >= 240
                    || (v4.octets()[0] == 198 && (v4.octets()[1] == 18 || v4.octets()[1] == 19))
                    || (v4.octets()[0] == 100 && (v4.octets()[1] & 0xC0) == 64)
            }
            IpAddr::V6(v6) => {
                v6.is_loopback()
                    || v6.is_unspecified()
                    || (v6.segments()[0] & 0xE000) != 0x2000
                    || (v6.segments()[0] == 0x2001 && v6.segments()[1] == 0x0db8)
            }
        },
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

pub fn validate_endpoint(
    raw: &str,
    profile: &OutboundTrustProfile,
) -> Result<reqwest::Url, String> {
    match profile {
        OutboundTrustProfile::PublicInternet => {
            let parsed =
                reqwest::Url::parse(raw).map_err(|error| format!("invalid URL: {error}"))?;
            if !parsed.username().is_empty() || parsed.password().is_some() {
                return Err("URL userinfo is forbidden".to_string());
            }
            if !matches!(parsed.scheme(), "http" | "https") {
                return Err(format!("disallowed scheme: {}", parsed.scheme()));
            }
            let host = parsed.host_str().ok_or("URL has no host")?;
            if host == "localhost"
                || host == "127.0.0.1"
                || host == "::1"
                || host == "[::1]"
                || host == "0.0.0.0"
                || host.ends_with(".local")
                || host.ends_with(".internal")
            {
                return Err(format!("blocked host: {host}"));
            }
            if let Ok(ip) = host.parse::<IpAddr>() {
                if blocked_profile_ip(ip, profile) {
                    return Err(format!("non-public IP: {ip}"));
                }
            }
            if host == "169.254.169.254" || host == "metadata.google.internal" {
                return Err(format!("blocked metadata endpoint: {host}"));
            }
            Ok(parsed)
        }
        OutboundTrustProfile::RegisteredMcp {
            allowed_origins,
            allow_private,
            allow_insecure_http,
        } => {
            let parsed = reqwest::Url::parse(raw)
                .map_err(|error| format!("invalid MCP endpoint: {error}"))?;
            if !matches!(parsed.scheme(), "http" | "https") {
                return Err("MCP endpoint must use http or https".to_string());
            }
            if parsed.host_str().is_none()
                || !parsed.username().is_empty()
                || parsed.password().is_some()
            {
                return Err("MCP endpoint must have a host and no URL credentials".to_string());
            }
            if parsed.scheme() == "http" && !allow_insecure_http {
                return Err(
                    "remote MCP endpoints must use HTTPS; managed policy can explicitly allow HTTP"
                        .to_string(),
                );
            }
            let host = parsed.host_str().unwrap_or_default().to_ascii_lowercase();
            if !allow_private
                && (host == "localhost"
                    || host.ends_with(".localhost")
                    || host.ends_with(".local")
                    || host.ends_with(".internal")
                    || host.ends_with(".home.arpa")
                    || host
                        .parse::<IpAddr>()
                        .ok()
                        .is_some_and(|ip| blocked_profile_ip(ip, profile)))
            {
                return Err(
                    "MCP endpoint resolves to a private, loopback, or link-local destination"
                        .to_string(),
                );
            }
            if !allowed_origins.is_empty() {
                let origin = canonical_origin_without_default_port(&parsed)?;
                let allowed = allowed_origins.iter().any(|candidate| {
                    reqwest::Url::parse(candidate)
                        .ok()
                        .and_then(|url| canonical_origin_without_default_port(&url).ok())
                        .as_deref()
                        == Some(origin.as_str())
                });
                if !allowed {
                    return Err(format!(
                        "MCP endpoint origin `{origin}` is not in HSM_MCP_HTTP_ALLOWED_ORIGINS"
                    ));
                }
            }
            Ok(parsed)
        }
        OutboundTrustProfile::TrustedInfrastructure => {
            let parsed = reqwest::Url::parse(raw)
                .map_err(|error| format!("invalid Executor endpoint: {error}"))?;
            if !matches!(parsed.scheme(), "http" | "https") {
                return Err("Executor endpoint must use http or https".to_string());
            }
            if parsed.host_str().is_none()
                || !parsed.username().is_empty()
                || parsed.password().is_some()
            {
                return Err("Executor endpoint must have a host and no URL credentials".to_string());
            }
            Ok(parsed)
        }
    }
}

fn canonical_origin_without_default_port(parsed: &reqwest::Url) -> Result<String, String> {
    let host = parsed
        .host_str()
        .ok_or_else(|| "MCP endpoint must have a host".to_string())?;
    let port = parsed
        .port_or_known_default()
        .ok_or_else(|| "MCP endpoint has no usable port".to_string())?;
    let default_port =
        (parsed.scheme() == "https" && port == 443) || (parsed.scheme() == "http" && port == 80);
    Ok(if default_port {
        format!("{}://{}", parsed.scheme(), host.to_ascii_lowercase())
    } else {
        format!("{}://{}:{port}", parsed.scheme(), host.to_ascii_lowercase())
    })
}

pub fn canonical_origin_with_port(raw: &str) -> Option<String> {
    let url = reqwest::Url::parse(raw).ok()?;
    Some(format!(
        "{}://{}:{}",
        url.scheme(),
        url.host_str()?.to_ascii_lowercase(),
        url.port_or_known_default()?
    ))
}

pub async fn vet_endpoint(
    raw: &str,
    profile: &OutboundTrustProfile,
) -> Result<VettedEndpoint, String> {
    let url = validate_endpoint(raw, profile)?;
    let hostname = url
        .host_str()
        .ok_or_else(|| match profile {
            OutboundTrustProfile::PublicInternet => "URL has no host".to_string(),
            OutboundTrustProfile::RegisteredMcp { .. } => {
                "MCP endpoint must have a host".to_string()
            }
            OutboundTrustProfile::TrustedInfrastructure => {
                "Executor endpoint must have a host".to_string()
            }
        })?
        .to_string();
    let port = url.port_or_known_default().ok_or_else(|| match profile {
        OutboundTrustProfile::PublicInternet => "URL has no usable port".to_string(),
        OutboundTrustProfile::RegisteredMcp { .. } => "MCP endpoint has no usable port".to_string(),
        OutboundTrustProfile::TrustedInfrastructure => {
            "Executor endpoint has no usable port".to_string()
        }
    })?;
    let addresses: Vec<SocketAddr> = tokio::net::lookup_host((hostname.as_str(), port))
        .await
        .map_err(|error| match profile {
            OutboundTrustProfile::PublicInternet => format!("DNS resolution failed: {error}"),
            OutboundTrustProfile::RegisteredMcp { .. } => {
                format!("MCP endpoint DNS lookup failed: {error}")
            }
            OutboundTrustProfile::TrustedInfrastructure => {
                format!("Executor endpoint DNS lookup failed: {error}")
            }
        })?
        .collect();
    validate_resolved_addresses(profile, &addresses)?;
    Ok(VettedEndpoint {
        url,
        hostname,
        addresses,
    })
}

fn validate_resolved_addresses(
    profile: &OutboundTrustProfile,
    addresses: &[SocketAddr],
) -> Result<(), String> {
    if addresses.is_empty() {
        return Err(match profile {
            OutboundTrustProfile::PublicInternet => {
                "DNS resolution returned no addresses".to_string()
            }
            OutboundTrustProfile::RegisteredMcp { .. } => {
                "MCP endpoint DNS lookup returned no addresses".to_string()
            }
            OutboundTrustProfile::TrustedInfrastructure => {
                "Executor endpoint DNS lookup returned no addresses".to_string()
            }
        });
    }
    if let Some(blocked) = addresses
        .iter()
        .find(|address| blocked_profile_ip(address.ip(), profile))
    {
        return Err(match profile {
            OutboundTrustProfile::PublicInternet => {
                format!("DNS resolved to non-public IP: {}", blocked.ip())
            }
            OutboundTrustProfile::RegisteredMcp { .. } => {
                "MCP endpoint DNS resolved to a private, loopback, or link-local destination"
                    .to_string()
            }
            OutboundTrustProfile::TrustedInfrastructure => unreachable!(),
        });
    }
    Ok(())
}

pub async fn public_internet_client(
    raw: &str,
    timeout: Duration,
) -> Result<reqwest::Client, String> {
    let vetted = vet_endpoint(raw, &OutboundTrustProfile::PublicInternet).await?;
    reqwest::Client::builder()
        .timeout(timeout)
        .redirect(reqwest::redirect::Policy::none())
        .resolve(&vetted.hostname, vetted.addresses[0])
        .build()
        .map_err(|error| error.to_string())
}

pub fn validate_oauth_token_endpoint(
    default_url: &str,
    configured_url: &str,
    allowed_origins_csv: &str,
) -> Result<(), String> {
    let parsed = validate_endpoint(configured_url, &OutboundTrustProfile::PublicInternet)?;
    if parsed.scheme() != "https" {
        return Err("OAuth token endpoints require HTTPS".to_string());
    }
    let configured_origin = canonical_origin_with_port(configured_url)
        .ok_or("OAuth token URL has no canonical origin")?;
    let default_origin = canonical_origin_with_port(default_url)
        .ok_or("default OAuth token URL has no canonical origin")?;
    let explicitly_allowed = allowed_origins_csv
        .split(',')
        .map(str::trim)
        .filter(|origin| !origin.is_empty())
        .any(|origin| origin.eq_ignore_ascii_case(&configured_origin));
    if configured_origin != default_origin && !explicitly_allowed {
        return Err("OAuth token endpoint origin is not allowlisted".to_string());
    }
    Ok(())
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
    governed_outbound_client_with_timeout(raw, None).await
}

pub async fn governed_outbound_client_with_timeout(
    raw: &str,
    timeout: Option<Duration>,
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
    if let Some(timeout) = timeout {
        builder = builder.timeout(timeout);
    }
    // Pin the resolver for THIS host to the validated addresses only.
    builder = builder.resolve_to_addrs(&host, &addrs);
    let client = builder
        .build()
        .map_err(|error| format!("failed to build governed HTTP client: {error}"))?;
    Ok((client, url))
}

pub fn client_for_vetted_endpoint(
    vetted: &VettedEndpoint,
    profile: &OutboundTrustProfile,
    timeout: Duration,
) -> Result<reqwest::Client, String> {
    let mut builder = reqwest::Client::builder()
        .timeout(timeout)
        .resolve_to_addrs(&vetted.hostname, &vetted.addresses);
    if redirect_posture(profile) == RedirectPosture::Refuse {
        builder = builder.redirect(reqwest::redirect::Policy::none());
    }
    builder.build().map_err(|error| error.to_string())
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
    // `canonicalize()` requires the path to exist; a not-yet-created target (e.g. a new
    // file under `.ssh/`) would otherwise fall through as a raw, possibly-relative path
    // that can never match the absolute `home` prefix below. Fall back to a lexical,
    // filesystem-independent absolute resolution (relative to cwd) before giving up.
    let canon = p
        .canonicalize()
        .or_else(|_| std::path::absolute(p))
        .unwrap_or_else(|_| p.to_path_buf());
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
        ".config/gh",
        ".azure",
        ".local/share/keyrings",
        ".gnupg",
        ".hsmii/release-signing",
        ".hsmii/release-lane",
        // Approval store, plugin manifests and resume maps (harness::RuntimeConfig).
        ".hsmii/runtime",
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
    // Local bearer and principal token files (e.g. ~/.hsmii/company-os-api.bearer).
    if rel_s.ends_with(".bearer") || rel_s.ends_with(".token") {
        return Err(format!(
            "refusing credential token file under home: {}",
            canon.display()
        ));
    }
    // Operator secret, credential and signing keys kept directly in ~/.hsmii
    // (company-os-operator.secret lets its holder decide approvals).
    if rel_s.starts_with(".hsmii/")
        && !rel_s[".hsmii/".len()..].contains('/')
        && (rel_s.ends_with(".secret") || rel_s.ends_with(".key"))
    {
        return Err(format!(
            "refusing Company OS secret under home: {}",
            canon.display()
        ));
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
mod sensitive_path_tests {
    use super::*;

    #[test]
    fn host_fallback_refuses_local_credential_stores() {
        if sensitive_paths_allowed() {
            return;
        }
        let Some(home) = dirs::home_dir() else {
            return;
        };
        for relative in [
            ".config/gh/hosts.yml",
            ".gnupg/pubring.kbx",
            ".hsmii/release-signing/cos-release-dev.key",
            ".hsmii/release-lane/lane.env",
            ".hsmii/company-os-api.bearer",
            ".hsmii/company-os-platform-principal.token",
            ".hsmii/runtime/approvals.json",
            ".hsmii/company-os-operator.secret",
            ".hsmii/company-credentials.key",
            ".hsmii/company-os-run-capability-signing.key",
        ] {
            assert!(
                deny_sensitive_tool_path(&home.join(relative)).is_err(),
                "{relative} must be refused"
            );
        }
        assert!(deny_sensitive_tool_path(&home.join("projects/notes.md")).is_ok());
        assert!(
            deny_sensitive_tool_path(&home.join(".hsmii/workspaces/agent-chat-t/notes.md")).is_ok(),
            "AgentChat workspaces live under ~/.hsmii/workspaces and must stay usable"
        );
    }
}

#[cfg(test)]
mod ssrf_dns_tests {
    use super::*;

    fn registered_mcp(
        allowed_origins: &[&str],
        allow_private: bool,
        allow_insecure_http: bool,
    ) -> OutboundTrustProfile {
        OutboundTrustProfile::RegisteredMcp {
            allowed_origins: allowed_origins
                .iter()
                .map(|origin| (*origin).to_string())
                .collect(),
            allow_private,
            allow_insecure_http,
        }
    }

    #[test]
    fn outbound_trust_profile_matrix_keeps_intentional_policy_differences() {
        let public = OutboundTrustProfile::PublicInternet;
        let mcp = registered_mcp(&["https://mcp.example.com"], false, false);
        let managed_private = registered_mcp(&[], true, true);
        let infrastructure = OutboundTrustProfile::TrustedInfrastructure;

        assert!(validate_endpoint("https://api.example.com/v1", &public).is_ok());
        assert!(validate_endpoint("http://127.0.0.1:4788/mcp", &public).is_err());
        assert!(validate_endpoint("https://mcp.example.com/tools", &mcp).is_ok());
        assert!(validate_endpoint("https://other.example.com/tools", &mcp).is_err());
        assert!(validate_endpoint("http://127.0.0.1:3849/mcp", &managed_private).is_ok());
        assert!(validate_endpoint("http://127.0.0.1:4788/mcp", &infrastructure).is_ok());
        assert_eq!(redirect_posture(&public), RedirectPosture::Refuse);
        assert_eq!(redirect_posture(&mcp), RedirectPosture::Refuse);
        assert_eq!(redirect_posture(&infrastructure), RedirectPosture::Follow);

        for profile in [&public, &mcp, &managed_private, &infrastructure] {
            assert!(validate_endpoint("file:///tmp/socket", profile).is_err());
            assert!(validate_endpoint("https://user:secret@example.com", profile).is_err());
        }
    }

    #[test]
    fn public_and_registered_profiles_reject_any_blocked_dns_answer() {
        let mixed = [
            SocketAddr::from(([93, 184, 216, 34], 443)),
            SocketAddr::from(([127, 0, 0, 1], 443)),
        ];
        assert!(
            validate_resolved_addresses(&OutboundTrustProfile::PublicInternet, &mixed).is_err()
        );
        assert!(validate_resolved_addresses(&registered_mcp(&[], false, false), &mixed).is_err());
        assert!(validate_resolved_addresses(&registered_mcp(&[], true, true), &mixed).is_ok());
        assert!(
            validate_resolved_addresses(&OutboundTrustProfile::TrustedInfrastructure, &mixed)
                .is_ok()
        );
    }

    #[test]
    fn oauth_composes_public_https_and_exact_origin_restrictions() {
        let default = "https://github.com/login/oauth/access_token";
        assert!(validate_oauth_token_endpoint(default, default, "").is_ok());
        assert!(validate_oauth_token_endpoint(default, "http://github.com/token", "").is_err());
        assert!(validate_oauth_token_endpoint(default, "https://127.0.0.1/token", "").is_err());
        assert!(validate_oauth_token_endpoint(
            default,
            "https://oauth.example.com/token",
            "https://oauth.example.com:443"
        )
        .is_ok());
        assert!(validate_oauth_token_endpoint(
            default,
            "https://oauth.example.com/token",
            "https://other.example.com:443"
        )
        .is_err());
    }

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
