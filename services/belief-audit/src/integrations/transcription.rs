//! Explicit local Whisper or compatible API transcription; no bundled model.

use super::transport::{request_json, validate_endpoint, Body, CurlTransport, Request, Transport};
use crate::{Error, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::fmt;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

/// A source segment, optionally attributed by a diarization-capable model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranscriptSegment {
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speaker: Option<String>,
}

/// Transcript text with its model, timing and immutable original-audio digest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Transcript {
    pub text: String,
    pub segments: Vec<TranscriptSegment>,
    pub engine: String,
    pub model: String,
    pub audio_digest: String,
}

/// Synchronous transcription; callers explicitly choose local or remote data use.
pub trait Transcriber {
    fn transcribe(&self, audio: &Path) -> Result<Transcript>;
}

/// An explicitly configured compatible `/audio/transcriptions` endpoint.
pub struct ApiTranscriber {
    pub endpoint: String,
    pub model: String,
    pub token: Option<String>,
    pub response_format: String,
}

impl fmt::Debug for ApiTranscriber {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ApiTranscriber")
            .field("endpoint", &"<configured>")
            .field("model", &self.model)
            .field("token", &"<redacted>")
            .field("response_format", &self.response_format)
            .finish()
    }
}

impl ApiTranscriber {
    /// Configure a provider explicitly; modern models generally accept JSON.
    pub fn new(
        endpoint: impl Into<String>,
        model: impl Into<String>,
        token: Option<String>,
    ) -> Self {
        Self {
            endpoint: endpoint.into(),
            model: model.into(),
            token,
            response_format: "json".into(),
        }
    }

    /// Use an embedding host's transport while retaining transcript validation.
    pub fn transcribe_with(&self, transport: &impl Transport, audio: &Path) -> Result<Transcript> {
        validate_endpoint(&self.endpoint)?;
        if self.model.trim().is_empty() {
            return Err(Error::invalid("a transcription model is required"));
        }
        if !matches!(
            self.response_format.as_str(),
            "json" | "verbose_json" | "diarized_json"
        ) {
            return Err(Error::invalid("transcription response format must be JSON"));
        }
        let audio_digest = audio_digest(audio)?;
        let mut headers = Vec::new();
        if let Some(token) = &self.token {
            if token.is_empty()
                || !token.is_ascii()
                || token
                    .bytes()
                    .any(|b| b.is_ascii_whitespace() || b.is_ascii_control())
            {
                return Err(Error::invalid(
                    "transcription token must be one ASCII bearer token",
                ));
            }
            headers.push(("Authorization".into(), format!("Bearer {token}")));
        }
        let body = Body::Multipart {
            fields: vec![
                ("model".into(), self.model.clone()),
                ("response_format".into(), self.response_format.clone()),
            ],
            file_field: "file".into(),
            file_path: audio.to_owned(),
        };
        let response = request_json(
            transport,
            Request {
                method: "POST".into(),
                url: self.endpoint.clone(),
                headers,
                body,
            },
        )?;
        parse_api(response, &self.model, audio_digest)
    }
}

impl Transcriber for ApiTranscriber {
    fn transcribe(&self, audio: &Path) -> Result<Transcript> {
        self.transcribe_with(&CurlTransport::default(), audio)
    }
}

/// Host-installed whisper.cpp, with optional explicit ffmpeg normalization.
#[derive(Debug, Clone)]
pub struct LocalWhisper {
    pub executable: PathBuf,
    pub model_path: PathBuf,
    pub ffmpeg: Option<PathBuf>,
}

impl LocalWhisper {
    /// Select existing executables and weights without installing or downloading.
    pub fn new(executable: impl Into<PathBuf>, model_path: impl Into<PathBuf>) -> Self {
        Self {
            executable: executable.into(),
            model_path: model_path.into(),
            ffmpeg: None,
        }
    }
}

impl Transcriber for LocalWhisper {
    fn transcribe(&self, audio: &Path) -> Result<Transcript> {
        let digest = audio_digest(audio)?;
        let original = audio.canonicalize()?;
        let model = self.model_path.canonicalize()?;
        if !model.is_file() {
            return Err(Error::invalid("Whisper model must be an existing file"));
        }
        let workspace = Workspace::new()?;
        let input = if let Some(ffmpeg) = &self.ffmpeg {
            let converted = workspace.0.join("normalized.wav");
            let result = Command::new(ffmpeg)
                .args(["-nostdin", "-v", "error", "-y", "-i"])
                .arg(&original)
                .args(["-vn", "-ar", "16000", "-ac", "1", "-c:a", "pcm_s16le"])
                .arg(&converted)
                .stdin(Stdio::null())
                .output()
                .map_err(|_| Error::invalid("could not start configured ffmpeg"))?;
            if !result.status.success() || !converted.is_file() {
                return Err(Error::invalid("audio conversion failed"));
            }
            converted
        } else {
            original
        };
        let prefix = workspace.0.join("transcript");
        let output = Command::new(&self.executable)
            .arg("-m")
            .arg(&model)
            .arg("-f")
            .arg(&input)
            .args(["-oj", "-of"])
            .arg(&prefix)
            .arg("-np")
            .stdin(Stdio::null())
            .output()
            .map_err(|_| Error::invalid("could not start configured whisper-cli"))?;
        if !output.status.success() {
            return Err(Error::invalid("local transcription failed"));
        }
        // whisper-cli may return zero even when audio decoding failed. A real,
        // validated output file is therefore required in addition to exit status.
        let json = fs::read(prefix.with_extension("json"))
            .map_err(|_| Error::invalid("local transcription did not produce JSON"))?;
        let value: Value = serde_json::from_slice(&json)
            .map_err(|_| Error::invalid("local transcription returned invalid JSON"))?;
        parse_whisper(value, model.to_string_lossy().as_ref(), digest)
    }
}

