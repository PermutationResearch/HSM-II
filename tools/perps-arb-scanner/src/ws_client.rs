//! Minimal WebSocket client with permessage-deflate (RFC 7692) receive support.
//!
//! The Nitro sequencer feed (`wss://feed.mainnet.chain.robinhood.com`) refuses
//! clients that do not offer compression ("Compression is required: offer
//! permessage-deflate"), and tungstenite 0.23 fails any frame with RSV1 set, so
//! the feed needs its own client. Repeated refused handshakes get the client IP
//! blocked for an hour, so callers must honour [`HandshakeRejected::retry_after`].
//!
//! Scope is deliberately small: client role only, it inflates compressed data
//! messages and sends only uncompressed control frames (pong, close).

use anyhow::{bail, ensure, Context, Result};
use base64::Engine as _;
use sha1::{Digest, Sha1};
use std::{
    collections::hash_map::RandomState,
    fmt,
    hash::{BuildHasher, Hasher},
    sync::{Arc, OnceLock},
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::TcpStream,
};
use tokio_rustls::{
    rustls::{pki_types::ServerName, ClientConfig, RootCertStore},
    TlsConnector,
};

const WS_GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
const MAX_HANDSHAKE_BYTES: usize = 16 * 1024;
/// Feed backlogs after a reconnect can batch many blocks into one message.
pub const MAX_MESSAGE_BYTES: usize = 64 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WsUrl {
    pub tls: bool,
    pub host: String,
    pub port: u16,
    pub path: String,
}

pub fn parse_url(url: &str) -> Result<WsUrl> {
    let (tls, rest) = if let Some(rest) = url.strip_prefix("wss://") {
        (true, rest)
    } else if let Some(rest) = url.strip_prefix("ws://") {
        (false, rest)
    } else {
        bail!("WebSocket URL must start with ws:// or wss://: {url}");
    };
    let (authority, path) = match rest.find('/') {
        Some(index) => (&rest[..index], &rest[index..]),
        None => (rest, "/"),
    };
    ensure!(!authority.is_empty(), "WebSocket URL has no host: {url}");
    // `[v6]:port`, `[v6]`, `host:port` or `host`.
    let port_sep = if authority.starts_with('[') {
        authority.find("]:").map(|index| index + 1)
    } else {
        authority.rfind(':')
    };
    let (host, port) = match port_sep {
        Some(index) => (
            &authority[..index],
            authority[index + 1..]
                .parse()
                .with_context(|| format!("port in {url}"))?,
        ),
        None => (authority, if tls { 443 } else { 80 }),
    };
    Ok(WsUrl {
        tls,
        host: host.trim_matches(['[', ']']).to_owned(),
        port,
        path: path.to_owned(),
    })
}

/// A non-101 handshake answer. `retry_after` comes from the server's header.
#[derive(Debug)]
pub struct HandshakeRejected {
    pub status: u16,
    pub retry_after: Option<Duration>,
    pub body: String,
}

impl fmt::Display for HandshakeRejected {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "handshake rejected with HTTP {}: {}",
            self.status, self.body
        )
    }
}

