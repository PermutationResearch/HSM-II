//! Sovereign Execution Broker (SEB) — certificate-bound authority for agents.
//!
//! Based on: "Sovereign Execution Brokers: Enforcing Certificate-Bound
//! Authority in Agentic Control Planes" (2606.20520, Jun 2026).
//!
//! Core principle: Production mutation authority should NOT reside inside
//! non-deterministic reasoning processes (LLMs). The SEB enforces a mandatory
//! runtime boundary between "propose" and "execute".
//!
//! ```text
//! Agent proposes → Certificate issued → SEB verifies → Scoped execution → Audit recorded
//! ```

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use tokio::sync::RwLock;

// ── Certificate Types ──────────────────────────────────────────────────

/// Filesystem access scope for a certificate.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct FilesystemScope {
    /// Directories the agent may read from.
    pub readable: Vec<String>,
    /// Directories the agent may write to.
    pub writable: Vec<String>,
    /// Directories that are always denied (even if in readable/writable).
    pub denied: Vec<String>,
}

impl Default for FilesystemScope {
    fn default() -> Self {
        Self {
            readable: vec!["/".into()],
            writable: vec![],
            denied: vec![
                "/etc".into(),
                "/var".into(),
                "/usr".into(),
                "/boot".into(),
                "/sys".into(),
                "/proc".into(),
            ],
        }
    }
}

/// Network access scope for a certificate.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct NetworkScope {
    /// Allowed outbound hosts (empty = no network).
    pub allowed_hosts: Vec<String>,
    /// Allowed outbound ports (empty = no network).
    pub allowed_ports: Vec<u16>,
    /// Block all network access.
    pub blocked: bool,
}

impl Default for NetworkScope {
    fn default() -> Self {
        Self {
            allowed_hosts: vec![],
            allowed_ports: vec![],
            blocked: true,
        }
    }
}

/// Tool access scope for a certificate.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ToolScope {
    /// Specific tools allowed (empty = no tools).
    pub allowed: Vec<String>,
    /// Tool categories allowed (e.g., "read", "write", "search").
    pub allowed_categories: Vec<String>,
    /// Specific tools denied (overrides allowed).
    pub denied: Vec<String>,
}

impl Default for ToolScope {
    fn default() -> Self {
        Self {
            allowed: vec![],
            allowed_categories: vec!["read".into()],
            denied: vec![],
        }
    }
}

/// Combined scope for a certificate — what the agent is allowed to do.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct CertificateScope {
    pub filesystem: FilesystemScope,
    pub network: NetworkScope,
    pub tools: ToolScope,
    /// Maximum number of mutations (file writes, API calls) allowed.
    pub max_mutations: u32,
    /// Maximum execution time in seconds.
    pub max_execution_secs: u64,
}

impl Default for CertificateScope {
    fn default() -> Self {
        Self {
            filesystem: FilesystemScope::default(),
            network: NetworkScope::default(),
            tools: ToolScope::default(),
            max_mutations: 10,
            max_execution_secs: 300,
        }
    }
}

impl CertificateScope {
    /// Read-only scope — no mutations, no network, read-only filesystem.
    pub fn read_only() -> Self {
        Self {
            filesystem: FilesystemScope {
                readable: vec!["/".into()],
                writable: vec![],
                // Keep the default sensitive-path blocklist (/etc, /var, /usr,
                // /boot, /sys, /proc): a "read-only" preset must not be able to
                // read more than the default scope, only write less.
                denied: FilesystemScope::default().denied,
            },
            network: NetworkScope {
                blocked: true,
                ..Default::default()
            },
            tools: ToolScope {
                allowed: vec!["read".into(), "search".into(), "ls".into()],
                allowed_categories: vec!["read".into()],
                denied: vec!["write".into(), "bash".into(), "edit".into()],
            },
            max_mutations: 0,
            max_execution_secs: 60,
        }
    }

    /// Full-access scope — all tools, filesystem, network.
    pub fn full_access() -> Self {
        Self {
            filesystem: FilesystemScope {
                readable: vec!["/".into()],
                writable: vec!["/".into()],
                denied: vec![],
            },
            network: NetworkScope {
                blocked: false,
                ..Default::default()
            },
            tools: ToolScope {
                allowed: vec![],
                allowed_categories: vec![],
                denied: vec![],
            },
            max_mutations: u32::MAX,
            max_execution_secs: 3600,
        }
    }

