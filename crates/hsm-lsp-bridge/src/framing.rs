//! LSP base-protocol framing: `Content-Length: N\r\n\r\n` followed by N bytes
//! of JSON.

use serde_json::Value;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::LspBridgeError;

/// Largest message body accepted from a server.
pub const MAX_FRAME_BYTES: usize = 16 * 1024 * 1024;
/// Largest header block accepted before the blank line that ends it.
pub const MAX_HEADER_BYTES: usize = 8 * 1024;
const READ_CHUNK_BYTES: usize = 64 * 1024;
const HEADER_END: &[u8] = b"\r\n\r\n";

pub(crate) struct FrameReader {
    inner: Box<dyn AsyncRead + Send + Unpin>,
    buffered: Vec<u8>,
    chunk: Vec<u8>,
}

impl FrameReader {
    pub(crate) fn new(inner: Box<dyn AsyncRead + Send + Unpin>) -> Self {
        Self {
            inner,
            buffered: Vec::new(),
            chunk: vec![0; READ_CHUNK_BYTES],
        }
    }

    /// Reads the next complete message.
    ///
    /// Cancel-safe: bytes are moved into `buffered` only after a read
    /// completes, so dropping this future (a timeout) keeps a partial frame
    /// for the next call instead of losing the stream's alignment.
    pub(crate) async fn next_message(&mut self) -> Result<Value, LspBridgeError> {
        loop {
            if let Some(message) = self.take_buffered_message()? {
                return Ok(message);
            }
            let read = self.inner.read(&mut self.chunk).await.map_err(|err| {
                LspBridgeError::Transport(format!("reading server output: {err}"))
            })?;
            if read == 0 {
                return Err(LspBridgeError::Transport(
                    "language server closed its output".to_string(),
                ));
            }
            self.buffered.extend_from_slice(&self.chunk[..read]);
        }
    }

    fn take_buffered_message(&mut self) -> Result<Option<Value>, LspBridgeError> {
        let Some(header_len) = find(&self.buffered, HEADER_END) else {
            if self.buffered.len() > MAX_HEADER_BYTES {
                return Err(LspBridgeError::Protocol(format!(
                    "header block exceeds {MAX_HEADER_BYTES} bytes"
                )));
            }
            return Ok(None);
        };
        if header_len > MAX_HEADER_BYTES {
            return Err(LspBridgeError::Protocol(format!(
                "header block exceeds {MAX_HEADER_BYTES} bytes"
            )));
        }
        let content_length = parse_content_length(&self.buffered[..header_len])?;
        if content_length > MAX_FRAME_BYTES {
            return Err(LspBridgeError::Oversized {
                len: content_length,
                limit: MAX_FRAME_BYTES,
            });
        }
        let body_start = header_len + HEADER_END.len();
        let body_end = body_start + content_length;
        if self.buffered.len() < body_end {
            return Ok(None);
        }
        let parsed = serde_json::from_slice::<Value>(&self.buffered[body_start..body_end]);
        self.buffered.drain(..body_end);
        let message = parsed
            .map_err(|err| LspBridgeError::Protocol(format!("message body is not JSON: {err}")))?;
        if message.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
            return Err(LspBridgeError::Protocol(
                "message is not a JSON-RPC 2.0 object".to_string(),
            ));
        }
        Ok(Some(message))
    }
}

pub(crate) async fn write_message(
    writer: &mut (dyn AsyncWrite + Send + Unpin),
    message: &Value,
) -> std::io::Result<()> {
    let body = serde_json::to_vec(message)?;
    let mut frame = format!("Content-Length: {}\r\n\r\n", body.len()).into_bytes();
    frame.extend_from_slice(&body);
    writer.write_all(&frame).await?;
    writer.flush().await
}

fn parse_content_length(header: &[u8]) -> Result<usize, LspBridgeError> {
    let header = std::str::from_utf8(header)
        .map_err(|_| LspBridgeError::Protocol("header is not ASCII".to_string()))?;
    let mut content_length = None;
    for line in header.split("\r\n") {
        let Some((name, value)) = line.split_once(':') else {
            return Err(LspBridgeError::Protocol(format!(
                "malformed header line `{}`",
                clip(line)
            )));
        };
        if name.trim().eq_ignore_ascii_case("content-length") {
            let value = value.trim();
            let parsed = value.parse::<usize>().map_err(|_| {
                LspBridgeError::Protocol(format!("invalid Content-Length `{}`", clip(value)))
            })?;
            content_length = Some(parsed);
        }
    }
    content_length
        .ok_or_else(|| LspBridgeError::Protocol("header has no Content-Length".to_string()))
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

fn clip(text: &str) -> String {
    text.chars().take(80).collect()
}