impl std::error::Error for HandshakeRejected {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Incoming {
    Text(String),
    Binary(Vec<u8>),
    Ping(Vec<u8>),
    Pong,
    Close(Option<u16>),
}

trait Io: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Io for T {}

pub struct WsConn {
    io: Box<dyn Io>,
    buffer: Vec<u8>,
    assembler: Assembler,
    /// Negotiated extension line, for diagnostics.
    pub extensions: Option<String>,
}

fn random_u64() -> u64 {
    RandomState::new().build_hasher().finish()
}

fn tls_config() -> Arc<ClientConfig> {
    static CONFIG: OnceLock<Arc<ClientConfig>> = OnceLock::new();
    CONFIG
        .get_or_init(|| {
            let roots = RootCertStore {
                roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
            };
            let config = ClientConfig::builder_with_provider(Arc::new(
                tokio_rustls::rustls::crypto::ring::default_provider(),
            ))
            .with_safe_default_protocol_versions()
            .expect("ring supports the default TLS versions")
            .with_root_certificates(roots)
            .with_no_client_auth();
            Arc::new(config)
        })
        .clone()
}

/// Opens the connection and performs the upgrade handshake, offering permessage-deflate.
pub async fn connect(url: &str, extra_headers: &[(&str, String)]) -> Result<WsConn> {
    let parsed = parse_url(url)?;
    let tcp = TcpStream::connect((parsed.host.as_str(), parsed.port))
        .await
        .with_context(|| format!("TCP connect to {}:{}", parsed.host, parsed.port))?;
    tcp.set_nodelay(true)?;
    let io: Box<dyn Io> = if parsed.tls {
        let name = ServerName::try_from(parsed.host.clone()).context("TLS server name")?;
        Box::new(
            TlsConnector::from(tls_config())
                .connect(name, tcp)
                .await
                .context("TLS handshake")?,
        )
    } else {
        Box::new(tcp)
    };
    handshake(io, &parsed, extra_headers).await
}

async fn handshake(
    mut io: Box<dyn Io>,
    url: &WsUrl,
    extra_headers: &[(&str, String)],
) -> Result<WsConn> {
    let mut key_bytes = [0_u8; 16];
    key_bytes[..8].copy_from_slice(&random_u64().to_le_bytes());
    key_bytes[8..].copy_from_slice(&random_u64().to_le_bytes());
    let key = base64::engine::general_purpose::STANDARD.encode(key_bytes);
    let default_port = if url.tls { 443 } else { 80 };
    let host = if url.port == default_port {
        url.host.clone()
    } else {
        format!("{}:{}", url.host, url.port)
    };
    let mut request = format!(
        "GET {} HTTP/1.1\r\nHost: {host}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
         Sec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\
         Sec-WebSocket-Extensions: permessage-deflate\r\n\
         User-Agent: perps-arb-scanner/0.1 (read-only)\r\n",
        url.path
    );
    for (name, value) in extra_headers {
        request.push_str(&format!("{name}: {value}\r\n"));
    }
    request.push_str("\r\n");
    io.write_all(request.as_bytes()).await?;
    io.flush().await?;

    let mut buffer = Vec::with_capacity(4096);
    let header_end = loop {
        if let Some(end) = find_header_end(&buffer) {
            break end;
        }
        ensure!(
            buffer.len() < MAX_HANDSHAKE_BYTES,
            "handshake response headers exceed {MAX_HANDSHAKE_BYTES} bytes"
        );
        let mut chunk = [0_u8; 4096];
        let read = io.read(&mut chunk).await?;
        ensure!(read > 0, "connection closed during the handshake");
        buffer.extend_from_slice(&chunk[..read]);
    };
    let head = String::from_utf8_lossy(&buffer[..header_end]).into_owned();
    let response = parse_response_head(&head)?;
    let mut rest = buffer[header_end + 4..].to_vec();
    if response.status != 101 {
        // Best effort: read a little more of the body for the error message.
        if rest.len() < 512 {
            let mut chunk = [0_u8; 1024];
            if let Ok(Ok(read)) =
                tokio::time::timeout(Duration::from_millis(500), io.read(&mut chunk)).await
            {
                rest.extend_from_slice(&chunk[..read]);
            }
        }
        let body = String::from_utf8_lossy(&rest[..rest.len().min(512)])
            .trim()
            .to_owned();
        return Err(HandshakeRejected {
            status: response.status,
            retry_after: response
                .header("retry-after")
                .and_then(|value| value.trim().parse::<u64>().ok())
                .map(Duration::from_secs),
            body,
        }
        .into());
    }
    let expected = accept_key(&key);
    ensure!(
        response.header("sec-websocket-accept") == Some(expected.as_str()),
        "Sec-WebSocket-Accept mismatch"
    );
    let extensions = response
        .header("sec-websocket-extensions")
        .map(str::to_owned);
    let assembler = Assembler::new(extensions.as_deref())?;
    Ok(WsConn {
        io,
        buffer: rest,
        assembler,
        extensions,
    })
}

fn find_header_end(buffer: &[u8]) -> Option<usize> {
    buffer.windows(4).position(|window| window == b"\r\n\r\n")
}

struct ResponseHead {
    status: u16,
    headers: Vec<(String, String)>,
}

impl ResponseHead {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

fn parse_response_head(head: &str) -> Result<ResponseHead> {
    let mut lines = head.split("\r\n");
    let status_line = lines.next().context("empty handshake response")?;
    let status = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse().ok())
        .with_context(|| format!("bad status line: {status_line}"))?;
    let headers = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(key, value)| (key.trim().to_owned(), value.trim().to_owned()))
        .collect();
    Ok(ResponseHead { status, headers })
}