fn audio_digest(path: &Path) -> Result<String> {
    let mut file = fs::File::open(path)?;
    if !file.metadata()?.is_file() {
        return Err(Error::invalid("audio input must be a file"));
    }
    let mut hash = Sha256::new();
    let mut buffer = [0_u8; 16384];
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        hash.update(&buffer[..count]);
    }
    Ok(format!("sha256:{:x}", hash.finalize()))
}

fn parse_api(value: Value, model: &str, audio_digest: String) -> Result<Transcript> {
    let text = value
        .get("text")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| Error::invalid("transcription response has no nonempty text"))?
        .to_owned();
    let mut segments = Vec::new();
    if let Some(raw) = value.get("segments") {
        let raw = raw
            .as_array()
            .ok_or_else(|| Error::invalid("transcription segments must be an array"))?;
        for segment in raw {
            let start_ms = milliseconds(&segment["start"])?;
            let end_ms = milliseconds(&segment["end"])?;
            let text = segment["text"]
                .as_str()
                .ok_or_else(|| Error::invalid("transcript segment text is missing"))?
                .to_owned();
            let speaker = segment
                .get("speaker")
                .and_then(Value::as_str)
                .map(str::to_owned);
            segments.push(segment_checked(start_ms, end_ms, text, speaker)?);
        }
    }
    Ok(Transcript {
        text,
        segments,
        engine: "openai-compatible".into(),
        model: model.into(),
        audio_digest,
    })
}

fn parse_whisper(value: Value, model: &str, audio_digest: String) -> Result<Transcript> {
    let raw = value
        .get("transcription")
        .and_then(Value::as_array)
        .ok_or_else(|| Error::invalid("Whisper response has no transcription segments"))?;
    let mut segments = Vec::new();
    for segment in raw {
        let start_ms = segment["offsets"]["from"]
            .as_u64()
            .ok_or_else(|| Error::invalid("Whisper segment start is missing"))?;
        let end_ms = segment["offsets"]["to"]
            .as_u64()
            .ok_or_else(|| Error::invalid("Whisper segment end is missing"))?;
        let text = segment["text"]
            .as_str()
            .ok_or_else(|| Error::invalid("Whisper segment text is missing"))?
            .to_owned();
        segments.push(segment_checked(start_ms, end_ms, text, None)?);
    }
    let text = segments
        .iter()
        .map(|s| s.text.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    if text.trim().is_empty() {
        return Err(Error::invalid(
            "local transcription contains no speech text",
        ));
    }
    Ok(Transcript {
        text,
        segments,
        engine: "whisper.cpp".into(),
        model: model.into(),
        audio_digest,
    })
}

fn segment_checked(
    start_ms: u64,
    end_ms: u64,
    text: String,
    speaker: Option<String>,
) -> Result<TranscriptSegment> {
    if end_ms < start_ms || text.trim().is_empty() {
        return Err(Error::invalid(
            "transcript segment has invalid timing or empty text",
        ));
    }
    Ok(TranscriptSegment {
        start_ms,
        end_ms,
        text,
        speaker,
    })
}

fn milliseconds(value: &Value) -> Result<u64> {
    let seconds = value
        .as_f64()
        .filter(|n| n.is_finite() && *n >= 0.0)
        .ok_or_else(|| Error::invalid("transcript timing must be nonnegative seconds"))?;
    let millis = (seconds * 1000.0).round();
    if millis >= u64::MAX as f64 {
        return Err(Error::invalid("transcript timing is out of range"));
    }
    Ok(millis as u64)
}

struct Workspace(PathBuf);
impl Workspace {
    fn new() -> Result<Self> {
        let instant = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| Error::invalid("system clock precedes Unix epoch"))?
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "belief-audit-whisper-{}-{instant}",
            std::process::id()
        ));
        fs::create_dir(&path)?;
        Ok(Self(path))
    }
}
impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