    /// Check if a specific filesystem path is readable.
    pub fn can_read(&self, path: &str) -> bool {
        let Some(target) = resolved_scope_path(path) else {
            return false;
        };
        if self
            .filesystem
            .denied
            .iter()
            .filter_map(|path| resolved_scope_path(path))
            .any(|denied| target.starts_with(denied))
        {
            return false;
        }
        self.filesystem
            .readable
            .iter()
            .filter_map(|path| resolved_scope_path(path))
            .any(|readable| target.starts_with(readable))
    }

    /// Check if a specific filesystem path is writable.
    pub fn can_write(&self, path: &str) -> bool {
        let Some(target) = resolved_scope_path(path) else {
            return false;
        };
        if self
            .filesystem
            .denied
            .iter()
            .filter_map(|path| resolved_scope_path(path))
            .any(|denied| target.starts_with(denied))
        {
            return false;
        }
        self.filesystem
            .writable
            .iter()
            .filter_map(|path| resolved_scope_path(path))
            .any(|writable| target.starts_with(writable))
    }

    /// Check if a specific tool is allowed.
    pub fn can_use_tool(&self, tool_name: &str) -> bool {
        if self.tools.denied.contains(&tool_name.to_string()) {
            return false;
        }
        // Empty allowed + empty denied = all tools allowed
        if self.tools.allowed.is_empty()
            && self.tools.allowed_categories.is_empty()
            && self.tools.denied.is_empty()
        {
            return true;
        }
        self.tools.allowed.contains(&tool_name.to_string())
            || self
                .tools
                .allowed_categories
                .iter()
                .any(|c| tool_name.starts_with(c))
    }

    /// Check if a network host is allowed.
    pub fn can_reach(&self, host: &str) -> bool {
        if self.network.blocked {
            return false;
        }
        if self.network.allowed_hosts.is_empty() {
            return !self.network.blocked;
        }
        self.network
            .allowed_hosts
            .iter()
            .any(|h| host == h || host.ends_with(&format!(".{}", h)))
    }

    /// Check an outbound URL against the certificate's host and effective-port scope.
    pub fn can_reach_url(&self, target: &str) -> bool {
        let Ok(url) = reqwest::Url::parse(target) else {
            return false;
        };
        let Some(host) = url.host_str() else {
            return false;
        };
        self.can_reach_host_port(host, url.port_or_known_default())
    }

    /// Check an explicit host and port when a registry tool exposes them separately.
    pub fn can_reach_host_port(&self, host: &str, port: Option<u16>) -> bool {
        self.can_reach(host)
            && (self.network.allowed_ports.is_empty()
                || port.is_some_and(|port| self.network.allowed_ports.contains(&port)))
    }
}

fn lexical_absolute(path: &Path) -> Option<PathBuf> {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().ok()?.join(path)
    };
    let mut normalized = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::Prefix(prefix) => normalized.push(prefix.as_os_str()),
            Component::RootDir => normalized.push(Path::new("/")),
            Component::CurDir => {}
            Component::ParentDir => {
                if !normalized.pop() {
                    return None;
                }
            }
            Component::Normal(part) => normalized.push(part),
        }
    }
    Some(normalized)
}

/// Resolve symlinks in an existing target or its nearest existing parent, then
/// append only the lexically-normalized missing suffix. This keeps checks safe
/// for both reads and files that have not been created yet.
fn resolved_scope_path(path: &str) -> Option<PathBuf> {
    let normalized = lexical_absolute(Path::new(path))?;
    let mut existing = normalized.as_path();
    let mut missing = Vec::new();
    while !existing.exists() {
        missing.push(existing.file_name()?.to_os_string());
        existing = existing.parent()?;
    }
    let mut resolved = existing.canonicalize().ok()?;
    for component in missing.iter().rev() {
        resolved.push(component);
    }
    Some(resolved)
}

/// A capability certificate — short-lived, scoped, revocable authority
/// for a specific agent to perform specific actions.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CapabilityCertificate {
    /// Unique certificate ID.
    pub id: String,
    /// Agent this certificate is issued to.
    pub agent_id: u64,
    /// Task this certificate is scoped to.
    pub task_key: String,
    /// What the agent is allowed to do.
    pub scope: CertificateScope,
    /// Unix timestamp (millis) when issued.
    pub issued_at_ms: u64,
    /// Unix timestamp (millis) when expires.
    pub expires_at_ms: u64,
    /// Whether this certificate has been revoked.
    pub revoked: bool,
    /// Reason for revocation (if revoked).
    pub revocation_reason: Option<String>,
    /// Mutation count so far (tracked by SEB).
    pub mutations_used: u32,
    /// HMAC signature over (id + agent_id + task_key + scope + expires_at_ms).
    pub signature: String,
}

