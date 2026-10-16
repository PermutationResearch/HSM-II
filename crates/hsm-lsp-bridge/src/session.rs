//! One conversation with a language server: lazy `initialize`, document
//! sync, and the three read-only symbol requests.

use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use serde_json::{json, Value};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::time::Instant;
use url::Url;

use crate::evidence::{self, LocationSet, RenamePreview};
use crate::framing::{write_message, FrameReader};
use crate::LspBridgeError;

/// Largest document the session opens on the server or reads for excerpts.
pub const MAX_DOCUMENT_BYTES: u64 = 4 * 1024 * 1024;
const MAX_OPERATION_TIMEOUT: Duration = Duration::from_secs(600);
const CONTENT_MODIFIED: i64 = -32801;
const SERVER_CANCELLED: i64 = -32802;
const RETRY_DELAY: Duration = Duration::from_millis(100);
const CANCEL_GRACE: Duration = Duration::from_millis(500);
const MAX_ERROR_MESSAGE_CHARS: usize = 500;
const MAX_CONFIGURATION_ITEMS: usize = 1024;
const MAX_NEW_NAME_CHARS: usize = 256;

/// A position in one file of the workspace.
#[derive(Debug, Clone, Copy)]
pub struct SymbolQuery<'a> {
    /// Workspace-relative or absolute path; it must resolve inside the root.
    pub file: &'a Path,
    /// 0-based line.
    pub line: u32,
    /// 0-based character, in UTF-16 code units.
    pub character: u32,
}

struct OpenDocument {
    version: i64,
    fingerprint: u64,
}

/// Deadline for one operation, shared by every message it sends and awaits.
#[derive(Clone, Copy)]
struct Budget {
    deadline: Instant,
    timeout: Duration,
}

impl Budget {
    fn start(timeout: Duration) -> Self {
        let timeout = timeout.min(MAX_OPERATION_TIMEOUT);
        Self {
            deadline: Instant::now() + timeout,
            timeout,
        }
    }

    fn timed_out(&self, method: &str) -> LspBridgeError {
        LspBridgeError::Timeout {
            method: method.to_string(),
            timeout_ms: u64::try_from(self.timeout.as_millis()).unwrap_or(u64::MAX),
        }
    }
}

/// A read-only LSP client over a server's stdio, confined to one workspace
/// root. Not safe for concurrent use; callers serialize access.
pub struct LspSession {
    writer: Box<dyn AsyncWrite + Send + Unpin>,
    reader: FrameReader,
    root: PathBuf,
    root_uri: String,
    next_id: i64,
    capabilities: Option<Value>,
    documents: HashMap<String, OpenDocument>,
    closed: Option<String>,
}

impl LspSession {
    /// Wraps a server's stdin (`writer`) and stdout (`reader`). Nothing is
    /// sent until the first operation, which runs `initialize`.
    pub fn new(
        writer: impl AsyncWrite + Send + Unpin + 'static,
        reader: impl AsyncRead + Send + Unpin + 'static,
        workspace_root: &Path,
    ) -> Result<Self, LspBridgeError> {
        let root = workspace_root.canonicalize().map_err(|err| {
            LspBridgeError::InvalidRequest(format!(
                "workspace root {}: {err}",
                workspace_root.display()
            ))
        })?;
        if !root.is_dir() {
            return Err(LspBridgeError::InvalidRequest(format!(
                "workspace root {} is not a directory",
                root.display()
            )));
        }
        let root_uri = file_uri(&root)?;
        Ok(Self {
            writer: Box::new(writer),
            reader: FrameReader::new(Box::new(reader)),
            root,
            root_uri,
            next_id: 1,
            capabilities: None,
            documents: HashMap::new(),
            closed: None,
        })
    }

    /// The canonical workspace root every path is confined to.
    pub fn workspace_root(&self) -> &Path {
        &self.root
    }

    /// True after a failure that leaves the stream untrustworthy. Every later
    /// call fails with [`LspBridgeError::SessionClosed`]; stop the server.
    pub fn is_closed(&self) -> bool {
        self.closed.is_some()
    }

    pub async fn references(
        &mut self,
        query: &SymbolQuery<'_>,
        include_declaration: bool,
        timeout: Duration,
    ) -> Result<LocationSet, LspBridgeError> {
        const METHOD: &str = "textDocument/references";
        let budget = Budget::start(timeout);
        let uri = self.prepare(query, "referencesProvider", budget).await?;
        let params = json!({
            "textDocument": {"uri": uri},
            "position": position(query),
            "context": {"includeDeclaration": include_declaration},
        });
        let result = self.request_retrying(METHOD, params, budget).await?;
        evidence::location_set(&self.root, METHOD, result)
    }

