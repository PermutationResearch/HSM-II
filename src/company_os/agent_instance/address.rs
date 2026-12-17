//! Addresses an instance can send to. Every address names its transport
//! explicitly; a bare name is refused so a typo can never fall through to a
//! different delivery path.

use uuid::Uuid;

const MAX_PRINCIPAL_CHARS: usize = 200;
const MAX_EMAIL_CHARS: usize = 320;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum InstanceAddress {
    /// `instance:<name>` or `agent:<name>`: an active agent of this company.
    Instance(String),
    /// `run:<uuid>`: the agent bound to one of this company's runs.
    Run(Uuid),
    /// `mcp:<principal>`: an outside harness holding an active principal token.
    Mcp(String),
    /// `email:<address>`: a known company contact; approval-gated, then queued
    /// for the external mail worker.
    Email(String),
}

impl InstanceAddress {
    pub(crate) fn parse(raw: &str) -> Result<Self, String> {
        let raw = raw.trim();
        let Some((scheme, rest)) = raw.split_once(':') else {
            return Err(
                "address must start with instance:, agent:, run:, mcp:, or email:".to_string(),
            );
        };
        let rest = rest.trim();
        match scheme.trim().to_ascii_lowercase().as_str() {
            "instance" | "agent" => principal_name(rest, "instance").map(Self::Instance),
            "run" => Uuid::parse_str(rest)
                .map(Self::Run)
                .map_err(|_| "run address is not a UUID".to_string()),
            "mcp" => principal_name(rest, "mcp").map(Self::Mcp),
            "email" => email_address(rest).map(Self::Email),
            other => Err(format!(
                "unknown address scheme `{other}` (instance, agent, run, mcp, email)"
            )),
        }
    }

    pub(crate) fn scheme(&self) -> &'static str {
        match self {
            Self::Instance(_) => "instance",
            Self::Run(_) => "run",
            Self::Mcp(_) => "mcp",
            Self::Email(_) => "email",
        }
    }
}

fn principal_name(raw: &str, scheme: &str) -> Result<String, String> {
    if raw.is_empty() {
        return Err(format!("{scheme} address has no name"));
    }
    if raw.chars().count() > MAX_PRINCIPAL_CHARS {
        return Err(format!(
            "{scheme} address exceeds {MAX_PRINCIPAL_CHARS} chars"
        ));
    }
    if raw.chars().any(char::is_control) {
        return Err(format!("{scheme} address contains control characters"));
    }
    Ok(raw.to_string())
}

/// A single mailbox, lowercased. Anything that could split or extend a mail
/// header (separators, angle brackets, whitespace, control characters) is
/// refused rather than cleaned, because the address is the approval subject.
pub(crate) fn email_address(raw: &str) -> Result<String, String> {
    let address = raw.trim().to_ascii_lowercase();
    if address.is_empty() || address.chars().count() > MAX_EMAIL_CHARS {
        return Err("email address is empty or too long".to_string());
    }
    if address
        .chars()
        .any(|c| c.is_whitespace() || c.is_control() || matches!(c, ',' | ';' | '<' | '>' | '"'))
    {
        return Err("email address must be one bare mailbox".to_string());
    }
    let Some((local, domain)) = address.split_once('@') else {
        return Err("email address has no @".to_string());
    };
    if local.is_empty()
        || domain.contains('@')
        || !domain.contains('.')
        || domain.starts_with('.')
        || domain.ends_with('.')
    {
        return Err("email address is not a mailbox".to_string());
    }
    Ok(address)
}

/// An email subject is one header line.
pub(crate) fn email_subject(raw: &str) -> Result<String, String> {
    let subject = raw.trim();
    if subject.is_empty() {
        return Err("email send requires a subject".to_string());
    }
    if subject.chars().count() > 500 {
        return Err("email subject exceeds 500 chars".to_string());
    }
    if subject.chars().any(char::is_control) {
        return Err("email subject must be a single line".to_string());
    }
    Ok(subject.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_scheme_parses_to_its_transport() {
        assert_eq!(
            InstanceAddress::parse("instance:specter"),
            Ok(InstanceAddress::Instance("specter".into()))
        );
        assert_eq!(
            InstanceAddress::parse("agent: researcher "),
            Ok(InstanceAddress::Instance("researcher".into()))
        );
        let run = Uuid::new_v4();
        assert_eq!(
            InstanceAddress::parse(&format!("run:{run}")),
            Ok(InstanceAddress::Run(run))
        );
        assert_eq!(
            InstanceAddress::parse("mcp:agent-app-adam"),
            Ok(InstanceAddress::Mcp("agent-app-adam".into()))
        );
        assert_eq!(
            InstanceAddress::parse("email:Adam@Example.com"),
            Ok(InstanceAddress::Email("adam@example.com".into()))
        );
    }

    #[test]
    fn a_bare_or_unknown_address_is_refused() {
        assert!(InstanceAddress::parse("specter").is_err(), "bare name");
        assert!(
            InstanceAddress::parse("slack:#ops").is_err(),
            "unknown scheme"
        );
        assert!(InstanceAddress::parse("instance:").is_err(), "empty name");
        assert!(
            InstanceAddress::parse("run:not-a-uuid").is_err(),
            "bad run id"
        );
    }

    #[test]
    fn email_addresses_that_could_inject_headers_are_refused() {
        for bad in [
            "a@b.com, c@d.com",
            "a@b.com\r\nBcc: x@y.com",
            "Adam <a@b.com>",
            "a b@c.com",
            "no-at-sign.com",
            "a@nodot",
            "a@@b.com",
            "@b.com",
        ] {
            assert!(email_address(bad).is_err(), "accepted {bad:?}");
        }
        assert!(email_subject("Hello\r\nBcc: x@y.com").is_err());
        assert!(email_subject("   ").is_err());
        assert_eq!(
            email_subject(" Weekly digest ").as_deref(),
            Ok("Weekly digest")
        );
    }
}
