//! Optional synchronous HTTP adapter; the embedded library has no networking.

use belief_audit::{Error, HistoryItem, Ledger, Result, Scope};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};

pub(super) fn serve(
    database: PathBuf,
    company: &str,
    token_file: &Path,
    host: &str,
    port: u16,
) -> Result<()> {
    if company.trim().is_empty() {
        return Err(Error::invalid("--company-id is required"));
    }
    let token = service_token(token_file)?;
    drop(Ledger::open(&database)?);
    let listener = TcpListener::bind((host, port))?;
    let address = listener.local_addr()?;
    super::write_json(
        &json!({"listening":format!("http://{address}"),"company_id":company,"token_file":token_file}),
        "-",
    )?;
    for connection in listener.incoming() {
        let mut stream = connection?;
        let result = handle(&mut stream, &database, company, &token);
        if let Err(error) = result {
            // A disconnected client cannot stop this single-process adapter.
            let message = if error.status() >= 500 {
                "ledger unavailable".to_owned()
            } else {
                error.to_string()
            };
            let _ = respond(
                &mut stream,
                error.status(),
                &json!({"error":"belief_audit_refused","message":message}),
            );
        }
    }
    Ok(())
}

struct Request {
    method: String,
    target: String,
    headers: Vec<(String, String)>,
    prefix: Vec<u8>,
}

fn header_pair(header: &httparse::Header<'_>) -> Result<(String, String)> {
    let value = std::str::from_utf8(header.value)
        .map_err(|_| Error::invalid("HTTP headers must be UTF-8"))?;
    Ok((header.name.to_owned(), value.trim().to_owned()))
}

impl Request {
    fn read(stream: &mut TcpStream) -> Result<Self> {
        let mut input = Vec::new();
        let mut header_count = 16_usize;
        loop {
            let mut headers = vec![httparse::EMPTY_HEADER; header_count];
            let mut parsed = httparse::Request::new(&mut headers);
            match parsed.parse(&input) {
                Ok(httparse::Status::Complete(size)) => {
                    let method = parsed
                        .method
                        .ok_or_else(|| Error::invalid("HTTP method missing"))?
                        .to_owned();
                    let target = parsed
                        .path
                        .ok_or_else(|| Error::invalid("HTTP target missing"))?
                        .to_owned();
                    let headers = parsed
                        .headers
                        .iter()
                        .map(header_pair)
                        .collect::<Result<Vec<_>>>()?;
                    return Ok(Self {
                        method,
                        target,
                        headers,
                        prefix: input[size..].to_vec(),
                    });
                }
                Err(httparse::Error::TooManyHeaders) => {
                    header_count = header_count
                        .checked_mul(2)
                        .ok_or_else(|| Error::invalid("too many HTTP headers"))?;
                    continue;
                }
                Err(_) => return Err(Error::invalid("invalid HTTP request")),
                Ok(httparse::Status::Partial) => {}
            }
            let mut chunk = [0_u8; 4096];
            let count = stream.read(&mut chunk)?;
            if count == 0 {
                return Err(Error::invalid("request ended before its headers"));
            }
            input.extend_from_slice(&chunk[..count]);
        }
    }

    fn header(&self, name: &str) -> Result<Option<&str>> {
        let mut matches = self
            .headers
            .iter()
            .filter(|(key, _)| key.eq_ignore_ascii_case(name));
        let value = matches.next().map(|(_, value)| value.as_str());
        if matches.next().is_some() {
            return Err(Error::invalid(format!("{name} must occur once")));
        }
        Ok(value)
    }

    fn body(&self, stream: &mut TcpStream) -> Result<Vec<u8>> {
        if self.header("Transfer-Encoding")?.is_some() {
            return Err(Error::invalid(
                "Transfer-Encoding is unsupported; send Content-Length",
            ));
        }
        let raw = self
            .header("Content-Length")?
            .ok_or_else(|| Error::invalid("numeric Content-Length required"))?;
        if raw.is_empty() || !raw.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(Error::invalid("numeric Content-Length required"));
        }
        let length = raw
            .parse::<usize>()
            .map_err(|_| Error::invalid("invalid Content-Length"))?;
        let mut body = self.prefix[..self.prefix.len().min(length)].to_vec();
        let mut remaining = stream.take((length - body.len()) as u64);
        remaining.read_to_end(&mut body)?;
        if body.len() != length {
            return Err(Error::invalid("request body ended before Content-Length"));
        }
        Ok(body)
    }
}