    pub async fn definition(
        &mut self,
        query: &SymbolQuery<'_>,
        timeout: Duration,
    ) -> Result<LocationSet, LspBridgeError> {
        const METHOD: &str = "textDocument/definition";
        let budget = Budget::start(timeout);
        let uri = self.prepare(query, "definitionProvider", budget).await?;
        let params = json!({"textDocument": {"uri": uri}, "position": position(query)});
        let result = self.request_retrying(METHOD, params, budget).await?;
        evidence::location_set(&self.root, METHOD, result)
    }

    /// Asks the server what renaming the symbol at `query` to `new_name`
    /// would change. The returned edit is evidence only; nothing is written.
    pub async fn rename_preview(
        &mut self,
        query: &SymbolQuery<'_>,
        new_name: &str,
        timeout: Duration,
    ) -> Result<RenamePreview, LspBridgeError> {
        const METHOD: &str = "textDocument/rename";
        let new_name = new_name.trim();
        if new_name.is_empty()
            || new_name.chars().count() > MAX_NEW_NAME_CHARS
            || new_name.contains(['\n', '\r'])
        {
            return Err(LspBridgeError::InvalidRequest(format!(
                "new_name must be one line of 1 to {MAX_NEW_NAME_CHARS} characters"
            )));
        }
        let budget = Budget::start(timeout);
        let uri = self.prepare(query, "renameProvider", budget).await?;
        let params = json!({
            "textDocument": {"uri": uri},
            "position": position(query),
            "newName": new_name,
        });
        let result = self.request_retrying(METHOD, params, budget).await?;
        evidence::rename_preview(&self.root, METHOD, new_name, result)
    }

    /// Validates the file, initializes the server once, checks the provider,
    /// and syncs the document. Returns the document URI.
    async fn prepare(
        &mut self,
        query: &SymbolQuery<'_>,
        capability: &str,
        budget: Budget,
    ) -> Result<String, LspBridgeError> {
        self.ensure_open()?;
        let path = self.resolve_file(query.file)?;
        self.ensure_initialized(budget).await?;
        if !self.advertises(capability) {
            return Err(LspBridgeError::Unsupported(capability.to_string()));
        }
        let uri = file_uri(&path)?;
        self.sync_document(&path, &uri, budget).await?;
        Ok(uri)
    }

    fn resolve_file(&self, file: &Path) -> Result<PathBuf, LspBridgeError> {
        if file.as_os_str().is_empty() {
            return Err(LspBridgeError::InvalidRequest("file is empty".to_string()));
        }
        if file
            .components()
            .any(|component| matches!(component, Component::ParentDir))
        {
            return Err(LspBridgeError::OutsideWorkspace(file.display().to_string()));
        }
        let joined = if file.is_absolute() {
            file.to_path_buf()
        } else {
            self.root.join(file)
        };
        let canonical = joined.canonicalize().map_err(|err| {
            LspBridgeError::InvalidRequest(format!("cannot resolve {}: {err}", file.display()))
        })?;
        if !canonical.starts_with(&self.root) {
            return Err(LspBridgeError::OutsideWorkspace(file.display().to_string()));
        }
        if !canonical.is_file() {
            return Err(LspBridgeError::InvalidRequest(format!(
                "{} is not a regular file",
                file.display()
            )));
        }
        Ok(canonical)
    }

    async fn ensure_initialized(&mut self, budget: Budget) -> Result<(), LspBridgeError> {
        if self.capabilities.is_some() {
            return Ok(());
        }
        let params = json!({
            "processId": std::process::id(),
            "clientInfo": {"name": "company-os-lsp-bridge", "version": env!("CARGO_PKG_VERSION")},
            "rootUri": self.root_uri,
            "rootPath": self.root.display().to_string(),
            "workspaceFolders": self.workspace_folders(),
            "capabilities": {
                "general": {"positionEncodings": ["utf-16"]},
                "workspace": {
                    "workspaceFolders": true,
                    "workspaceEdit": {
                        "documentChanges": true,
                        "resourceOperations": ["create", "rename", "delete"],
                    },
                },
                "textDocument": {
                    "synchronization": {"dynamicRegistration": false},
                    "references": {"dynamicRegistration": false},
                    "definition": {"dynamicRegistration": false, "linkSupport": true},
                    "rename": {"dynamicRegistration": false, "prepareSupport": false},
                },
            },
        });
        // A server whose initialize failed cannot serve anything, and a retry
        // would be a second initialize; close instead.
        let result = match self.request("initialize", params, budget).await {
            Ok(result) => result,
            Err(err) => return Err(self.close_with(err)),
        };
        let Some(capabilities) = result.get("capabilities").filter(|value| value.is_object())
        else {
            return Err(self.close_with(LspBridgeError::MalformedResult {
                method: "initialize".to_string(),
                detail: "result has no capabilities object".to_string(),
            }));
        };
        let capabilities = capabilities.clone();
        self.notify("initialized", json!({}), budget).await?;
        self.capabilities = Some(capabilities);
        Ok(())
    }

