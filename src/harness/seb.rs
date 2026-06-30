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
                denied: vec![],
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
        if self.filesystem.denied.iter().any(|d| path.starts_with(d)) {
            return false;
        }
        self.filesystem.readable.iter().any(|r| path.starts_with(r))
    }

    /// Check if a specific filesystem path is writable.
    pub fn can_write(&self, path: &str) -> bool {
        if self.filesystem.denied.iter().any(|d| path.starts_with(d)) {
            return false;
        }
        self.filesystem.writable.iter().any(|w| path.starts_with(w))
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
        if self.network.blocked && self.network.allowed_hosts.is_empty() {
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

    /// Verify a certificate is valid for a specific action.
    /// Returns Ok(()) if allowed, Err with reason if denied.
    pub async fn verify(
        &self,
        certificate_id: &str,
        action: &str,
        target: Option<&str>,
    ) -> anyhow::Result<()> {
        let now_ms = now_millis();
        let certs = self.certificates.read().await;

        let cert = certs
            .get(certificate_id)
            .ok_or_else(|| anyhow::anyhow!("Certificate {} not found", certificate_id))?;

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

        // Check mutation budget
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

        // Check filesystem permission (if target is a path)
        if let Some(path) = target {
            if action == "write" || action == "edit" {
                if !cert.scope.can_write(path) {
                    self.record_audit(AuditEvent {
                        id: uuid::Uuid::new_v4().to_string(),
                        timestamp_ms: now_ms,
                        certificate_id: certificate_id.to_string(),
                        agent_id: cert.agent_id,
                        event_type: AuditEventType::ScopeViolation,
                        description: format!("Write to '{}' not in scope", path),
                        metadata: serde_json::json!({
                            "path": path,
                        }),
                    })
                    .await;
                    return Err(anyhow::anyhow!(
                        "Write to '{}' not permitted by certificate {}",
                        path,
                        certificate_id
                    ));
                }
            }
            if action == "read" {
                if !cert.scope.can_read(path) {
                    self.record_audit(AuditEvent {
                        id: uuid::Uuid::new_v4().to_string(),
                        timestamp_ms: now_ms,
                        certificate_id: certificate_id.to_string(),
                        agent_id: cert.agent_id,
                        event_type: AuditEventType::ScopeViolation,
                        description: format!("Read from '{}' not in scope", path),
                        metadata: serde_json::json!({
                            "path": path,
                        }),
                    })
                    .await;
                    return Err(anyhow::anyhow!(
                        "Read from '{}' not permitted by certificate {}",
                        path,
                        certificate_id
                    ));
                }
            }
        }

        // Record successful verification
        self.record_audit(AuditEvent {
            id: uuid::Uuid::new_v4().to_string(),
            timestamp_ms: now_ms,
            certificate_id: certificate_id.to_string(),
            agent_id: cert.agent_id,
            event_type: AuditEventType::CertificateVerified,
            description: format!("Verified '{}' on {:?}", action, target),
            metadata: serde_json::json!({
                "action": action,
                "target": target,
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

fn compute_hmac(secret: &[u8], message: &str) -> String {
    use sha2::{Digest, Sha256};
    // Simple keyed hash: SHA256(secret || message)
    let mut hasher = Sha256::new();
    hasher.update(secret);
    hasher.update(message.as_bytes());
    let result = hasher.finalize();
    // Manual hex encoding
    result.iter().map(|b| format!("{:02x}", b)).collect()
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
        broker
            .verify(&cert.id, "read", Some("/tmp/test.txt"))
            .await
            .unwrap();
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
        let result = broker
            .verify(&cert.id, "write", Some("/tmp/test.txt"))
            .await;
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

        let result = broker.verify(&cert.id, "read", Some("/tmp/test.txt")).await;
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

        // Third mutation should fail
        let result = broker
            .verify(&cert.id, "write", Some("/tmp/test.txt"))
            .await;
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

        broker
            .verify(&cert.id, "read", Some("/tmp/test.txt"))
            .await
            .unwrap();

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
}