pub fn accept_key(key: &str) -> String {
    let digest = Sha1::digest(format!("{key}{WS_GUID}").as_bytes());
    base64::engine::general_purpose::STANDARD.encode(digest)
}

impl WsConn {
    /// Next complete message. Control frames are returned as they arrive.
    /// Next complete message already in the buffer, if any.
    fn next_buffered(&mut self) -> Result<Option<Incoming>> {
        while let Some((frame, used)) = parse_frame(&self.buffer, MAX_MESSAGE_BYTES)? {
            self.buffer.drain(..used);
            let message = self.assembler.push(frame)?;
            if message.is_some() {
                return Ok(message);
            }
        }
        Ok(None)
    }

    pub async fn recv(&mut self) -> Result<Incoming> {
        loop {
            if let Some(message) = self.next_buffered()? {
                return Ok(message);
            }
            let mut chunk = vec![0_u8; 64 * 1024];
            let read = self.io.read(&mut chunk).await?;
            ensure!(read > 0, "WebSocket stream ended");
            self.buffer.extend_from_slice(&chunk[..read]);
        }
    }

    pub async fn send_pong(&mut self, payload: &[u8]) -> Result<()> {
        self.send_control(0xA, payload).await
    }

    pub async fn close(&mut self) -> Result<()> {
        self.send_control(0x8, &1000_u16.to_be_bytes()).await
    }

    async fn send_control(&mut self, opcode: u8, payload: &[u8]) -> Result<()> {
        let frame = encode_client_frame(opcode, payload, random_u64() as u32);
        self.io.write_all(&frame).await?;
        self.io.flush().await?;
        Ok(())
    }
}

/// Client frames must be masked (RFC 6455 §5.3). Payloads here are small control frames.
pub fn encode_client_frame(opcode: u8, payload: &[u8], mask: u32) -> Vec<u8> {
    let mask = mask.to_be_bytes();
    let mut out = Vec::with_capacity(payload.len() + 14);
    out.push(0x80 | (opcode & 0x0F));
    match payload.len() {
        len if len < 126 => out.push(0x80 | len as u8),
        len if len <= u16::MAX as usize => {
            out.push(0x80 | 126);
            out.extend_from_slice(&(len as u16).to_be_bytes());
        }
        len => {
            out.push(0x80 | 127);
            out.extend_from_slice(&(len as u64).to_be_bytes());
        }
    }
    out.extend_from_slice(&mask);
    out.extend(
        payload
            .iter()
            .enumerate()
            .map(|(i, byte)| byte ^ mask[i % 4]),
    );
    out
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub fin: bool,
    pub rsv1: bool,
    pub opcode: u8,
    pub payload: Vec<u8>,
}