impl CapabilityCertificate {
    /// Check if this certificate is currently valid (not revoked, not expired).
    pub fn is_valid(&self, now_ms: u64) -> bool {
        !self.revoked && now_ms < self.expires_at_ms
    }

    /// Check if this certificate has mutation budget remaining.
    pub fn has_mutation_budget(&self) -> bool {
        self.mutations_used < self.scope.max_mutations
    }

    /// Record that a mutation was performed (increments counter).
    pub fn record_mutation(&mut self) {
        self.mutations_used += 1;
    }
}

/// Request to issue a new certificate.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CertificateRequest {
    /// Agent requesting the certificate.
    pub agent_id: u64,
    /// Task context.
    pub task_key: String,
    /// Requested scope (may be narrowed by SEB policy).
    pub requested_scope: CertificateScope,
    /// Justification for the request.
    pub justification: String,
}

/// An audit event recorded by the SEB.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AuditEvent {
    /// Unique event ID.
    pub id: String,
    /// Unix timestamp (millis).
    pub timestamp_ms: u64,
    /// Certificate ID this event relates to.
    pub certificate_id: String,
    /// Agent ID.
    pub agent_id: u64,
    /// Event type.
    pub event_type: AuditEventType,
    /// Human-readable description.
    pub description: String,
    /// Additional context.
    pub metadata: serde_json::Value,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum AuditEventType {
    CertificateIssued,
    CertificateVerified,
    CertificateRevoked,
    MutationPerformed,
    MutationDenied,
    ScopeViolation,
    CertificateExpired,
}

// ── Execution Broker ───────────────────────────────────────────────────

/// The Sovereign Execution Broker — enforces certificate-bound authority.
///
/// All mutations (file writes, API calls, tool executions) must go through
/// the broker. The broker:
/// 1. Issues scoped certificates to agents
/// 2. Verifies certificates before allowing mutations
/// 3. Tracks mutation counts and enforces limits
/// 4. Records audit trails for every action
/// 5. Supports revocation (immediate or timed)
pub struct ExecutionBroker {
    /// Active certificates indexed by ID.
    certificates: Arc<RwLock<HashMap<String, CapabilityCertificate>>>,
    /// Audit log (append-only).
    audit_log: Arc<RwLock<Vec<AuditEvent>>>,
    /// HMAC secret for signing certificates.
    hmac_secret: Vec<u8>,
    /// Default certificate lifetime (millis).
    default_lifetime_ms: u64,
}

impl ExecutionBroker {
    /// Create a new SEB with the given HMAC secret.
    pub fn new(hmac_secret: Vec<u8>) -> Self {
        Self {
            certificates: Arc::new(RwLock::new(HashMap::new())),
            audit_log: Arc::new(RwLock::new(Vec::new())),
            hmac_secret,
            default_lifetime_ms: 30 * 60 * 1000, // 30 minutes
        }
    }

    fn verify_certificate_signature(&self, cert: &CapabilityCertificate) -> anyhow::Result<()> {
        let signature_input = format!(
            "{}:{}:{}:{}:{}",
            cert.id,
            cert.agent_id,
            cert.task_key,
            cert.expires_at_ms,
            serde_json::to_string(&cert.scope)?
        );
        let expected = compute_hmac(&self.hmac_secret, &signature_input);
        if !constant_time_eq(expected.as_bytes(), cert.signature.as_bytes()) {
            anyhow::bail!("Certificate {} has an invalid signature", cert.id);
        }
        Ok(())
    }

