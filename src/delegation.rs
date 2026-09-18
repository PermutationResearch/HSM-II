//! Delegation credential system — scoped, verifiable, chainable authority grants.
//!
//! Every agent action should be authorized by a [`DelegationCredential`] issued
//! (directly or transitively) by a human principal. The credential carries:
//!
//! - **Issuer / subject**: who granted authority and who received it
//! - **Scope**: typed ceiling on action tier, spend limit, resource constraints
//! - **Chain pointer**: `parent_id` links back to the issuing credential
//! - **Expiry**: TTL — credentials are short-lived by design
//! - **Signature**: HS256 JWT — verifiable without calling back to the issuer
//!
//! # Sub-delegation rule (monotonic scope reduction)
//!
//! A child credential scope must be a strict subset of its parent:
//! - `max_tier` ≤ parent's `max_tier`
//! - `spend_limit_usd` ≤ parent's limit (or parent has no limit)
//! - Every `ResourceConstraint` in the child is covered by some parent constraint
//!
//! Violating this at [`DelegationCredential::sub_delegate`] time returns
//! [`ChainError::ScopeEscalation`] — the credential is never issued.
//!
//! # Wire format
//!
//! [`SignedCredential::token`] is a standard HS256 JWT. Pass it in
//! `Authorization: Bearer <token>` headers or in A2A / MCP `credential` fields.
//! Any party with the shared secret can verify the signature independently.
//! The `parent_id` is verifiable by walking the chain of issued credentials.
//!
//! NOTE: this module is NOT the operative Company OS authorization path. The
//! live mechanisms are `EffectClass`/`ApprovalMode` (`crates/hsm-api-contract/src/extension.rs`),
//! `OperatorDisposition` (`crates/company-os-api/src/operator.rs`), the HITL
//! scheduler (`src/company_os/hitl_scheduler.rs`), and the worker kill switch
//! (`src/company_os/worker_kill_switch.rs`).

use std::fmt;
use std::time::{SystemTime, UNIX_EPOCH};

use jsonwebtoken::{decode, encode, Algorithm, DecodingKey, EncodingKey, Header, Validation};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

// ── ActionTier ────────────────────────────────────────────────────────────────

/// Tiered classification of agent actions by reversibility and impact.
///
/// Tiers form a total order: `ReadOnly < SoftWrite < HardWrite < Irreversible`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionTier {
    /// Queries, reads, computations — no state change.
    ReadOnly,
    /// Draft outputs, staging, reversible writes (e.g. pending recommendations).
    SoftWrite,
    /// Committed writes that can be undone within the rollback window (e.g. rebalance order).
    HardWrite,
    /// Regulatory filings, external broadcasts — cannot be recalled after execution.
    Irreversible,
}

impl fmt::Display for ActionTier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ReadOnly => write!(f, "read_only"),
            Self::SoftWrite => write!(f, "soft_write"),
            Self::HardWrite => write!(f, "hard_write"),
            Self::Irreversible => write!(f, "irreversible"),
        }
    }
}

// ── Error type ────────────────────────────────────────────────────────────────

#[derive(Debug, PartialEq, Eq)]
pub enum ChainError {
    /// A credential's `parent_id` does not match the preceding credential's `id`.
    BrokenChain,
    /// A child credential claims a scope that exceeds its parent's scope.
    ScopeEscalation,
    /// A child credential outlives its parent.
    ExpiryEscalation,
    /// The credential or one in the chain has expired.
    Expired,
    /// JWT signature verification failed.
    InvalidSignature(String),
    /// Chain is empty — at least one credential is required.
    EmptyChain,
}

impl fmt::Display for ChainError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BrokenChain => write!(f, "broken delegation chain: parent_id mismatch"),
            Self::ScopeEscalation => write!(f, "scope escalation: child scope exceeds parent"),
            Self::ExpiryEscalation => write!(f, "expiry escalation: child outlives parent"),
            Self::Expired => write!(f, "credential expired"),
            Self::InvalidSignature(msg) => write!(f, "invalid signature: {msg}"),
            Self::EmptyChain => write!(f, "empty credential chain"),
        }
    }
}

impl std::error::Error for ChainError {}

// ── Principal ─────────────────────────────────────────────────────────────────

