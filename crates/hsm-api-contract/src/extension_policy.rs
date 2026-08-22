//! Deterministic, transport-neutral composition for constrained extension
//! policy advice.
//!
//! The host owns every authoritative decision. An extension may only abstain
//! or add a human-approval/denial restriction bound to the exact input digest.

use crate::extension::{canonical_input_digest, ApprovalMode, EffectClass, ExtensionResourceScope};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use uuid::Uuid;

pub const EXTENSION_POLICY_INPUT_SCHEMA: &str = "hsm.extension.policy_input.v1";
pub const EXTENSION_POLICY_ADVICE_SCHEMA: &str = "hsm.extension.policy_advice.v1";
pub const EXTENSION_POLICY_RESULT_SCHEMA: &str = "hsm.extension.policy_result.v1";
pub const EXTENSION_POLICY_CHALLENGE_SCHEMA: &str = "hsm.extension.policy_challenge.v1";
pub const EXTENSION_POLICY_AUTHORIZATION_SCHEMA: &str = "hsm.extension.policy_authorization.v1";

const MAX_POLICY_ADVICES: usize = 64;
const MAX_REASON_CODES: usize = 32;
const MAX_IDENTIFIER_BYTES: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthoritativePolicyDecision {
    Allow,
    RequireHumanApproval,
    Deny,
}

