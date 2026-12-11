//! Optional synchronous HTTP through an injected transport or the host's curl.

use crate::{Error, Result};
use serde_json::Value;
use std::fmt;
use std::io::Write;
use std::net::IpAddr;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::Duration;

/// A provider request. Debug output deliberately omits URL, headers and payload.
pub struct Request {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Body,
}

impl fmt::Debug for Request {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Request")
            .field("method", &self.method)
            .field("url", &"<redacted>")
            .field("headers", &"<redacted>")
            .field("body", &self.body)
            .finish()
    }
}

/// Request data, including file-backed multipart audio uploads.
pub enum Body {
    Empty,
    Json(Value),
    Form(Vec<(String, String)>),
    Multipart {
        fields: Vec<(String, String)>,
        file_field: String,
        file_path: PathBuf,
    },
}

impl fmt::Debug for Body {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Empty => "Empty",
            Self::Json(_) => "Json(<redacted>)",
            Self::Form(_) => "Form(<redacted>)",
            Self::Multipart { .. } => "Multipart(<redacted>)",
        })
    }
}

/// Raw provider response. Callers control which validated fields enter history.
pub struct Response {
    pub status: u16,
    pub body: Vec<u8>,
}

impl fmt::Debug for Response {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Response")
            .field("status", &self.status)
            .field("body_bytes", &self.body.len())
            .finish()
    }
}

/// The host can supply its existing HTTP client instead of spawning curl.
pub trait Transport {
    fn send(&self, request: Request) -> Result<Response>;
}

/// Host-installed curl, with credentials delivered over stdin rather than argv.
#[derive(Debug, Clone)]
pub struct CurlTransport {
    executable: PathBuf,
    timeout: Option<Duration>,
}

impl Default for CurlTransport {
    fn default() -> Self {
        Self::new("curl")
    }
}

impl CurlTransport {
    /// Select the executable explicitly; this does not start a process.
    pub fn new(executable: impl Into<PathBuf>) -> Self {
        Self {
            executable: executable.into(),
            timeout: None,
        }
    }

    /// Set an optional caller-owned network deadline.
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = Some(timeout);
        self
    }
}

impl Transport for CurlTransport {
    fn send(&self, request: Request) -> Result<Response> {
        validate_endpoint(&request.url)?;
        if request.method.is_empty() || !request.method.bytes().all(|b| b.is_ascii_uppercase()) {
            return Err(Error::invalid(
                "HTTP method must contain uppercase ASCII letters",
            ));
        }
        let mut config = String::new();
        option(&mut config, "url", &request.url)?;
        option(&mut config, "request", &request.method)?;
        option(&mut config, "proto", "=https,http")?;
        config.push_str("globoff\n");
        if let Some(timeout) = self.timeout {
            option(&mut config, "max-time", &timeout.as_secs_f64().to_string())?;
        }
        for (name, value) in &request.headers {
            if name.is_empty()
                || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                || value.bytes().any(|b| b < 32 || b == 127)
            {
                return Err(Error::invalid("invalid HTTP header"));
            }
            option(&mut config, "header", &format!("{name}: {value}"))?;
        }
        configure_body(&mut config, request.body)?;
        // --disable must be first: an ambient .curlrc must not enable redirects,
        // verbose authorization logging, or alter this adapter's request.
        let mut child = Command::new(&self.executable)
            .args([
                "--disable",
                "--silent",
                "--show-error",
                "--config",
                "-",
                "--write-out",
                "\n%{http_code}",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|_| Error::invalid("could not start the configured curl transport"))?;
        let written = child
            .stdin
            .take()
            .map(|mut input| input.write_all(config.as_bytes()))
            .transpose();
        // Always join the child, including when it closes stdin early.
        let output = child.wait_with_output()?;
        if !matches!(written, Ok(Some(()))) || !output.status.success() {
            return Err(Error::invalid("provider HTTP transport failed"));
        }
        let boundary = output
            .stdout
            .iter()
            .rposition(|b| *b == b'\n')
            .ok_or_else(|| Error::invalid("provider HTTP status is missing"))?;
        let status = std::str::from_utf8(&output.stdout[boundary + 1..])
            .ok()
            .and_then(|s| s.parse::<u16>().ok())
            .filter(|s| (100..600).contains(s))
            .ok_or_else(|| Error::invalid("provider HTTP status is invalid"))?;
        Ok(Response {
            status,
            body: output.stdout[..boundary].to_vec(),
        })
    }
}

fn configure_body(config: &mut String, body: Body) -> Result<()> {
    match body {
        Body::Empty => Ok(()),
        Body::Json(value) => {
            option(config, "header", "Content-Type: application/json")?;
            option(config, "data-binary", &serde_json::to_string(&value)?)
        }
        Body::Form(fields) => {
            option(
                config,
                "header",
                "Content-Type: application/x-www-form-urlencoded",
            )?;
            let encoded = fields
                .iter()
                .map(|(name, value)| format!("{}={}", percent_encode(name), percent_encode(value)))
                .collect::<Vec<_>>()
                .join("&");
            option(config, "data-binary", &encoded)
        }
        Body::Multipart {
            fields,
            file_field,
            file_path,
        } => {
            form_name(&file_field)?;
            let file = file_path.canonicalize()?;
            if !file.is_file() {
                return Err(Error::invalid("multipart input must be a file"));
            }
            let path = file
                .to_str()
                .ok_or_else(|| Error::invalid("multipart path must be UTF-8"))?;
            // curl's multipart grammar requires its own quoted filename before
            // the enclosing curl-config string is escaped.
            let path = path.replace('\\', "\\\\").replace('"', "\\\"");
            option(config, "form", &format!("{file_field}=@\"{path}\""))?;
            for (name, value) in fields {
                form_name(&name)?;
                option(config, "form-string", &format!("{name}={value}"))?;
            }
            Ok(())
        }
    }
}

fn form_name(name: &str) -> Result<()> {
    if name.is_empty()
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'[' | b']'))
    {
        return Err(Error::invalid("invalid multipart field name"));
    }
    Ok(())
}