    fn advertises(&self, capability: &str) -> bool {
        self.capabilities
            .as_ref()
            .and_then(|capabilities| capabilities.get(capability))
            .is_some_and(|value| !value.is_null() && *value != Value::Bool(false))
    }

    async fn sync_document(
        &mut self,
        path: &Path,
        uri: &str,
        budget: Budget,
    ) -> Result<(), LspBridgeError> {
        let text = read_document(path).await?;
        let fingerprint = fingerprint(&text);
        let (method, params, version) = match self.documents.get(uri) {
            Some(document) if document.fingerprint == fingerprint => return Ok(()),
            Some(document) => {
                let version = document.version + 1;
                (
                    "textDocument/didChange",
                    json!({
                        "textDocument": {"uri": uri, "version": version},
                        "contentChanges": [{"text": text}],
                    }),
                    version,
                )
            }
            None => (
                "textDocument/didOpen",
                json!({"textDocument": {
                    "uri": uri,
                    "languageId": language_id(path),
                    "version": 1,
                    "text": text,
                }}),
                1,
            ),
        };
        self.notify(method, params, budget).await?;
        self.documents.insert(
            uri.to_string(),
            OpenDocument {
                version,
                fingerprint,
            },
        );
        Ok(())
    }

    /// Retries ContentModified/ServerCancelled replies, which the protocol
    /// says a client should re-send, until the deadline.
    async fn request_retrying(
        &mut self,
        method: &str,
        params: Value,
        budget: Budget,
    ) -> Result<Value, LspBridgeError> {
        loop {
            match self.request(method, params.clone(), budget).await {
                Err(LspBridgeError::Response { code, .. })
                    if (code == CONTENT_MODIFIED || code == SERVER_CANCELLED)
                        && Instant::now() + RETRY_DELAY < budget.deadline =>
                {
                    tokio::time::sleep(RETRY_DELAY).await;
                }
                outcome => return outcome,
            }
        }
    }

    async fn request(
        &mut self,
        method: &str,
        params: Value,
        budget: Budget,
    ) -> Result<Value, LspBridgeError> {
        self.ensure_open()?;
        let id = self.next_id;
        self.next_id += 1;
        let message = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        self.send(&message, method, budget).await?;
        loop {
            let message =
                match tokio::time::timeout_at(budget.deadline, self.reader.next_message()).await {
                    Ok(Ok(message)) => message,
                    Ok(Err(err)) => return Err(self.close_with(err)),
                    Err(_) => {
                        // The reader is cancel-safe, so the stream stays aligned and
                        // a late reply is skipped by id. Ask the server to stop work.
                        let cancel = json!({
                            "jsonrpc": "2.0",
                            "method": "$/cancelRequest",
                            "params": {"id": id},
                        });
                        let _ = self
                            .send(&cancel, "$/cancelRequest", Budget::start(CANCEL_GRACE))
                            .await;
                        return Err(budget.timed_out(method));
                    }
                };
            let server_method = match message.get("method") {
                None => None,
                Some(Value::String(name)) => Some(name.clone()),
                Some(_) => {
                    return Err(self.close_with(LspBridgeError::Protocol(
                        "message method is not a string".to_string(),
                    )))
                }
            };
            match (message.get("id").cloned(), server_method) {
                (Some(request_id), Some(server_method)) => {
                    self.answer_server_request(
                        request_id,
                        &server_method,
                        message.get("params"),
                        budget,
                    )
                    .await?;
                }
                // Notifications (logs, progress, diagnostics) carry nothing asked for.
                (None, Some(_)) => {}
                (Some(reply_id), None) => {
                    if reply_id.as_i64() == Some(id) {
                        return reply_result(method, message);
                    }
                    // A stale reply to a request that already timed out.
                }
                (None, None) => {
                    return Err(self.close_with(LspBridgeError::Protocol(
                        "message is neither a request, a reply, nor a notification".to_string(),
                    )))
                }
            }
        }
    }