    /// Issue a new capability certificate.
    pub async fn issue_certificate(
        &self,
        request: CertificateRequest,
    ) -> anyhow::Result<CapabilityCertificate> {
        let now_ms = now_millis();
        let id = uuid::Uuid::new_v4().to_string();
        let expires_at_ms = now_ms + self.default_lifetime_ms;

        let cert = CapabilityCertificate {
            id: id.clone(),
            agent_id: request.agent_id,
            task_key: request.task_key,
            scope: request.requested_scope,
            issued_at_ms: now_ms,
            expires_at_ms,
            revoked: false,
            revocation_reason: None,
            mutations_used: 0,
            signature: String::new(), // computed below
        };

        // Compute HMAC signature
        let signature_input = format!(
            "{}:{}:{}:{}:{}",
            cert.id,
            cert.agent_id,
            cert.task_key,
            cert.expires_at_ms,
            serde_json::to_string(&cert.scope).unwrap_or_default()
        );
        let signature = compute_hmac(&self.hmac_secret, &signature_input);
        let mut cert = cert;
        cert.signature = signature;

        // Store certificate
        self.certificates
            .write()
            .await
            .insert(id.clone(), cert.clone());

        // Record audit event
        self.record_audit(AuditEvent {
            id: uuid::Uuid::new_v4().to_string(),
            timestamp_ms: now_millis(),
            certificate_id: id,
            agent_id: request.agent_id,
            event_type: AuditEventType::CertificateIssued,
            description: format!(
                "Certificate issued for task '{}' with {} max mutations",
                cert.task_key, cert.scope.max_mutations
            ),
            metadata: serde_json::json!({
                "justification": request.justification,
                "scope": cert.scope,
            }),
        })
        .await;

        Ok(cert)
    }

    /// Verify that a certificate belongs to the task/agent currently invoking it.
    pub async fn verify_binding(
        &self,
        certificate_id: &str,
        agent_id: u64,
        task_key: &str,
    ) -> anyhow::Result<()> {
        let certs = self.certificates.read().await;
        let cert = certs
            .get(certificate_id)
            .ok_or_else(|| anyhow::anyhow!("Certificate {} not found", certificate_id))?;
        self.verify_certificate_signature(cert)?;
        if cert.agent_id != agent_id || cert.task_key != task_key {
            return Err(anyhow::anyhow!(
                "Certificate {} is bound to task '{}' agent {}, not task '{}' agent {}",
                certificate_id,
                cert.task_key,
                cert.agent_id,
                task_key,
                agent_id
            ));
        }
        Ok(())
    }

    /// Return the execution-duration cap carried by a certificate.
    pub async fn execution_limit_secs(&self, certificate_id: &str) -> anyhow::Result<u64> {
        let certs = self.certificates.read().await;
        let certificate = certs
            .get(certificate_id)
            .ok_or_else(|| anyhow::anyhow!("Certificate {} not found", certificate_id))?;
        self.verify_certificate_signature(certificate)?;
        Ok(certificate.scope.max_execution_secs)
    }

    /// Verify a concrete network destination exposed by the registry call.
    pub async fn verify_network_destination(
        &self,
        certificate_id: &str,
        url: Option<&str>,
        host: Option<&str>,
        port: Option<u16>,
    ) -> anyhow::Result<()> {
        let now_ms = now_millis();
        let certs = self.certificates.read().await;
        let cert = certs
            .get(certificate_id)
            .ok_or_else(|| anyhow::anyhow!("Certificate {} not found", certificate_id))?;
        self.verify_certificate_signature(cert)?;
        if !cert.is_valid(now_ms) {
            return Err(anyhow::anyhow!(
                "Certificate {} is expired or revoked",
                certificate_id
            ));
        }
        let allowed = match (url, host) {
            (Some(url), _) => cert.scope.can_reach_url(url),
            (None, Some(host)) => cert.scope.can_reach_host_port(host, port),
            (None, None) => {
                !cert.scope.network.blocked
                    && cert.scope.network.allowed_hosts.is_empty()
                    && cert.scope.network.allowed_ports.is_empty()
            }
        };
        if !allowed {
            let parsed_url = url.and_then(|target| reqwest::Url::parse(target).ok());
            let audit_host = parsed_url
                .as_ref()
                .and_then(reqwest::Url::host_str)
                .or(host);
            let audit_port = parsed_url
                .as_ref()
                .and_then(reqwest::Url::port_or_known_default)
                .or(port);
            self.record_audit(AuditEvent {
                id: uuid::Uuid::new_v4().to_string(),
                timestamp_ms: now_ms,
                certificate_id: certificate_id.to_string(),
                agent_id: cert.agent_id,
                event_type: AuditEventType::ScopeViolation,
                description: "Network destination not in scope".into(),
                metadata: serde_json::json!({
                    "host": audit_host,
                    "port": audit_port,
                }),
            })
            .await;
            return Err(anyhow::anyhow!(
                "Network destination not permitted by certificate {}",
                certificate_id
            ));
        }
        Ok(())
    }