/// Parses one frame from the front of `buffer`; `None` when more bytes are needed.
pub fn parse_frame(buffer: &[u8], max_payload: usize) -> Result<Option<(Frame, usize)>> {
    if buffer.len() < 2 {
        return Ok(None);
    }
    let fin = buffer[0] & 0x80 != 0;
    let rsv1 = buffer[0] & 0x40 != 0;
    ensure!(buffer[0] & 0x30 == 0, "RSV2/RSV3 set without an extension");
    let opcode = buffer[0] & 0x0F;
    let masked = buffer[1] & 0x80 != 0;
    let (len, mut offset) = match buffer[1] & 0x7F {
        126 => {
            if buffer.len() < 4 {
                return Ok(None);
            }
            (u64::from(u16::from_be_bytes([buffer[2], buffer[3]])), 4)
        }
        127 => {
            if buffer.len() < 10 {
                return Ok(None);
            }
            (u64::from_be_bytes(buffer[2..10].try_into()?), 10)
        }
        len => (u64::from(len), 2),
    };
    let len = usize::try_from(len).context("frame length overflows usize")?;
    ensure!(
        len <= max_payload,
        "frame of {len} bytes exceeds {max_payload}"
    );
    let mask = if masked {
        if buffer.len() < offset + 4 {
            return Ok(None);
        }
        let mask: [u8; 4] = buffer[offset..offset + 4].try_into()?;
        offset += 4;
        Some(mask)
    } else {
        None
    };
    if buffer.len() < offset + len {
        return Ok(None);
    }
    let mut payload = buffer[offset..offset + len].to_vec();
    if let Some(mask) = mask {
        payload
            .iter_mut()
            .enumerate()
            .for_each(|(i, byte)| *byte ^= mask[i % 4]);
    }
    Ok(Some((
        Frame {
            fin,
            rsv1,
            opcode,
            payload,
        },
        offset + len,
    )))
}

/// Reassembles fragmented messages and inflates compressed ones.
pub struct Assembler {
    /// `Some` when permessage-deflate was negotiated.
    inflater: Option<flate2::Decompress>,
    /// `server_no_context_takeover`: every message starts a fresh LZ77 window.
    reset_each_message: bool,
    partial: Option<(u8, bool, Vec<u8>)>,
}

impl Assembler {
    pub fn new(extensions: Option<&str>) -> Result<Self> {
        let deflate = extensions.is_some_and(|line| {
            line.split(',')
                .any(|ext| ext.trim().starts_with("permessage-deflate"))
        });
        let reset = extensions.is_some_and(|line| line.contains("server_no_context_takeover"));
        Ok(Self {
            inflater: deflate.then(|| flate2::Decompress::new(false)),
            reset_each_message: reset,
            partial: None,
        })
    }

    pub fn push(&mut self, frame: Frame) -> Result<Option<Incoming>> {
        match frame.opcode {
            0x8 => {
                let code = (frame.payload.len() >= 2)
                    .then(|| u16::from_be_bytes([frame.payload[0], frame.payload[1]]));
                return Ok(Some(Incoming::Close(code)));
            }
            0x9 => return Ok(Some(Incoming::Ping(frame.payload))),
            0xA => return Ok(Some(Incoming::Pong)),
            0x0 => {
                let (_, _, data) = self
                    .partial
                    .as_mut()
                    .context("continuation frame without a message")?;
                ensure!(
                    data.len() + frame.payload.len() <= MAX_MESSAGE_BYTES,
                    "fragmented message exceeds {MAX_MESSAGE_BYTES} bytes"
                );
                data.extend_from_slice(&frame.payload);
            }
            0x1 | 0x2 => {
                ensure!(
                    self.partial.is_none(),
                    "new message before the last one finished"
                );
                ensure!(
                    !frame.rsv1 || self.inflater.is_some(),
                    "compressed frame without negotiated permessage-deflate"
                );
                self.partial = Some((frame.opcode, frame.rsv1, frame.payload));
            }
            other => bail!("unsupported WebSocket opcode {other:#x}"),
        }
        if !frame.fin {
            return Ok(None);
        }
        let (opcode, compressed, data) = self.partial.take().expect("partial set above");
        let data = if compressed {
            let inflater = self
                .inflater
                .as_mut()
                .expect("checked when the message began");
            inflate(inflater, &data, self.reset_each_message)?
        } else {
            data
        };
        Ok(Some(if opcode == 0x1 {
            Incoming::Text(String::from_utf8(data).context("text message is not UTF-8")?)
        } else {
            Incoming::Binary(data)
        }))
    }
}