/// The identity of an issuer or subject in a delegation credential.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Principal {
    Human {
        id: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        email: Option<String>,
    },
    Agent {
        agent_id: String,
    },
    Service {
        service_id: String,
    },
}

impl Principal {
    /// Compact string key used in JWT `iss` / `sub` standard claims.
    pub fn as_key(&self) -> String {
        match self {
            Self::Human { id, .. } => format!("human:{id}"),
            Self::Agent { agent_id } => format!("agent:{agent_id}"),
            Self::Service { service_id } => format!("service:{service_id}"),
        }
    }
}

impl fmt::Display for Principal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.as_key())
    }
}

// ── ResourceConstraint ────────────────────────────────────────────────────────

/// Constrains a credential to a specific resource type, optional resource id,
/// and set of permitted operations.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResourceConstraint {
    /// e.g. `"task"`, `"artifact"`, `"company"`, `"spend"`.
    pub resource_type: String,
    /// `None` = all resources of this type. `Some(id)` = one specific resource.
    pub resource_id: Option<String>,
    /// Operations permitted on this resource, e.g. `["read", "write", "delegate"]`.
    pub operations: Vec<String>,
}

impl ResourceConstraint {
    pub fn new(
        resource_type: impl Into<String>,
        operations: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        Self {
            resource_type: resource_type.into(),
            resource_id: None,
            operations: operations.into_iter().map(Into::into).collect(),
        }
    }

    pub fn on_resource(mut self, resource_id: impl Into<String>) -> Self {
        self.resource_id = Some(resource_id.into());
        self
    }

    /// Returns `true` if `self` is entirely covered by `parent`.
    ///
    /// Coverage rules:
    /// - `resource_type` must match exactly.
    /// - `resource_id`: parent `None` (wildcard) covers any child id.
    ///   Parent `Some(x)` only covers child `Some(x)` — not child `None` (which
    ///   would request broader access than the parent holds).
    /// - Every operation in `self.operations` must appear in `parent.operations`.
    pub fn is_covered_by(&self, parent: &Self) -> bool {
        if self.resource_type != parent.resource_type {
            return false;
        }

        let id_ok = match (&parent.resource_id, &self.resource_id) {
            (None, _) => true,            // parent wildcard covers everything
            (Some(p), Some(c)) => p == c, // same specific resource
            (Some(_), None) => false,     // child requests "all", parent only holds one
        };
        if !id_ok {
            return false;
        }

        // Every child operation must be present in parent
        self.operations
            .iter()
            .all(|op| parent.operations.contains(op))
    }
}

// ── GrantScope ────────────────────────────────────────────────────────────────

/// The authority conveyed by a delegation credential.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GrantScope {
    /// Ceiling on the action tier the subject may execute.
    pub max_tier: ActionTier,
    /// Maximum USD spend authorized. `None` = no spend limit.
    pub spend_limit_usd: Option<f64>,
    /// Resource-level constraints. Empty = no resource restrictions.
    pub resource_constraints: Vec<ResourceConstraint>,
}

impl GrantScope {
    /// Construct an unrestricted scope up to the given tier.
    pub fn up_to(tier: ActionTier) -> Self {
        Self {
            max_tier: tier,
            spend_limit_usd: None,
            resource_constraints: vec![],
        }
    }

    pub fn with_spend_limit(mut self, usd: f64) -> Self {
        self.spend_limit_usd = Some(usd);
        self
    }

    pub fn with_resource(mut self, rc: ResourceConstraint) -> Self {
        self.resource_constraints.push(rc);
        self
    }

    /// Returns `true` if every authority in `self` is contained within `parent`.
    ///
    /// This is the monotonic reduction rule for sub-delegation.
    /// Issuing a credential with a scope that fails this check is rejected.
    pub fn is_subset_of(&self, parent: &Self) -> bool {
        // 1. Tier ceiling must not exceed parent's
        if self.max_tier > parent.max_tier {
            return false;
        }

        // 2. Spend limit must not exceed parent's
        match (self.spend_limit_usd, parent.spend_limit_usd) {
            (Some(child), Some(par)) => {
                if child > par {
                    return false;
                }
            }
            // child has no limit, parent has a limit → child is claiming more than parent holds
            (None, Some(_)) => return false,
            // child has no limit, parent has no limit → OK
            // child has a limit, parent has no limit → child is more restricted → OK
            _ => {}
        }

        // 3. Every child resource constraint must be covered by some parent constraint.
        //    If parent has no constraints, it is unrestricted → all child constraints are covered.
        if parent.resource_constraints.is_empty() {
            return true;
        }
        self.resource_constraints.iter().all(|child_rc| {
            parent
                .resource_constraints
                .iter()
                .any(|p| child_rc.is_covered_by(p))
        })
    }
}

