//! A deliberately small HTTP/1.1 subset shared by the exec server and client.
//!
//! One request per connection (`Connection: close`), bodies framed only by
//! `Content-Length`, and hard limits on header and body size. Chunked
//! transfer encoding is refused rather than half-supported. A production
//! sandbox endpoint sits behind TLS and a hardened server; this subset keeps
//! the prototype synchronous and dependency-free on loopback.

use anyhow::{anyhow, bail, Context, Result};
use std::io::{BufRead, BufReader, Read, Write};

pub const MAX_HEADER_BYTES: usize = 16 * 1024;

#[derive(Debug)]
pub struct Request {
    pub method: String,
    pub path: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

#[derive(Debug)]
pub struct Response {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Request {
    pub fn header(&self, name: &str) -> Option<&str> {
        header(&self.headers, name)
    }
}

impl Response {
    pub fn json(status: u16, body: &impl serde::Serialize) -> Self {
        let body = serde_json::to_vec(body).unwrap_or_else(|_| b"{}".to_vec());
        Self {
            status,
            headers: vec![("content-type".into(), "application/json".into())],
            body,
        }
    }

    pub fn error(status: u16, message: &str) -> Self {
        Self::json(status, &serde_json::json!({ "error": message }))
    }
}

fn header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
}

/// Read the start line and headers. Returns the start line's three fields.
fn read_head<R: BufRead>(reader: &mut R) -> Result<(Vec<String>, Vec<(String, String)>)> {
    let mut consumed = 0usize;
    let mut start = String::new();
    consumed += reader.read_line(&mut start).context("read start line")?;
    if start.is_empty() {
        bail!("connection closed before a start line");
    }
    let fields: Vec<String> = start
        .trim_end_matches(['\r', '\n'])
        .splitn(3, ' ')
        .map(str::to_owned)
        .collect();
    if fields.len() != 3 {
        bail!("malformed start line");
    }
    let mut headers = Vec::new();
    loop {
        let mut line = String::new();
        let read = reader.read_line(&mut line).context("read header line")?;
        consumed += read;
        if consumed > MAX_HEADER_BYTES {
            bail!("headers exceed {MAX_HEADER_BYTES} bytes");
        }
        if read == 0 {
            bail!("connection closed inside headers");
        }
        let line = line.trim_end_matches(['\r', '\n']);
        if line.is_empty() {
            break;
        }
        let (name, value) = line
            .split_once(':')
            .ok_or_else(|| anyhow!("malformed header line"))?;
        headers.push((name.trim().to_ascii_lowercase(), value.trim().to_owned()));
    }
    if header(&headers, "transfer-encoding").is_some() {
        bail!("transfer-encoding is not supported; send content-length");
    }
    Ok((fields, headers))
}

fn read_body<R: Read>(
    reader: &mut R,
    headers: &[(String, String)],
    max_body: usize,
) -> Result<Vec<u8>> {
    let length = match header(headers, "content-length") {
        Some(value) => value
            .parse::<usize>()
            .map_err(|_| anyhow!("content-length is not a number"))?,
        None => 0,
    };
    if length > max_body {
        bail!("body of {length} bytes exceeds the {max_body}-byte limit");
    }
    let mut body = vec![0u8; length];
    reader.read_exact(&mut body).context("read body")?;
    Ok(body)
}

/// Read a request's start line and headers, leaving the body unread so the
/// server can authorize before buffering anything large.
pub fn read_request_head<R: BufRead>(reader: &mut R) -> Result<Request> {
    let (fields, headers) = read_head(reader)?;
    if fields[2] != "HTTP/1.1" {
        bail!("only HTTP/1.1 is supported");
    }
    Ok(Request {
        method: fields[0].clone(),
        path: fields[1].clone(),
        headers,
        body: Vec::new(),
    })
}

/// Read the body announced by `Content-Length`. `max_body` is checked before
/// any body byte is buffered.
pub fn read_request_body<R: Read>(
    reader: &mut R,
    request: &mut Request,
    max_body: usize,
) -> Result<()> {
    request.body = read_body(reader, &request.headers, max_body)?;
    Ok(())
}

pub fn write_response<S: Write>(mut stream: S, response: &Response) -> Result<()> {
    let mut head = format!(
        "HTTP/1.1 {} {}\r\ncontent-length: {}\r\nconnection: close\r\n",
        response.status,
        reason(response.status),
        response.body.len()
    );
    for (name, value) in &response.headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes())?;
    stream.write_all(&response.body)?;
    stream.flush()?;
    Ok(())
}

pub fn write_request<S: Write>(
    mut stream: S,
    method: &str,
    host: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: &[u8],
) -> Result<()> {
    let mut head = format!(
        "{method} {path} HTTP/1.1\r\nhost: {host}\r\ncontent-length: {}\r\nconnection: close\r\n",
        body.len()
    );
    for (name, value) in headers {
        if value.contains(['\r', '\n']) || name.contains(['\r', '\n', ':']) {
            bail!("header {name} contains a forbidden character");
        }
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes())?;
    stream.write_all(body)?;
    stream.flush()?;
    Ok(())
}

pub fn read_response<S: Read>(stream: S, max_body: usize) -> Result<Response> {
    let mut reader = BufReader::new(stream);
    let (fields, headers) = read_head(&mut reader)?;
    if fields[0] != "HTTP/1.1" {
        bail!("only HTTP/1.1 responses are supported");
    }
    let status = fields[1]
        .parse::<u16>()
        .map_err(|_| anyhow!("malformed status code"))?;
    let body = read_body(&mut reader, &headers, max_body)?;
    Ok(Response {
        status,
        headers,
        body,
    })
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        201 => "Created",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        409 => "Conflict",
        413 => "Payload Too Large",
        500 => "Internal Server Error",
        _ => "Status",
    }
}
