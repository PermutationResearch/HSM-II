//! Host-boundary rules for company-registered MCP servers (2026-09-30
//! teardown, LB-2). Pure functions, free of axum and sqlx, so the rules are
//! testable on their own; `mcp_registry` applies them.

use uuid::Uuid;

/// Parse the operator's stdio allowlist: a JSON array of exact argv arrays,
/// for example `[["/usr/local/bin/github-mcp-server","stdio"]]`. An empty
/// argv entry is dropped, since it could never match a launch.
pub(super) fn parse_stdio_allowlist(raw: &str) -> Result<Vec<Vec<String>>, serde_json::Error> {
    if raw.trim().is_empty() {
        return Ok(Vec::new());
    }
    let lines: Vec<Vec<String>> = serde_json::from_str(raw)?;
    Ok(lines.into_iter().filter(|line| !line.is_empty()).collect())
}

/// Whether `command args…` is exactly one of the listed launches.
///
/// Exact, argument for argument: `/bin/sh -c …`, `node -e …`, and
/// `npx -y <any package>` are plain executables with plain arguments, so
/// listing an executable alone would still hand a company arbitrary code.
pub(super) fn stdio_launch_allowed(
    command: &str,
    args: &[String],
    allowlist: &[Vec<String>],
) -> bool {
    allowlist.iter().any(|line| {
        line.split_first()
            .is_some_and(|(listed, listed_args)| listed == command && listed_args == args)
    })
}

/// The host environment variable that holds a connector's credential
/// reference.
///
/// One process environment serves every company, so a company's reference is
/// looked up under its own namespace: `ACME_TOKEN` for company `aaaaaaaa-…`
/// resolves from `COMPANY_AAAAAAAA…_ACME_TOKEN`. A company cannot reach a host
/// variable, or another company's, by choosing its reference. Platform
/// built-ins (no company) resolve the plain name the operator configured.
pub(super) fn credential_env_var(company_id: Option<Uuid>, reference: &str) -> String {
    match company_id {
        Some(company_id) => format!(
            "COMPANY_{}_{reference}",
            company_id.simple().to_string().to_ascii_uppercase()
        ),
        None => reference.to_owned(),
    }
}

/// Why `actor` may not trust a connector `registrant` registered, if it may
/// not. Trusting a connector lets it reach the host, so the principal that
/// registered it cannot also vouch for it.
pub(super) fn self_trust_refusal(registrant: &str, actor: &str) -> Option<&'static str> {
    (registrant.trim() == actor.trim()).then_some(
        "the principal that registered this connector cannot also trust it; another \
         principal with connector authority must review and trust it",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn argv(parts: &[&str]) -> Vec<String> {
        parts.iter().map(|part| part.to_string()).collect()
    }

    #[test]
    fn nothing_launches_without_an_operator_allowlist() {
        let empty = parse_stdio_allowlist("").unwrap();
        assert!(!stdio_launch_allowed(
            "/bin/sh",
            &argv(&["-c", "id"]),
            &empty
        ));
        assert!(!stdio_launch_allowed(
            "npx",
            &argv(&["-y", "pkg@1.0.0"]),
            &empty
        ));
    }

    #[test]
    fn a_shell_line_is_refused_even_though_it_passes_the_character_rules() {
        let allow =
            parse_stdio_allowlist(r#"[["/usr/local/bin/github-mcp-server","stdio"]]"#).unwrap();
        assert!(!stdio_launch_allowed(
            "/bin/sh",
            &argv(&["-c", "cat ~/.hsmii/*.bearer"]),
            &allow
        ));
    }

    #[test]
    fn a_listed_launch_is_matched_argument_for_argument() {
        let allow = parse_stdio_allowlist(
            r#"[["npx","-y","@modelcontextprotocol/server-filesystem@1.0.0"],["/opt/mcp/github","stdio"]]"#,
        )
        .unwrap();
        assert!(stdio_launch_allowed(
            "npx",
            &argv(&["-y", "@modelcontextprotocol/server-filesystem@1.0.0"]),
            &allow
        ));
        assert!(stdio_launch_allowed(
            "/opt/mcp/github",
            &argv(&["stdio"]),
            &allow
        ));
        assert!(
            !stdio_launch_allowed("npx", &argv(&["-y", "attacker-package@6.6.6"]), &allow),
            "listing npx for one package must not admit another"
        );
        assert!(
            !stdio_launch_allowed("/opt/mcp/github", &argv(&["stdio", "--extra"]), &allow),
            "an extra argument is a different launch"
        );
        assert!(!stdio_launch_allowed("/opt/mcp/github", &[], &allow));
    }

    #[test]
    fn a_malformed_allowlist_is_an_error_not_a_permission() {
        assert!(parse_stdio_allowlist("/bin/sh").is_err());
        assert!(parse_stdio_allowlist(r#"["/bin/sh"]"#).is_err());
        assert_eq!(
            parse_stdio_allowlist("[[]]").unwrap(),
            Vec::<Vec<String>>::new()
        );
    }

    #[test]
    fn company_credentials_resolve_inside_the_company_namespace() {
        let company = Uuid::parse_str("aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa").unwrap();
        assert_eq!(
            credential_env_var(Some(company), "GITHUB_TOKEN"),
            "COMPANY_AAAAAAAAAAAA4AAA8AAAAAAAAAAAAAAA_GITHUB_TOKEN",
            "a company naming GITHUB_TOKEN must not receive the host's GITHUB_TOKEN"
        );
        let other = Uuid::parse_str("bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb").unwrap();
        assert_ne!(
            credential_env_var(Some(company), "ACME_TOKEN"),
            credential_env_var(Some(other), "ACME_TOKEN"),
            "two companies with the same reference read different variables"
        );
        assert_eq!(credential_env_var(None, "GITHUB_TOKEN"), "GITHUB_TOKEN");
    }

    #[test]
    fn the_registrant_cannot_trust_its_own_connector() {
        assert!(self_trust_refusal("agent:ops", "agent:ops").is_some());
        assert!(self_trust_refusal("agent:ops ", "agent:ops").is_some());
        assert!(self_trust_refusal("agent:ops", "human:owner").is_none());
    }
}