// ── DelegationCredential ──────────────────────────────────────────────────────

/// A scoped, verifiable authority grant from one principal to another.
///
/// Construct via [`DelegationCredential::issue`] (root grant from a human) or
/// [`DelegationCredential::sub_delegate`] (agent delegates a subset of its grant).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DelegationCredential {
    /// Unique credential identifier (UUID v4).
    pub id: String,
    /// Who granted this authority.
    pub issuer: Principal,
    /// Who received this authority.
    pub subject: Principal,
    /// What the subject is authorized to do.
    pub scope: GrantScope,
    pub expires_at_unix: u64,
    pub issued_at_unix: u64,
    /// `None` for root credentials. Points to the parent credential `id` for
    /// all sub-delegations, forming the chain back to a human grant.
    pub parent_id: Option<String>,
}

impl DelegationCredential {
    /// Issue a root credential from a human principal.
    ///
    /// `ttl_secs` is the credential lifetime. Sign with `secret` (HMAC-SHA256).
    pub fn issue(
        issuer: Principal,
        subject: Principal,
        scope: GrantScope,
        ttl_secs: u64,
        secret: &[u8],
    ) -> Result<SignedCredential, ChainError> {
        let now = now_unix();
        let cred = Self {
            id: Uuid::new_v4().to_string(),
            issuer,
            subject,
            scope,
            expires_at_unix: now + ttl_secs,
            issued_at_unix: now,
            parent_id: None,
        };
        cred.sign(secret)
    }

    /// Sub-delegate: create a child credential scoped ≤ parent's scope.
    ///
    /// Enforces:
    /// - `new_scope.is_subset_of(parent.credential.scope)` — scope cannot escalate
    /// - Child cannot outlive the parent
    /// - Parent must not be expired
    pub fn sub_delegate(
        parent: &SignedCredential,
        new_subject: Principal,
        new_scope: GrantScope,
        ttl_secs: u64,
        secret: &[u8],
    ) -> Result<SignedCredential, ChainError> {
        if parent.credential.is_expired() {
            return Err(ChainError::Expired);
        }
        if !new_scope.is_subset_of(&parent.credential.scope) {
            return Err(ChainError::ScopeEscalation);
        }
        let now = now_unix();
        let expires = (now + ttl_secs).min(parent.credential.expires_at_unix);
        let cred = Self {
            id: Uuid::new_v4().to_string(),
            issuer: parent.credential.subject.clone(),
            subject: new_subject,
            scope: new_scope,
            expires_at_unix: expires,
            issued_at_unix: now,
            parent_id: Some(parent.credential.id.clone()),
        };
        cred.sign(secret)
    }

    /// Returns `true` if this credential has passed its expiry time.
    pub fn is_expired(&self) -> bool {
        now_unix() >= self.expires_at_unix
    }

    /// Verify a chain of [`SignedCredential`]s decoded from JWT tokens.
    ///
    /// - `chain[0]` must be the root (human-issued, `parent_id == None`).
    /// - `chain[n]` is the leaf credential the acting agent presents.
    ///
    /// Returns the decoded credentials in order, or the first error encountered.
    pub fn verify_chain(
        tokens: &[&str],
        secret: &[u8],
    ) -> Result<Vec<DelegationCredential>, ChainError> {
        if tokens.is_empty() {
            return Err(ChainError::EmptyChain);
        }

        let mut decoded: Vec<DelegationCredential> = Vec::with_capacity(tokens.len());
        for token in tokens {
            let sc = SignedCredential::from_jwt(token, secret)?;
            decoded.push(sc.credential);
        }

        // Structural validation of the chain
        for i in 1..decoded.len() {
            let parent = &decoded[i - 1];
            let child = &decoded[i];

            // Chain pointer must match
            if child.parent_id.as_deref() != Some(parent.id.as_str()) {
                return Err(ChainError::BrokenChain);
            }

            // Scope must be monotonically decreasing
            if !child.scope.is_subset_of(&parent.scope) {
                return Err(ChainError::ScopeEscalation);
            }

            // Child cannot outlive parent
            if child.expires_at_unix > parent.expires_at_unix {
                return Err(ChainError::ExpiryEscalation);
            }
        }

        Ok(decoded)
    }