fn option(config: &mut String, name: &str, value: &str) -> Result<()> {
    if value.contains('\0') {
        return Err(Error::invalid("HTTP configuration cannot contain NUL"));
    }
    config.push_str(name);
    config.push_str(" = \"");
    for character in value.chars() {
        match character {
            '\\' => config.push_str("\\\\"),
            '"' => config.push_str("\\\""),
            '\n' => config.push_str("\\n"),
            '\r' => config.push_str("\\r"),
            '\t' => config.push_str("\\t"),
            c => config.push(c),
        }
    }
    config.push_str("\"\n");
    Ok(())
}

/// Permit HTTPS providers and explicit HTTP loopback development/model servers.
pub fn validate_endpoint(url: &str) -> Result<()> {
    if url
        .bytes()
        .any(|b| b.is_ascii_control() || b.is_ascii_whitespace())
        || url.contains('#')
    {
        return Err(Error::invalid(
            "provider endpoint contains invalid URL characters",
        ));
    }
    let (scheme, rest) = url
        .split_once("://")
        .ok_or_else(|| Error::invalid("provider endpoint must be an absolute HTTP(S) URL"))?;
    let authority = rest.split(['/', '?']).next().unwrap_or_default();
    if authority.is_empty() || authority.contains('@') || authority.contains('\\') {
        return Err(Error::invalid(
            "provider endpoint must have a host and no URL credentials",
        ));
    }
    let host = if let Some(ipv6) = authority.strip_prefix('[') {
        let (host, suffix) = ipv6
            .split_once(']')
            .ok_or_else(|| Error::invalid("invalid IPv6 endpoint"))?;
        validate_port(suffix)?;
        host
    } else if let Some((host, port)) = authority.rsplit_once(':') {
        validate_port(&format!(":{port}"))?;
        host
    } else {
        authority
    };
    if host.is_empty() {
        return Err(Error::invalid("provider endpoint host is required"));
    }
    let loopback = host.eq_ignore_ascii_case("localhost")
        || host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback());
    if scheme != "https" && !(scheme == "http" && loopback) {
        return Err(Error::invalid(
            "provider endpoint must use HTTPS or HTTP loopback",
        ));
    }
    Ok(())
}

fn validate_port(suffix: &str) -> Result<()> {
    if suffix.is_empty() {
        return Ok(());
    }
    if suffix
        .strip_prefix(':')
        .and_then(|p| p.parse::<u16>().ok())
        .is_none_or(|p| p == 0)
    {
        return Err(Error::invalid("invalid provider endpoint port"));
    }
    Ok(())
}

/// Encode one URL query/form component without another networking dependency.
pub fn percent_encode(value: &str) -> String {
    let mut result = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            result.push(char::from(byte));
        } else {
            use std::fmt::Write;
            let _ = write!(result, "%{byte:02X}");
        }
    }
    result
}

/// Decode successful JSON without exposing provider response bodies in errors.
pub fn request_json(transport: &impl Transport, request: Request) -> Result<Value> {
    let response = transport.send(request)?;
    if !(200..300).contains(&response.status) {
        return Err(Error::invalid(format!(
            "provider request returned HTTP {}",
            response.status
        )));
    }
    serde_json::from_slice(&response.body)
        .map_err(|_| Error::invalid("provider returned invalid JSON"))
}