    /// Verify one concrete filesystem target after the exact tool identity has
    /// passed [`Self::verify`]. This separates mixed read/write tools (such as
    /// archive extraction) without replacing their certificate tool name with
    /// a synthetic `read` or `write` action.
    pub async fn verify_filesystem_target(
        &self,
        certificate_id: &str,
        path: &str,
        writable: bool,
    ) -> anyhow::Result<()> {
        let now_ms = now_millis();
        let certs = self.certificates.read().await;
        let cert = certs
            .get(certificate_id)
            .ok_or_else(|| anyhow::anyhow!("Certificate {} not found", certificate_id))?;
        self.verify_certificate_signature(cert)?;
        if !cert.is_valid(now_ms) {
            return Err(anyhow::anyhow!(
                "Certificate {} is expired or revoked",
                certificate_id
            ));
        }
        let allowed = if writable {
            cert.scope.can_write(path)
        } else {
            cert.scope.can_read(path)
        };
        if !allowed {
            let access = if writable { "Write to" } else { "Read from" };
            self.record_audit(AuditEvent {
                id: uuid::Uuid::new_v4().to_string(),
                timestamp_ms: now_ms,
                certificate_id: certificate_id.to_string(),
                agent_id: cert.agent_id,
                event_type: AuditEventType::ScopeViolation,
                description: format!("{access} '{path}' not in scope"),
                metadata: serde_json::json!({
                    "path": path,
                    "access": if writable { "write" } else { "read" },
                }),
            })
            .await;
            return Err(anyhow::anyhow!(
                "{access} '{}' not permitted by certificate {}",
                path,
                certificate_id
            ));
        }
        Ok(())
    }

    /// Verify a certificate is valid for a specific action.
    /// Returns Ok(()) if allowed, Err with reason if denied.
    pub async fn verify_tool(&self, certificate_id: &str, action: &str) -> anyhow::Result<()> {
        let now_ms = now_millis();
        let certs = self.certificates.read().await;

        let cert = certs
            .get(certificate_id)
            .ok_or_else(|| anyhow::anyhow!("Certificate {} not found", certificate_id))?;
        self.verify_certificate_signature(cert)?;

        // Check expiration
        if now_ms >= cert.expires_at_ms {
            self.record_audit(AuditEvent {
                id: uuid::Uuid::new_v4().to_string(),
                timestamp_ms: now_ms,
                certificate_id: certificate_id.to_string(),
                agent_id: cert.agent_id,
                event_type: AuditEventType::CertificateExpired,
                description: format!("Certificate expired at {}", cert.expires_at_ms),
                metadata: serde_json::Value::Null,
            })
            .await;
            return Err(anyhow::anyhow!(
                "Certificate {} expired at {}",
                certificate_id,
                cert.expires_at_ms
            ));
        }

        // Check revocation
        if cert.revoked {
            self.record_audit(AuditEvent {
                id: uuid::Uuid::new_v4().to_string(),
                timestamp_ms: now_ms,
                certificate_id: certificate_id.to_string(),
                agent_id: cert.agent_id,
                event_type: AuditEventType::CertificateRevoked,
                description: format!(
                    "Revoked: {}",
                    cert.revocation_reason.as_deref().unwrap_or("no reason")
                ),
                metadata: serde_json::Value::Null,
            })
            .await;
            return Err(anyhow::anyhow!(
                "Certificate {} is revoked: {}",
                certificate_id,
                cert.revocation_reason.as_deref().unwrap_or("no reason")
            ));
        }

        // Check tool permission
        if !cert.scope.can_use_tool(action) {
            self.record_audit(AuditEvent {
                id: uuid::Uuid::new_v4().to_string(),
                timestamp_ms: now_ms,
                certificate_id: certificate_id.to_string(),
                agent_id: cert.agent_id,
                event_type: AuditEventType::ScopeViolation,
                description: format!("Tool '{}' not in scope", action),
                metadata: serde_json::json!({
                    "action": action,
                    "allowed_tools": cert.scope.tools.allowed,
                    "denied_tools": cert.scope.tools.denied,
                }),
            })
            .await;
            return Err(anyhow::anyhow!(
                "Tool '{}' not permitted by certificate {}",
                action,
                certificate_id
            ));
        }

        // Record successful verification
        self.record_audit(AuditEvent {
            id: uuid::Uuid::new_v4().to_string(),
            timestamp_ms: now_ms,
            certificate_id: certificate_id.to_string(),
            agent_id: cert.agent_id,
            event_type: AuditEventType::CertificateVerified,
            description: format!("Verified tool '{action}'"),
            metadata: serde_json::json!({
                "action": action,
            }),
        })
        .await;

        Ok(())
    }