    fn sign(self, secret: &[u8]) -> Result<SignedCredential, ChainError> {
        let claims = JwtClaims::from_credential(&self);
        let token = encode(
            &Header::new(Algorithm::HS256),
            &claims,
            &EncodingKey::from_secret(secret),
        )
        .map_err(|e| ChainError::InvalidSignature(e.to_string()))?;
        Ok(SignedCredential {
            credential: self,
            token,
        })
    }
}

// ── SignedCredential ──────────────────────────────────────────────────────────

/// A [`DelegationCredential`] with its HS256-signed JWT token.
///
/// The `token` is the wire format — pass it in `Authorization: Bearer` headers
/// or in A2A / MCP `credential` fields. Receiving systems call [`Self::from_jwt`].
#[derive(Clone, Debug)]
pub struct SignedCredential {
    pub credential: DelegationCredential,
    /// The signed JWT string.
    pub token: String,
}

impl SignedCredential {
    /// Decode and verify a JWT token produced by [`DelegationCredential::issue`]
    /// or [`DelegationCredential::sub_delegate`].
    ///
    /// Returns `ChainError::Expired` if the credential's `exp` has passed.
    /// Returns `ChainError::InvalidSignature` if the signature is wrong.
    pub fn from_jwt(token: &str, secret: &[u8]) -> Result<Self, ChainError> {
        let mut validation = Validation::new(Algorithm::HS256);
        validation.validate_exp = true;
        // We set required claims explicitly — iss/sub are present but we don't
        // need the library to validate them against a known set.
        validation.set_required_spec_claims(&["exp", "iat", "jti"]);

        let data = decode::<JwtClaims>(token, &DecodingKey::from_secret(secret), &validation)
            .map_err(|e| {
                use jsonwebtoken::errors::ErrorKind;
                if matches!(e.kind(), ErrorKind::ExpiredSignature) {
                    ChainError::Expired
                } else {
                    ChainError::InvalidSignature(e.to_string())
                }
            })?;

        let credential = data.claims.into_credential();
        Ok(Self {
            credential,
            token: token.to_string(),
        })
    }
}

// ── JWT claims (internal serialization) ──────────────────────────────────────

#[derive(Debug, Serialize, Deserialize)]
struct JwtClaims {
    // Standard JWT claims
    jti: String,
    iss: String,
    sub: String,
    exp: u64,
    iat: u64,
    // HSM-specific claims
    hsm_issuer: Principal,
    hsm_subject: Principal,
    hsm_scope: GrantScope,
    #[serde(skip_serializing_if = "Option::is_none")]
    hsm_parent_id: Option<String>,
}

impl JwtClaims {
    fn from_credential(c: &DelegationCredential) -> Self {
        Self {
            jti: c.id.clone(),
            iss: c.issuer.as_key(),
            sub: c.subject.as_key(),
            exp: c.expires_at_unix,
            iat: c.issued_at_unix,
            hsm_issuer: c.issuer.clone(),
            hsm_subject: c.subject.clone(),
            hsm_scope: c.scope.clone(),
            hsm_parent_id: c.parent_id.clone(),
        }
    }

    fn into_credential(self) -> DelegationCredential {
        DelegationCredential {
            id: self.jti,
            issuer: self.hsm_issuer,
            subject: self.hsm_subject,
            scope: self.hsm_scope,
            expires_at_unix: self.exp,
            issued_at_unix: self.iat,
            parent_id: self.hsm_parent_id,
        }
    }
}

// ── helpers ───────────────────────────────────────────────────────────────────

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

