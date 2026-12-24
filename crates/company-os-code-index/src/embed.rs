//! Vectors from a model running on this machine.

use anyhow::{anyhow, bail, ensure, Context, Result};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

/// Qwen3 embeddings stay usable when cut to a prefix.
const DIMENSIONS: usize = 512;

pub trait Embedder {
    /// Identifies vectors that may be compared with one another.
    fn space(&self) -> String;
    fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>>;
    /// Wording the model expects around a search query.
    fn query_text(&self, query: &str) -> String {
        query.to_owned()
    }
}

/// Ollama on loopback. There is no option for a remote host: source text must
/// not leave the machine.
pub struct Ollama {
    pub port: u16,
    pub model: String,
}

impl Default for Ollama {
    fn default() -> Self {
        Ollama {
            port: 11434,
            model: "qwen3-embedding:0.6b".into(),
        }
    }
}

impl Embedder for Ollama {
    fn space(&self) -> String {
        format!("ollama:{}:{DIMENSIONS}:i8", self.model)
    }

    fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>> {
        let body = json!({"model": self.model, "input": texts, "keep_alive": "10m"}).to_string();
        let address = SocketAddr::from(([127, 0, 0, 1], self.port));
        let mut stream = TcpStream::connect_timeout(&address, Duration::from_secs(2))
            .with_context(|| format!("Ollama is not reachable on {address}"))?;
        stream.set_read_timeout(Some(Duration::from_secs(180)))?;
        stream.set_write_timeout(Some(Duration::from_secs(30)))?;
        // HTTP/1.0 keeps the reply unchunked and closes the connection.
        write!(
            stream,
            "POST /api/embed HTTP/1.0\r\nHost: {address}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )?;
        let mut reply = Vec::new();
        stream
            .read_to_end(&mut reply)
            .context("read Ollama reply")?;
        let split = reply
            .windows(4)
            .position(|window| window == b"\r\n\r\n")
            .ok_or_else(|| anyhow!("malformed reply from Ollama"))?;
        let status = String::from_utf8_lossy(&reply[..split]);
        let status = status.lines().next().unwrap_or("");
        let value: Value = serde_json::from_slice(&reply[split + 4..])
            .with_context(|| format!("Ollama replied {status:?} without JSON"))?;
        if status.split(' ').nth(1) != Some("200") {
            bail!("Ollama replied {status:?}: {}", value["error"]);
        }
        let vectors: Vec<Vec<f32>> =
            serde_json::from_value(value["embeddings"].clone()).context("Ollama embeddings")?;
        ensure!(
            vectors.len() == texts.len(),
            "Ollama returned {} vectors for {} texts",
            vectors.len(),
            texts.len()
        );
        Ok(vectors)
    }

    fn query_text(&self, query: &str) -> String {
        format!("Instruct: Given a search query about a codebase, retrieve the code that answers it\nQuery:{query}")
    }
}

/// Cuts to the stored width, scales to unit length, and packs into bytes, so a
/// dot product of two packed vectors ranks by cosine.
pub fn pack(vector: &[f32]) -> Result<Vec<i8>> {
    let cut = &vector[..vector.len().min(DIMENSIONS)];
    let norm = cut.iter().map(|value| value * value).sum::<f32>().sqrt();
    ensure!(norm.is_finite() && norm > 0.0, "embedding has no direction");
    // Components of a wide unit vector are small; scale by the largest so the
    // byte range is used, and divide by each length when comparing.
    let peak = cut.iter().fold(0f32, |peak, value| peak.max(value.abs()));
    Ok(cut
        .iter()
        .map(|value| (value / peak * 127.0).round() as i8)
        .collect())
}

/// Cosine similarity of two packed vectors; the second is raw bytes.
pub fn cosine(a: &[i8], b: &[u8]) -> f32 {
    if a.len() != b.len() {
        return f32::MIN;
    }
    let (mut dot, mut aa, mut bb) = (0i32, 0i32, 0i32);
    for (&x, &y) in a.iter().zip(b) {
        let (x, y) = (i32::from(x), i32::from(y as i8));
        dot += x * y;
        aa += x * x;
        bb += y * y;
    }
    dot as f32 / ((aa as f32).sqrt() * (bb as f32).sqrt())
}