    /// Record that a mutation was performed (increments certificate counter).
    pub async fn record_mutation(&self, certificate_id: &str) -> anyhow::Result<()> {
        let now_ms = now_millis();
        let mut certs = self.certificates.write().await;
        let cert = certs
            .get_mut(certificate_id)
            .ok_or_else(|| anyhow::anyhow!("Certificate {} not found", certificate_id))?;

        if !cert.has_mutation_budget() {
            self.record_audit(AuditEvent {
                id: uuid::Uuid::new_v4().to_string(),
                timestamp_ms: now_ms,
                certificate_id: certificate_id.to_string(),
                agent_id: cert.agent_id,
                event_type: AuditEventType::MutationDenied,
                description: format!(
                    "Mutation budget exhausted ({}/{})",
                    cert.mutations_used, cert.scope.max_mutations
                ),
                metadata: serde_json::Value::Null,
            })
            .await;
            return Err(anyhow::anyhow!(
                "Mutation budget exhausted for certificate {}",
                certificate_id
            ));
        }

        cert.record_mutation();

        self.record_audit(AuditEvent {
            id: uuid::Uuid::new_v4().to_string(),
            timestamp_ms: now_ms,
            certificate_id: certificate_id.to_string(),
            agent_id: cert.agent_id,
            event_type: AuditEventType::MutationPerformed,
            description: format!(
                "Mutation {}/{}",
                cert.mutations_used, cert.scope.max_mutations
            ),
            metadata: serde_json::json!({
                "mutations_used": cert.mutations_used,
                "max_mutations": cert.scope.max_mutations,
            }),
        })
        .await;

        Ok(())
    }

    /// Revoke a certificate immediately.
    pub async fn revoke(&self, certificate_id: &str, reason: &str) -> anyhow::Result<()> {
        let now_ms = now_millis();
        let mut certs = self.certificates.write().await;
        let cert = certs
            .get_mut(certificate_id)
            .ok_or_else(|| anyhow::anyhow!("Certificate {} not found", certificate_id))?;

        cert.revoked = true;
        cert.revocation_reason = Some(reason.to_string());

        self.record_audit(AuditEvent {
            id: uuid::Uuid::new_v4().to_string(),
            timestamp_ms: now_ms,
            certificate_id: certificate_id.to_string(),
            agent_id: cert.agent_id,
            event_type: AuditEventType::CertificateRevoked,
            description: format!("Revoked: {}", reason),
            metadata: serde_json::json!({
                "reason": reason,
            }),
        })
        .await;

        Ok(())
    }

    /// Revoke all certificates for a specific agent.
    pub async fn revoke_all_for_agent(&self, agent_id: u64, reason: &str) -> anyhow::Result<u32> {
        let now_ms = now_millis();
        let mut certs = self.certificates.write().await;
        let mut count = 0;

        for cert in certs.values_mut() {
            if cert.agent_id == agent_id && !cert.revoked {
                cert.revoked = true;
                cert.revocation_reason = Some(reason.to_string());
                count += 1;

                self.record_audit(AuditEvent {
                    id: uuid::Uuid::new_v4().to_string(),
                    timestamp_ms: now_ms,
                    certificate_id: cert.id.clone(),
                    agent_id,
                    event_type: AuditEventType::CertificateRevoked,
                    description: format!("Agent-wide revocation: {}", reason),
                    metadata: serde_json::json!({
                        "reason": reason,
                        "agent_id": agent_id,
                    }),
                })
                .await;
            }
        }

        Ok(count)
    }

    /// Get all audit events (for inspection/export).
    pub async fn get_audit_log(&self) -> Vec<AuditEvent> {
        self.audit_log.read().await.clone()
    }

    /// Get audit events for a specific certificate.
    pub async fn get_audit_for_certificate(&self, certificate_id: &str) -> Vec<AuditEvent> {
        self.audit_log
            .read()
            .await
            .iter()
            .filter(|e| e.certificate_id == certificate_id)
            .cloned()
            .collect()
    }

    /// Get audit events for a specific agent.
    pub async fn get_audit_for_agent(&self, agent_id: u64) -> Vec<AuditEvent> {
        self.audit_log
            .read()
            .await
            .iter()
            .filter(|e| e.agent_id == agent_id)
            .cloned()
            .collect()
    }

    /// Get count of active (non-revoked, non-expired) certificates.
    pub async fn active_certificate_count(&self) -> usize {
        let now_ms = now_millis();
        self.certificates
            .read()
            .await
            .values()
            .filter(|c| c.is_valid(now_ms))
            .count()
    }