/// RFC 7692 §7.2.2: append 00 00 ff ff and inflate with a sync flush.
fn inflate(inflater: &mut flate2::Decompress, data: &[u8], reset: bool) -> Result<Vec<u8>> {
    if reset {
        inflater.reset(false);
    }
    let mut input = Vec::with_capacity(data.len() + 4);
    input.extend_from_slice(data);
    input.extend_from_slice(&[0, 0, 0xff, 0xff]);
    let mut out = Vec::with_capacity(data.len().saturating_mul(4).max(1024));
    let mut consumed = 0;
    loop {
        if out.capacity() - out.len() < 1024 {
            out.reserve(out.len().max(4096));
        }
        let before_in = inflater.total_in();
        let before_out = inflater.total_out();
        let status = inflater
            .decompress_vec(&input[consumed..], &mut out, flate2::FlushDecompress::Sync)
            .context("inflating permessage-deflate payload")?;
        consumed += (inflater.total_in() - before_in) as usize;
        ensure!(
            out.len() <= MAX_MESSAGE_BYTES,
            "inflated message exceeds {MAX_MESSAGE_BYTES} bytes"
        );
        let progressed = inflater.total_in() != before_in || inflater.total_out() != before_out;
        let output_full = out.len() == out.capacity();
        if status == flate2::Status::StreamEnd || (consumed >= input.len() && !output_full) {
            break;
        }
        ensure!(progressed || output_full, "inflate made no progress");
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{Compress, Compression, FlushCompress};

    fn server_frame(opcode: u8, fin: bool, rsv1: bool, payload: &[u8]) -> Vec<u8> {
        let mut out = vec![(u8::from(fin) << 7) | (u8::from(rsv1) << 6) | opcode];
        match payload.len() {
            len if len < 126 => out.push(len as u8),
            len if len <= u16::MAX as usize => {
                out.push(126);
                out.extend_from_slice(&(len as u16).to_be_bytes());
            }
            len => {
                out.push(127);
                out.extend_from_slice(&(len as u64).to_be_bytes());
            }
        }
        out.extend_from_slice(payload);
        out
    }

    /// What a permessage-deflate server sends: raw deflate, sync flush, trailing 00 00 ff ff removed.
    fn deflate_message(compressor: &mut Compress, data: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(data.len() + 64);
        compressor
            .compress_vec(data, &mut out, FlushCompress::Sync)
            .unwrap();
        assert!(out.ends_with(&[0, 0, 0xff, 0xff]));
        out.truncate(out.len() - 4);
        out
    }

    #[test]
    fn parses_ws_urls_with_default_and_explicit_ports() {
        assert_eq!(
            parse_url("wss://feed.mainnet.chain.robinhood.com").unwrap(),
            WsUrl {
                tls: true,
                host: "feed.mainnet.chain.robinhood.com".to_owned(),
                port: 443,
                path: "/".to_owned()
            }
        );
        let local = parse_url("ws://127.0.0.1:9642/feed").unwrap();
        assert_eq!(
            (local.tls, local.port, local.path.as_str()),
            (false, 9642, "/feed")
        );
        assert!(parse_url("https://example.com").is_err());
    }

    #[test]
    fn accept_key_matches_rfc6455_example() {
        assert_eq!(
            accept_key("dGhlIHNhbXBsZSBub25jZQ=="),
            "s3pPLMBiTxaQ9kYGzzhZRbK+xOo="
        );
    }

    #[test]
    fn inflates_compressed_messages_with_and_without_context_takeover() {
        let feed = include_str!("../tests/fixtures/rh_ingest/feed_frame_a.json").trim();
        for (extensions, reset) in [
            (
                "permessage-deflate; server_no_context_takeover; client_no_context_takeover",
                true,
            ),
            ("permessage-deflate", false),
        ] {
            let mut assembler = Assembler::new(Some(extensions)).unwrap();
            let mut compressor = Compress::new(Compression::default(), false);
            for _ in 0..3 {
                if reset {
                    compressor.reset();
                }
                let compressed = deflate_message(&mut compressor, feed.as_bytes());
                let wire = server_frame(0x1, true, true, &compressed);
                let (frame, used) = parse_frame(&wire, MAX_MESSAGE_BYTES).unwrap().unwrap();
                assert_eq!(used, wire.len());
                assert_eq!(
                    assembler.push(frame).unwrap(),
                    Some(Incoming::Text(feed.to_owned())),
                    "{extensions}"
                );
            }
        }
    }

    #[test]
    fn reassembles_fragmented_compressed_messages_and_passes_control_frames() {
        let text = include_str!("../tests/fixtures/rh_ingest/feed_frame_b.json").trim();
        let mut compressor = Compress::new(Compression::default(), false);
        let compressed = deflate_message(&mut compressor, text.as_bytes());
        let (head, tail) = compressed.split_at(compressed.len() / 2);
        let mut wire = server_frame(0x1, false, true, head);
        wire.extend(server_frame(0x9, true, false, b"hb"));
        wire.extend(server_frame(0x0, true, false, tail));
        let mut assembler = Assembler::new(Some("permessage-deflate")).unwrap();
        let mut offset = 0;
        let mut messages = Vec::new();
        while let Some((frame, used)) = parse_frame(&wire[offset..], MAX_MESSAGE_BYTES).unwrap() {
            offset += used;
            messages.extend(assembler.push(frame).unwrap());
        }
        assert_eq!(
            messages,
            [
                Incoming::Ping(b"hb".to_vec()),
                Incoming::Text(text.to_owned())
            ]
        );
    }

    #[test]
    fn partial_frames_wait_for_more_bytes_and_compressed_frames_need_negotiation() {
        let wire = server_frame(0x1, true, false, &[b'x'; 300]);
        assert_eq!(parse_frame(&wire[..3], MAX_MESSAGE_BYTES).unwrap(), None);
        assert_eq!(parse_frame(&wire[..100], MAX_MESSAGE_BYTES).unwrap(), None);
        assert!(
            parse_frame(&wire, 10).is_err(),
            "oversized frame is refused"
        );
        let (frame, _) = parse_frame(&server_frame(0x1, true, true, b"zz"), 100)
            .unwrap()
            .unwrap();
        assert!(Assembler::new(None).unwrap().push(frame).is_err());
    }

    #[test]
    fn client_frames_are_masked_round_trip() {
        let wire = encode_client_frame(0xA, b"pong", 0xDEADBEEF);
        let (frame, used) = parse_frame(&wire, 100).unwrap().unwrap();
        assert_eq!(used, wire.len());
        assert_eq!(
            (frame.opcode, frame.payload.as_slice()),
            (0xA, &b"pong"[..])
        );
        assert_ne!(&wire[6..], b"pong", "payload is masked on the wire");
    }

    #[test]
    fn rejected_handshake_reports_status_and_retry_after() {
        let head = parse_response_head(
            "HTTP/1.1 403 Forbidden\r\nRetry-After: 3594\r\nContent-Type: application/json",
        )
        .unwrap();
        assert_eq!(head.status, 403);
        assert_eq!(head.header("retry-after"), Some("3594"));
    }
}