    async fn answer_server_request(
        &mut self,
        id: Value,
        method: &str,
        params: Option<&Value>,
        budget: Budget,
    ) -> Result<(), LspBridgeError> {
        let outcome: Result<Value, (i64, &str)> = match method {
            "workspace/configuration" => {
                let items = params
                    .and_then(|params| params.get("items"))
                    .and_then(Value::as_array)
                    .map_or(0, Vec::len)
                    .min(MAX_CONFIGURATION_ITEMS);
                Ok(Value::Array(vec![Value::Null; items]))
            }
            "workspace/workspaceFolders" => Ok(self.workspace_folders()),
            "workspace/applyEdit" => Ok(json!({
                "applied": false,
                "failureReason": "the Company OS LSP bridge is read-only; edits are previewed, never applied",
            })),
            "window/workDoneProgress/create"
            | "client/registerCapability"
            | "client/unregisterCapability"
            | "window/showMessageRequest" => Ok(Value::Null),
            _ => Err((-32601, "method not handled by the Company OS LSP bridge")),
        };
        let reply = match outcome {
            Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
            Err((code, message)) => json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": {"code": code, "message": message},
            }),
        };
        self.send(&reply, method, budget).await
    }

    async fn notify(
        &mut self,
        method: &str,
        params: Value,
        budget: Budget,
    ) -> Result<(), LspBridgeError> {
        let message = json!({"jsonrpc": "2.0", "method": method, "params": params});
        self.send(&message, method, budget).await
    }

    async fn send(
        &mut self,
        message: &Value,
        method: &str,
        budget: Budget,
    ) -> Result<(), LspBridgeError> {
        match tokio::time::timeout_at(
            budget.deadline,
            write_message(self.writer.as_mut(), message),
        )
        .await
        {
            Ok(Ok(())) => Ok(()),
            Ok(Err(err)) => Err(self.close_with(LspBridgeError::Transport(format!(
                "writing `{method}`: {err}"
            )))),
            // An interrupted write leaves a partial frame on the wire.
            Err(_) => Err(self.close_with(budget.timed_out(method))),
        }
    }

    fn ensure_open(&self) -> Result<(), LspBridgeError> {
        match &self.closed {
            Some(reason) => Err(LspBridgeError::SessionClosed(reason.clone())),
            None => Ok(()),
        }
    }

    fn close_with(&mut self, err: LspBridgeError) -> LspBridgeError {
        if self.closed.is_none() {
            self.closed = Some(err.to_string());
        }
        err
    }

    fn workspace_folders(&self) -> Value {
        let name = self
            .root
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.root.display().to_string());
        json!([{"uri": self.root_uri, "name": name}])
    }
}

fn reply_result(method: &str, mut message: Value) -> Result<Value, LspBridgeError> {
    if let Some(error) = message.get("error") {
        let code = error.get("code").and_then(Value::as_i64).ok_or_else(|| {
            LspBridgeError::MalformedResult {
                method: method.to_string(),
                detail: "error reply has no integer code".to_string(),
            }
        })?;
        let text = error
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or_default();
        return Err(LspBridgeError::Response {
            method: method.to_string(),
            code,
            message: text.chars().take(MAX_ERROR_MESSAGE_CHARS).collect(),
        });
    }
    match message.get_mut("result") {
        Some(result) => Ok(result.take()),
        None => Err(LspBridgeError::MalformedResult {
            method: method.to_string(),
            detail: "reply has neither result nor error".to_string(),
        }),
    }
}

fn position(query: &SymbolQuery<'_>) -> Value {
    json!({"line": query.line, "character": query.character})
}

fn file_uri(path: &Path) -> Result<String, LspBridgeError> {
    Url::from_file_path(path).map(String::from).map_err(|()| {
        LspBridgeError::InvalidRequest(format!("{} is not an absolute path", path.display()))
    })
}

async fn read_document(path: &Path) -> Result<String, LspBridgeError> {
    let unreadable = |err: std::io::Error| {
        LspBridgeError::InvalidRequest(format!("cannot read {}: {err}", path.display()))
    };
    let metadata = tokio::fs::metadata(path).await.map_err(unreadable)?;
    if metadata.len() > MAX_DOCUMENT_BYTES {
        return Err(LspBridgeError::InvalidRequest(format!(
            "{} is larger than {MAX_DOCUMENT_BYTES} bytes",
            path.display()
        )));
    }
    let bytes = tokio::fs::read(path).await.map_err(unreadable)?;
    String::from_utf8(bytes).map_err(|_| {
        LspBridgeError::InvalidRequest(format!("{} is not UTF-8 text", path.display()))
    })
}

fn fingerprint(text: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

fn language_id(path: &Path) -> &'static str {
    match path.extension().and_then(|ext| ext.to_str()) {
        Some("rs") => "rust",
        Some("ts" | "mts" | "cts") => "typescript",
        Some("tsx") => "typescriptreact",
        Some("js" | "mjs" | "cjs") => "javascript",
        Some("jsx") => "javascriptreact",
        Some("py" | "pyi") => "python",
        Some("go") => "go",
        _ => "plaintext",
    }
}