    /// Record an audit event (internal helper).
    async fn record_audit(&self, event: AuditEvent) {
        self.audit_log.write().await.push(event);
    }
}

// ── Helpers ────────────────────────────────────────────────────────────

pub fn now_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

/// RFC 2104 HMAC-SHA256, built from `sha2::Sha256` (no `hmac` crate dependency
/// available in this workspace). The previous implementation computed
/// `SHA256(secret || message)`, a naive Merkle-Damgard concatenation that is
/// forgeable via length-extension; this uses the real ipad/opad construction.
fn compute_hmac(secret: &[u8], message: &str) -> String {
    use sha2::{Digest, Sha256};

    const BLOCK_SIZE: usize = 64; // SHA-256 block size in bytes

    // Keys longer than the block size are hashed down first; shorter keys are
    // zero-padded to the block size.
    let mut key_block = [0u8; BLOCK_SIZE];
    if secret.len() > BLOCK_SIZE {
        let hashed = Sha256::digest(secret);
        key_block[..hashed.len()].copy_from_slice(&hashed);
    } else {
        key_block[..secret.len()].copy_from_slice(secret);
    }

    let mut ipad = [0x36u8; BLOCK_SIZE];
    let mut opad = [0x5cu8; BLOCK_SIZE];
    for i in 0..BLOCK_SIZE {
        ipad[i] ^= key_block[i];
        opad[i] ^= key_block[i];
    }

    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update(message.as_bytes());
    let inner_digest = inner.finalize();

    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner_digest);
    let result = outer.finalize();

    // Manual hex encoding
    result.iter().map(|b| format!("{:02x}", b)).collect()
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    let mut difference = a.len() ^ b.len();
    for index in 0..a.len().max(b.len()) {
        difference |= usize::from(
            a.get(index).copied().unwrap_or(0) ^ b.get(index).copied().unwrap_or(0),
        );
    }
    difference == 0
}

