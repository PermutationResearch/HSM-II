/// Why an LSP bridge operation failed. [`LspBridgeError::kind`] is the stable
/// machine-readable name callers put in tool metadata.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LspBridgeError {
    #[error("invalid request: {0}")]
    InvalidRequest(String),
    #[error("path is outside the workspace root: {0}")]
    OutsideWorkspace(String),
    #[error("language server does not advertise `{0}`")]
    Unsupported(String),
    #[error("language server did not answer `{method}` within {timeout_ms} ms")]
    Timeout { method: String, timeout_ms: u64 },
    #[error("language server frame of {len} bytes exceeds the {limit}-byte limit")]
    Oversized { len: usize, limit: usize },
    #[error("malformed language server message: {0}")]
    Protocol(String),
    #[error("malformed `{method}` result: {detail}")]
    MalformedResult { method: String, detail: String },
    #[error("language server returned error {code} for `{method}`: {message}")]
    Response {
        method: String,
        code: i64,
        message: String,
    },
    #[error("language server transport failed: {0}")]
    Transport(String),
    #[error("language server session is closed after an earlier failure: {0}")]
    SessionClosed(String),
}

impl LspBridgeError {
    pub fn kind(&self) -> &'static str {
        match self {
            Self::InvalidRequest(_) => "invalid_request",
            Self::OutsideWorkspace(_) => "outside_workspace",
            Self::Unsupported(_) => "unsupported",
            Self::Timeout { .. } => "timeout",
            Self::Oversized { .. } => "oversized",
            Self::Protocol(_) => "protocol",
            Self::MalformedResult { .. } => "malformed_result",
            Self::Response { .. } => "response_error",
            Self::Transport(_) => "transport",
            Self::SessionClosed(_) => "session_closed",
        }
    }
}