fn handle(stream: &mut TcpStream, database: &Path, company: &str, token: &str) -> Result<()> {
    let request = Request::read(stream)?;
    if request.method == "GET" && request.target == "/health" {
        return respond(stream, 200, &json!({"status":"ok"}));
    }
    let (path, query) = request
        .target
        .split_once('?')
        .unwrap_or((&request.target, ""));
    let Some((encoded_company, endpoint)) = path
        .strip_prefix("/api/company/companies/")
        .and_then(|rest| rest.split_once('/'))
    else {
        return respond(stream, 404, &json!({"error":"route_not_found"}));
    };
    let importing = match (request.method.as_str(), endpoint) {
        ("GET", "belief-audit") => false,
        ("POST", "belief-audit/import") => true,
        _ => return respond(stream, 404, &json!({"error":"route_not_found"})),
    };
    let expected = format!("Bearer {token}");
    if !same_secret(
        request
            .header("Authorization")?
            .unwrap_or_default()
            .as_bytes(),
        expected.as_bytes(),
    ) {
        return respond(stream, 401, &json!({"error":"service_bearer_required"}));
    }
    if decode(encoded_company, false)? != company {
        return respond(stream, 403, &json!({"error":"company_scope_mismatch"}));
    }
    if importing {
        if !query.is_empty() {
            return Err(Error::invalid("import does not accept query parameters"));
        }
        let mut value: Value = serde_json::from_slice(&request.body(stream)?)?;
        let object = value
            .as_object_mut()
            .ok_or_else(|| Error::invalid("import requires a JSON object"))?;
        let fields = ["workflow_id", "workflow_version", "customer_id", "items"];
        if object.len() != fields.len() || !fields.iter().all(|key| object.contains_key(*key)) {
            return Err(Error::invalid(
                "import requires workflow_id, workflow_version, customer_id and items",
            ));
        }
        object.insert("company_id".into(), json!(company));
        let (scope, items) = super::import_parts(value)?;
        let items: Vec<HistoryItem> = serde_json::from_value(items)?;
        let receipts = Ledger::open(database)?.import_history(&scope, &items)?;
        respond(
            stream,
            200,
            &json!({"receipts":receipts,"authority":"operator_attested"}),
        )
    } else {
        let fields = query_fields(query)?;
        let expected = ["workflow_id", "workflow_version", "customer_id", "as_of"];
        if fields.len() != expected.len() || !expected.iter().all(|key| fields.contains_key(*key)) {
            return Err(Error::invalid(
                "read requires workflow_id, workflow_version, customer_id and as_of once each",
            ));
        }
        let scope = Scope {
            company_id: company.to_owned(),
            workflow_id: fields["workflow_id"].clone(),
            workflow_version: fields["workflow_version"].clone(),
            customer_id: fields["customer_id"].clone(),
        };
        let value = Ledger::open(database)?.read(&scope, &fields["as_of"])?;
        respond(stream, 200, &value)
    }
}

fn respond(stream: &mut TcpStream, status: u16, value: &Value) -> Result<()> {
    let body = serde_json::to_vec(value)?;
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        409 => "Conflict",
        _ => "Internal Server Error",
    };
    write!(stream, "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n", body.len())?;
    stream.write_all(&body)?;
    stream.flush()?;
    Ok(())
}

fn same_secret(left: &[u8], right: &[u8]) -> bool {
    left.len() == right.len()
        && left
            .iter()
            .zip(right)
            .fold(0, |difference, (a, b)| difference | (a ^ b))
            == 0
}

fn decode(value: &str, plus_is_space: bool) -> Result<String> {
    let mut decoded = Vec::with_capacity(value.len());
    let mut bytes = value.bytes();
    while let Some(byte) = bytes.next() {
        match byte {
            b'%' => {
                let a = bytes.next().and_then(|x| char::from(x).to_digit(16));
                let b = bytes.next().and_then(|x| char::from(x).to_digit(16));
                let (a, b) = a
                    .zip(b)
                    .ok_or_else(|| Error::invalid("invalid percent-encoded URL"))?;
                decoded.push(((a << 4) | b) as u8);
            }
            b'+' if plus_is_space => decoded.push(b' '),
            _ => decoded.push(byte),
        }
    }
    String::from_utf8(decoded).map_err(|_| Error::invalid("URL fields must be UTF-8"))
}

fn query_fields(query: &str) -> Result<BTreeMap<String, String>> {
    let mut fields = BTreeMap::new();
    if query.is_empty() {
        return Ok(fields);
    }
    for pair in query.split('&') {
        let (key, value) = pair
            .split_once('=')
            .ok_or_else(|| Error::invalid("query fields require '='"))?;
        let key = decode(key, true)?;
        if fields.insert(key, decode(value, true)?).is_some() {
            return Err(Error::invalid("query field repeated"));
        }
    }
    Ok(fields)
}

fn service_token(path: &Path) -> Result<String> {
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        fs::create_dir_all(parent)?;
    }
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let token = match options.open(path) {
        Ok(mut file) => {
            let token = random_token()?;
            writeln!(file, "{token}")?;
            file.sync_all()?;
            token
        }
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            fs::read_to_string(path)?.trim().to_owned()
        }
        Err(error) => return Err(error.into()),
    };
    if token.is_empty() || !token.is_ascii() || token.bytes().any(|byte| byte.is_ascii_whitespace())
    {
        return Err(Error::invalid(
            "service token must contain one nonempty ASCII bearer token",
        ));
    }
    Ok(token)
}

#[cfg(unix)]
fn random_token() -> Result<String> {
    let mut bytes = [0_u8; 32];
    fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    let mut token = String::with_capacity(64);
    use std::fmt::Write;
    for byte in bytes {
        write!(&mut token, "{byte:02x}").map_err(|_| Error::invalid("token encoding failed"))?;
    }
    Ok(token)
}

#[cfg(not(unix))]
fn random_token() -> Result<String> {
    Err(Error::invalid(
        "create --token-file with an ASCII bearer token before serving on this platform",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opaque_ids_and_rfc3339_queries_decode_without_path_splitting() {
        assert_eq!(
            decode("founder%20%2Fnorth%3Fx%231%2520", false).unwrap(),
            "founder /north?x#1%20"
        );
        assert_eq!(
            query_fields("as_of=2026-11-16T01%3A00%3A00%2B01%3A00").unwrap()["as_of"],
            "2026-11-16T01:00:00+01:00"
        );
        assert!(query_fields("as_of=one&as_of=two").is_err());
        assert!(decode("%XX", false).is_err());
    }

    #[test]
    fn bearer_comparison_requires_exact_service_credential() {
        assert!(same_secret(b"Bearer service", b"Bearer service"));
        assert!(!same_secret(b"Bearer company", b"Bearer service"));
        assert!(!same_secret(b"Bearer service-extra", b"Bearer service"));
    }
}