// ── Tests ─────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    const SECRET: &[u8] = b"test-secret-32-bytes-long-enough!!";

    fn human(id: &str) -> Principal {
        Principal::Human {
            id: id.into(),
            email: None,
        }
    }

    fn agent(id: &str) -> Principal {
        Principal::Agent {
            agent_id: id.into(),
        }
    }

    fn full_scope() -> GrantScope {
        GrantScope::up_to(ActionTier::Irreversible)
    }

    fn soft_scope() -> GrantScope {
        GrantScope::up_to(ActionTier::SoftWrite)
    }

    // ── ResourceConstraint::is_covered_by ────────────────────────────────────

    #[test]
    fn resource_wildcard_covers_specific() {
        let parent = ResourceConstraint::new("task", ["read", "write"]);
        let child = ResourceConstraint::new("task", ["read"]).on_resource("task-123");
        assert!(child.is_covered_by(&parent));
    }

    #[test]
    fn resource_specific_does_not_cover_wildcard() {
        let parent = ResourceConstraint::new("task", ["read"]).on_resource("task-123");
        let child = ResourceConstraint::new("task", ["read"]); // child wants all tasks
        assert!(!child.is_covered_by(&parent));
    }

    #[test]
    fn resource_operation_escalation_rejected() {
        let parent = ResourceConstraint::new("task", ["read"]);
        let child = ResourceConstraint::new("task", ["read", "write"]);
        assert!(!child.is_covered_by(&parent));
    }

    #[test]
    fn resource_different_type_not_covered() {
        let parent = ResourceConstraint::new("task", ["read"]);
        let child = ResourceConstraint::new("artifact", ["read"]);
        assert!(!child.is_covered_by(&parent));
    }

    // ── GrantScope::is_subset_of ─────────────────────────────────────────────

    #[test]
    fn scope_tier_escalation_rejected() {
        let parent = soft_scope();
        let child = GrantScope::up_to(ActionTier::HardWrite);
        assert!(!child.is_subset_of(&parent));
    }

    #[test]
    fn scope_same_tier_is_subset() {
        let parent = soft_scope();
        let child = soft_scope();
        assert!(child.is_subset_of(&parent));
    }

    #[test]
    fn scope_spend_escalation_rejected() {
        let parent = GrantScope::up_to(ActionTier::SoftWrite).with_spend_limit(100.0);
        let child = GrantScope::up_to(ActionTier::SoftWrite).with_spend_limit(200.0);
        assert!(!child.is_subset_of(&parent));
    }

    #[test]
    fn scope_no_limit_child_under_limited_parent_rejected() {
        let parent = GrantScope::up_to(ActionTier::SoftWrite).with_spend_limit(100.0);
        let child = GrantScope::up_to(ActionTier::SoftWrite); // no limit — claims more than parent
        assert!(!child.is_subset_of(&parent));
    }

    #[test]
    fn scope_unrestricted_parent_covers_anything() {
        let parent = full_scope();
        let child = GrantScope::up_to(ActionTier::SoftWrite)
            .with_spend_limit(50.0)
            .with_resource(ResourceConstraint::new("task", ["read"]));
        assert!(child.is_subset_of(&parent));
    }

    // ── Issue + JWT round-trip ────────────────────────────────────────────────

    #[test]
    fn issue_and_from_jwt_roundtrip() {
        let signed = DelegationCredential::issue(
            human("alice"),
            agent("research_agent"),
            soft_scope(),
            3600,
            SECRET,
        )
        .unwrap();

        let decoded = SignedCredential::from_jwt(&signed.token, SECRET).unwrap();
        assert_eq!(decoded.credential.id, signed.credential.id);
        assert_eq!(decoded.credential.issuer, signed.credential.issuer);
        assert_eq!(decoded.credential.subject, signed.credential.subject);
        assert_eq!(decoded.credential.scope.max_tier, ActionTier::SoftWrite);
        assert!(decoded.credential.parent_id.is_none());
    }

    #[test]
    fn wrong_secret_rejected() {
        let signed = DelegationCredential::issue(
            human("alice"),
            agent("research_agent"),
            soft_scope(),
            3600,
            SECRET,
        )
        .unwrap();

        let result = SignedCredential::from_jwt(&signed.token, b"wrong-secret-!!!!");
        assert!(matches!(result, Err(ChainError::InvalidSignature(_))));
    }

    // ── Sub-delegation ────────────────────────────────────────────────────────

    #[test]
    fn sub_delegate_valid_chain() {
        let root = DelegationCredential::issue(
            human("alice"),
            agent("supervisor"),
            full_scope(),
            3600,
            SECRET,
        )
        .unwrap();

        let child = DelegationCredential::sub_delegate(
            &root,
            agent("research_agent"),
            soft_scope(),
            1800,
            SECRET,
        )
        .unwrap();

        assert_eq!(
            child.credential.parent_id.as_deref(),
            Some(root.credential.id.as_str())
        );
        assert!(child.credential.expires_at_unix <= root.credential.expires_at_unix);
    }

    #[test]
    fn sub_delegate_scope_escalation_rejected() {
        let root = DelegationCredential::issue(
            human("alice"),
            agent("supervisor"),
            soft_scope(),
            3600,
            SECRET,
        )
        .unwrap();

        let result = DelegationCredential::sub_delegate(
            &root,
            agent("bad_agent"),
            GrantScope::up_to(ActionTier::HardWrite), // escalation
            1800,
            SECRET,
        );
        assert_eq!(result.unwrap_err(), ChainError::ScopeEscalation);
    }

    #[test]
    fn sub_delegate_spend_escalation_rejected() {
        let root = DelegationCredential::issue(
            human("alice"),
            agent("supervisor"),
            GrantScope::up_to(ActionTier::SoftWrite).with_spend_limit(100.0),
            3600,
            SECRET,
        )
        .unwrap();

        let result = DelegationCredential::sub_delegate(
            &root,
            agent("bad_agent"),
            GrantScope::up_to(ActionTier::SoftWrite).with_spend_limit(200.0),
            1800,
            SECRET,
        );
        assert_eq!(result.unwrap_err(), ChainError::ScopeEscalation);
    }

    // ── Chain verification ────────────────────────────────────────────────────

    #[test]
    fn verify_chain_three_hops() {
        let root = DelegationCredential::issue(
            human("alice"),
            agent("supervisor"),
            full_scope(),
            3600,
            SECRET,
        )
        .unwrap();

        let mid = DelegationCredential::sub_delegate(
            &root,
            agent("coordinator"),
            GrantScope::up_to(ActionTier::HardWrite),
            1800,
            SECRET,
        )
        .unwrap();

        let leaf = DelegationCredential::sub_delegate(
            &mid,
            agent("research_agent"),
            soft_scope(),
            900,
            SECRET,
        )
        .unwrap();

        let chain = DelegationCredential::verify_chain(
            &[root.token.as_str(), mid.token.as_str(), leaf.token.as_str()],
            SECRET,
        )
        .unwrap();

        assert_eq!(chain.len(), 3);
        assert!(chain[0].parent_id.is_none());
        assert_eq!(chain[1].parent_id.as_deref(), Some(chain[0].id.as_str()));
        assert_eq!(chain[2].parent_id.as_deref(), Some(chain[1].id.as_str()));
        assert_eq!(chain[2].scope.max_tier, ActionTier::SoftWrite);
    }

    #[test]
    fn verify_chain_detects_broken_pointer() {
        let root = DelegationCredential::issue(
            human("alice"),
            agent("supervisor"),
            full_scope(),
            3600,
            SECRET,
        )
        .unwrap();

        // Issue a second root (no parent_id) and try to pass it as a child
        let unrelated = DelegationCredential::issue(
            human("alice"),
            agent("research_agent"),
            soft_scope(),
            3600,
            SECRET,
        )
        .unwrap();

        let result = DelegationCredential::verify_chain(
            &[root.token.as_str(), unrelated.token.as_str()],
            SECRET,
        );
        assert_eq!(result.unwrap_err(), ChainError::BrokenChain);
    }

    #[test]
    fn verify_chain_empty_returns_error() {
        let result = DelegationCredential::verify_chain(&[], SECRET);
        assert_eq!(result.unwrap_err(), ChainError::EmptyChain);
    }

    #[test]
    fn principal_key_format() {
        assert_eq!(human("alice").as_key(), "human:alice");
        assert_eq!(agent("research_agent").as_key(), "agent:research_agent");
        assert_eq!(
            Principal::Service {
                service_id: "stripe".into()
            }
            .as_key(),
            "service:stripe"
        );
    }
}