// ── Tests ──────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn issue_and_verify_certificate() {
        let broker = ExecutionBroker::new(vec![0u8; 32]);
        let cert = broker
            .issue_certificate(CertificateRequest {
                agent_id: 1,
                task_key: "task-1".into(),
                requested_scope: CertificateScope::full_access(),
                justification: "test".into(),
            })
            .await
            .unwrap();

        assert!(cert.is_valid(now_millis()));
        assert!(cert.has_mutation_budget());
        assert_eq!(cert.agent_id, 1);

        // Verify should succeed
        broker.verify_tool(&cert.id, "read").await.unwrap();
    }

    #[tokio::test]
    async fn deny_unauthorized_tool() {
        let broker = ExecutionBroker::new(vec![0u8; 32]);
        let cert = broker
            .issue_certificate(CertificateRequest {
                agent_id: 1,
                task_key: "task-1".into(),
                requested_scope: CertificateScope::read_only(),
                justification: "test".into(),
            })
            .await
            .unwrap();

        // Write should be denied
        let result = broker.verify_tool(&cert.id, "write").await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn revoke_certificate() {
        let broker = ExecutionBroker::new(vec![0u8; 32]);
        let cert = broker
            .issue_certificate(CertificateRequest {
                agent_id: 1,
                task_key: "task-1".into(),
                requested_scope: CertificateScope::full_access(),
                justification: "test".into(),
            })
            .await
            .unwrap();

        broker.revoke(&cert.id, "task completed").await.unwrap();

        let result = broker.verify_tool(&cert.id, "read").await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn mutation_budget_enforced() {
        let broker = ExecutionBroker::new(vec![0u8; 32]);
        let cert = broker
            .issue_certificate(CertificateRequest {
                agent_id: 1,
                task_key: "task-1".into(),
                requested_scope: CertificateScope {
                    max_mutations: 2,
                    ..CertificateScope::full_access()
                },
                justification: "test".into(),
            })
            .await
            .unwrap();

        broker.record_mutation(&cert.id).await.unwrap();
        broker.record_mutation(&cert.id).await.unwrap();

        // Third mutation reservation should fail atomically.
        let result = broker.record_mutation(&cert.id).await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn audit_log_recorded() {
        let broker = ExecutionBroker::new(vec![0u8; 32]);
        let cert = broker
            .issue_certificate(CertificateRequest {
                agent_id: 1,
                task_key: "task-1".into(),
                requested_scope: CertificateScope::full_access(),
                justification: "test".into(),
            })
            .await
            .unwrap();

        broker.verify_tool(&cert.id, "read").await.unwrap();

        let audit = broker.get_audit_log().await;
        assert_eq!(audit.len(), 2); // issued + verified
        assert_eq!(audit[0].event_type, AuditEventType::CertificateIssued);
        assert_eq!(audit[1].event_type, AuditEventType::CertificateVerified);
    }

    #[tokio::test]
    async fn scope_check_helpers() {
        let scope = CertificateScope {
            filesystem: FilesystemScope {
                readable: vec!["/home/user".into()],
                writable: vec!["/home/user/project".into()],
                denied: vec!["/home/user/secrets".into()],
            },
            network: NetworkScope {
                blocked: false,
                allowed_hosts: vec!["api.example.com".into()],
                ..Default::default()
            },
            tools: ToolScope {
                allowed: vec!["read".into(), "write".into()],
                ..Default::default()
            },
            ..Default::default()
        };

        assert!(scope.can_read("/home/user/file.txt"));
        assert!(!scope.can_read("/etc/passwd"));
        assert!(scope.can_write("/home/user/project/main.rs"));
        assert!(!scope.can_write("/home/user/secrets/key.pem"));
        assert!(scope.can_use_tool("read"));
        assert!(!scope.can_use_tool("bash"));
        assert!(scope.can_reach("api.example.com"));
        assert!(!scope.can_reach("evil.com"));
    }

    #[test]
    fn filesystem_scope_rejects_traversal_prefix_and_symlink_escapes() {
        let root = tempfile::tempdir().expect("scope root");
        let inside = root.path().join("inside");
        let sibling = root.path().join("inside-sibling");
        let outside = tempfile::tempdir().expect("outside root");
        std::fs::create_dir_all(&inside).expect("inside directory");
        std::fs::create_dir_all(&sibling).expect("sibling directory");
        std::fs::write(inside.join("ok.txt"), "ok").expect("inside file");

        #[cfg(unix)]
        std::os::unix::fs::symlink(outside.path(), inside.join("escape")).expect("escape symlink");

        let scope = CertificateScope {
            filesystem: FilesystemScope {
                readable: vec![inside.to_string_lossy().into_owned()],
                writable: vec![inside.to_string_lossy().into_owned()],
                denied: vec![],
            },
            ..CertificateScope::default()
        };

        assert!(scope.can_read(inside.join("ok.txt").to_str().unwrap()));
        assert!(scope.can_write(inside.join("new/deep.txt").to_str().unwrap()));
        assert!(!scope.can_read(sibling.join("secret.txt").to_str().unwrap()));
        assert!(!scope.can_write(
            inside
                .join("nested/../../inside-sibling/secret.txt")
                .to_str()
                .unwrap()
        ));
        #[cfg(unix)]
        assert!(!scope.can_write(inside.join("escape/new.txt").to_str().unwrap()));
    }

    #[tokio::test]
    async fn read_only_certificate_allows_read_aliases_without_mutation_budget() {
        let broker = ExecutionBroker::new(vec![0u8; 32]);
        let mut scope = CertificateScope::read_only();
        scope
            .tools
            .allowed
            .extend(["read_file".into(), "file_view".into()]);
        let cert = broker
            .issue_certificate(CertificateRequest {
                agent_id: 1,
                task_key: "read-only".into(),
                requested_scope: scope,
                justification: "read aliases".into(),
            })
            .await
            .unwrap();

        broker
            .verify_tool(&cert.id, "read_file")
            .await
            .expect("read_file must not consume or require mutation budget");
        broker
            .verify_tool(&cert.id, "file_view")
            .await
            .expect("file_view must not consume or require mutation budget");
        broker
            .verify_filesystem_target(&cert.id, "Cargo.toml", false)
            .await
            .expect("read aliases share registry-derived filesystem scope checks");
        assert!(broker.verify_tool(&cert.id, "write_file").await.is_err());
    }

    #[test]
    fn network_scope_enforces_block_host_and_effective_port() {
        let blocked = CertificateScope::read_only();
        assert!(!blocked.can_reach_url("https://api.example.com/resource"));

        let scope = CertificateScope {
            network: NetworkScope {
                blocked: false,
                allowed_hosts: vec!["api.example.com".into()],
                allowed_ports: vec![443],
            },
            ..CertificateScope::default()
        };
        assert!(scope.can_reach_url("https://api.example.com/resource"));
        assert!(!scope.can_reach_url("https://evil.example/resource"));
        assert!(!scope.can_reach_url("http://api.example.com/resource"));
        assert!(!scope.can_reach_url("https://api.example.com:8443/resource"));
    }
}