impl From<ApprovalMode> for AuthoritativePolicyDecision {
    fn from(mode: ApprovalMode) -> Self {
        match mode {
            ApprovalMode::Always => Self::RequireHumanApproval,
            ApprovalMode::PolicyControlled | ApprovalMode::Never => Self::Allow,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExtensionPolicyAdviceDecision {
    Abstain,
    RequireHumanApproval,
    Deny,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HumanPolicyDecision {
    NotRequired,
    Pending,
    Approved,
    Denied,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EffectivePolicyDecision {
    Allow,
    RequireHumanApproval,
    Deny,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExtensionPolicyInput {
    pub schema: String,
    pub company_id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<Uuid>,
    pub invocation_id: Uuid,
    pub operation_id: Uuid,
    pub extension_id: String,
    pub extension_version: String,
    pub capability: String,
    pub effect: EffectClass,
    pub resource: ExtensionResourceScope,
    pub idempotency_key_digest: String,
    pub effect_input_digest: String,
    pub prepared_effect_digest: String,
    pub effect_envelope_digest: String,
    pub tenant_policy_state_version: i64,
    pub tenant_policy_digest: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_authority_digest: Option<String>,
    pub core_decision: AuthoritativePolicyDecision,
    pub tenant_decision: AuthoritativePolicyDecision,
    pub extension_requirement: AuthoritativePolicyDecision,
    pub task_decision: AuthoritativePolicyDecision,
}

impl ExtensionPolicyInput {
    pub fn validate(&self) -> Result<(), ExtensionPolicyError> {
        require_schema("schema", &self.schema, EXTENSION_POLICY_INPUT_SCHEMA)?;
        validate_identifier("extensionId", &self.extension_id)?;
        validate_identifier("extensionVersion", &self.extension_version)?;
        validate_identifier("capability", &self.capability)?;
        for (field, digest) in [
            ("idempotencyKeyDigest", &self.idempotency_key_digest),
            ("effectInputDigest", &self.effect_input_digest),
            ("preparedEffectDigest", &self.prepared_effect_digest),
            ("effectEnvelopeDigest", &self.effect_envelope_digest),
            ("tenantPolicyDigest", &self.tenant_policy_digest),
        ] {
            validate_sha256(field, digest)?;
        }
        if self.tenant_policy_state_version < 1 {
            return Err(ExtensionPolicyError::InvalidField {
                field: "tenantPolicyStateVersion",
                reason: "must be a positive state version".into(),
            });
        }
        if let Some(digest) = self.task_authority_digest.as_deref() {
            validate_sha256("taskAuthorityDigest", digest)?;
        }
        self.resource
            .validate()
            .map_err(|error| ExtensionPolicyError::InvalidField {
                field: "resource",
                reason: error.to_string(),
            })
    }

    pub fn canonical_digest(&self) -> Result<String, ExtensionPolicyError> {
        self.validate()?;
        let value = serde_json::to_value(self).map_err(ExtensionPolicyError::Serialization)?;
        Ok(canonical_input_digest(&value))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExtensionPolicyAdvice {
    pub schema: String,
    pub policy_extension_id: String,
    pub policy_extension_version: String,
    pub input_digest: String,
    pub decision: ExtensionPolicyAdviceDecision,
    #[serde(default)]
    pub reason_codes: Vec<String>,
}

impl ExtensionPolicyAdvice {
    fn validate(&self, expected_input_digest: &str) -> Result<(), ExtensionPolicyError> {
        require_schema("schema", &self.schema, EXTENSION_POLICY_ADVICE_SCHEMA)?;
        validate_identifier("policyExtensionId", &self.policy_extension_id)?;
        validate_identifier("policyExtensionVersion", &self.policy_extension_version)?;
        validate_sha256("inputDigest", &self.input_digest)?;
        if self.input_digest != expected_input_digest {
            return Err(ExtensionPolicyError::InputDigestMismatch);
        }
        if self.reason_codes.len() > MAX_REASON_CODES {
            return Err(ExtensionPolicyError::TooManyReasonCodes);
        }
        match (self.decision, self.reason_codes.is_empty()) {
            (ExtensionPolicyAdviceDecision::Abstain, false) => {
                return Err(ExtensionPolicyError::InvalidField {
                    field: "reasonCodes",
                    reason: "must be empty when advice abstains".into(),
                });
            }
            (
                ExtensionPolicyAdviceDecision::RequireHumanApproval
                | ExtensionPolicyAdviceDecision::Deny,
                true,
            ) => {
                return Err(ExtensionPolicyError::InvalidField {
                    field: "reasonCodes",
                    reason: "must contain at least one reason for restrictive advice".into(),
                });
            }
            _ => {}
        }
        let mut reasons = BTreeSet::new();
        for reason in &self.reason_codes {
            validate_identifier("reasonCodes", reason)?;
            if !reasons.insert(reason.to_ascii_lowercase()) {
                return Err(ExtensionPolicyError::DuplicateReasonCode(reason.clone()));
            }
        }
        Ok(())
    }

    fn identity(&self) -> (&str, &str) {
        (&self.policy_extension_id, &self.policy_extension_version)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EffectiveExtensionPolicy {
    pub schema: String,
    pub decision: EffectivePolicyDecision,
    pub human_decision: HumanPolicyDecision,
    pub input_digest: String,
    pub advice_digest: String,
    pub contributors: Vec<String>,
    pub reason_codes: Vec<String>,
}

/// Host-composed preview returned before an extension supplies digest-bound
/// advice or a human signs the exact effect. This is not execution authority;
/// the database re-resolves every mutable source when the challenge is used.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExtensionPolicyChallenge {
    pub schema: String,
    pub challenge_id: Uuid,
    pub input_digest: String,
    pub approval_required: bool,
    pub expires_at: chrono::DateTime<chrono::Utc>,
}

/// Database-owned, short-lived permission to prepare one exact effect with
/// one exact composed allow result. Runtime may consume this value once; it
/// cannot supply or amend the policy digests carried by the authorization.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExtensionPolicyAuthorization {
    pub schema: String,
    pub authorization_id: Uuid,
    pub challenge_id: Uuid,
    pub input_digest: String,
    pub advice_digest: String,
    pub result_digest: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub human_approval_id: Option<Uuid>,
    pub expires_at: chrono::DateTime<chrono::Utc>,
}

/// Typed refusal returned when the exact effect remains valid but final policy
/// composition cannot issue execution authority without a bound human approval.
/// Transports expose this as `approval_required`, not as a generic host error.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExtensionPolicyApprovalRequired {
    pub code: String,
    pub challenge_id: Uuid,
    pub input_digest: String,
    pub advice_digest: String,
    pub expires_at: chrono::DateTime<chrono::Utc>,
}

/// Whether any host-authoritative source requires exact human approval.
/// Constrained extension advice can add another requirement later, but it can
/// never remove one represented here.
#[must_use]
pub fn authoritative_approval_required(input: &ExtensionPolicyInput) -> bool {
    [
        input.core_decision,
        input.tenant_decision,
        input.extension_requirement,
        input.task_decision,
    ]
    .into_iter()
    .any(|decision| decision == AuthoritativePolicyDecision::RequireHumanApproval)
}

pub fn compose_extension_policy(
    input: &ExtensionPolicyInput,
    human_decision: HumanPolicyDecision,
    advice: &[ExtensionPolicyAdvice],
) -> Result<EffectiveExtensionPolicy, ExtensionPolicyError> {
    let input_digest = input.canonical_digest()?;
    let (sorted_advice, advice_digest) = canonical_policy_advice(input, advice)?;

    let authoritative = [
        ("core", input.core_decision),
        ("tenant", input.tenant_decision),
        ("extension", input.extension_requirement),
        ("task", input.task_decision),
    ];
    let has_authoritative_deny = authoritative
        .iter()
        .any(|(_, decision)| *decision == AuthoritativePolicyDecision::Deny);
    let has_advice_deny = sorted_advice
        .iter()
        .any(|item| item.decision == ExtensionPolicyAdviceDecision::Deny);
    let approval_required = authoritative_approval_required(input)
        || sorted_advice
            .iter()
            .any(|item| item.decision == ExtensionPolicyAdviceDecision::RequireHumanApproval);

    let decision = if has_authoritative_deny
        || has_advice_deny
        || human_decision == HumanPolicyDecision::Denied
    {
        EffectivePolicyDecision::Deny
    } else if approval_required && human_decision != HumanPolicyDecision::Approved {
        EffectivePolicyDecision::RequireHumanApproval
    } else {
        EffectivePolicyDecision::Allow
    };

    let mut contributors = authoritative
        .iter()
        .filter(|(_, decision)| *decision != AuthoritativePolicyDecision::Allow)
        .map(|(source, _)| (*source).to_owned())
        .collect::<Vec<_>>();
    contributors.extend(sorted_advice.iter().map(|item| {
        format!(
            "policy:{}@{}",
            item.policy_extension_id, item.policy_extension_version
        )
    }));
    if human_decision != HumanPolicyDecision::NotRequired {
        contributors.push("human".into());
    }

    let reason_codes = sorted_advice
        .iter()
        .flat_map(|item| item.reason_codes.iter().cloned())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();

    Ok(EffectiveExtensionPolicy {
        schema: EXTENSION_POLICY_RESULT_SCHEMA.into(),
        decision,
        human_decision,
        input_digest,
        advice_digest,
        contributors,
        reason_codes,
    })
}

pub fn canonical_policy_advice(
    input: &ExtensionPolicyInput,
    advice: &[ExtensionPolicyAdvice],
) -> Result<(Vec<ExtensionPolicyAdvice>, String), ExtensionPolicyError> {
    if advice.len() > MAX_POLICY_ADVICES {
        return Err(ExtensionPolicyError::TooManyAdvices);
    }
    let input_digest = input.canonical_digest()?;
    let mut sorted_advice = advice.to_vec();
    sorted_advice.sort_by(|left, right| left.identity().cmp(&right.identity()));
    let mut identities = BTreeSet::new();
    for item in &sorted_advice {
        item.validate(&input_digest)?;
        let normalized_identity = format!(
            "{}@{}",
            item.policy_extension_id.to_ascii_lowercase(),
            item.policy_extension_version.to_ascii_lowercase()
        );
        if !identities.insert(normalized_identity.clone()) {
            return Err(ExtensionPolicyError::DuplicatePolicyExtension(
                normalized_identity,
            ));
        }
    }
    for item in &mut sorted_advice {
        item.reason_codes.sort();
    }
    let advice_value =
        serde_json::to_value(&sorted_advice).map_err(ExtensionPolicyError::Serialization)?;
    Ok((sorted_advice, canonical_input_digest(&advice_value)))
}

#[derive(Debug)]
pub enum ExtensionPolicyError {
    InvalidField { field: &'static str, reason: String },
    InputDigestMismatch,
    DuplicatePolicyExtension(String),
    DuplicateReasonCode(String),
    TooManyAdvices,
    TooManyReasonCodes,
    Serialization(serde_json::Error),
}

impl std::fmt::Display for ExtensionPolicyError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidField { field, reason } => write!(formatter, "{field}: {reason}"),
            Self::InputDigestMismatch => formatter.write_str("policy advice input digest mismatch"),
            Self::DuplicatePolicyExtension(identity) => {
                write!(formatter, "duplicate policy extension '{identity}'")
            }
            Self::DuplicateReasonCode(reason) => {
                write!(formatter, "duplicate reason code '{reason}'")
            }
            Self::TooManyAdvices => formatter.write_str("too many policy advices"),
            Self::TooManyReasonCodes => formatter.write_str("too many policy reason codes"),
            Self::Serialization(error) => write!(formatter, "policy serialization failed: {error}"),
        }
    }
}

impl std::error::Error for ExtensionPolicyError {}

fn require_schema(
    field: &'static str,
    actual: &str,
    expected: &'static str,
) -> Result<(), ExtensionPolicyError> {
    if actual == expected {
        Ok(())
    } else {
        Err(ExtensionPolicyError::InvalidField {
            field,
            reason: format!("expected {expected}"),
        })
    }
}

fn validate_identifier(field: &'static str, value: &str) -> Result<(), ExtensionPolicyError> {
    let valid = !value.is_empty()
        && value.len() <= MAX_IDENTIFIER_BYTES
        && value
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
        && value.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-' | b':' | b'/')
        });
    if valid {
        Ok(())
    } else {
        Err(ExtensionPolicyError::InvalidField {
            field,
            reason: "must contain 1..=256 safe ASCII identifier bytes".into(),
        })
    }
}

fn validate_sha256(field: &'static str, value: &str) -> Result<(), ExtensionPolicyError> {
    let valid = value
        .strip_prefix("sha256:")
        .is_some_and(|hex| hex.len() == 64 && hex.bytes().all(|byte| byte.is_ascii_hexdigit()));
    if valid {
        Ok(())
    } else {
        Err(ExtensionPolicyError::InvalidField {
            field,
            reason: "must be a sha256: digest with 64 hexadecimal digits".into(),
        })
    }
}
