//! Minimal, transport-neutral Company OS operation IR.
//!
//! A [`CompanyOpPlan`] is descriptive and carries no authority. Effectful
//! operations are admitted only when a host-minted [`CompanyOpAuthorityGrant`]
//! binds the exact plan, operation, input, principal, company, and effect.

use crate::extension::{canonical_input_digest, EffectClass};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeSet;
use uuid::Uuid;

pub const COMPANY_OP_SCHEMA: &str = "hsm.company_os.company_op.v1";
pub const COMPANY_OP_PLAN_SCHEMA: &str = "hsm.company_os.company_op_plan.v1";
pub const COMPANY_OP_AUTHORITY_SCHEMA: &str = "hsm.company_os.company_op_authority.v1";
pub const COMPANY_OP_RECEIPT_SCHEMA: &str = "hsm.company_os.company_op_receipt.v1";

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompanyOpKind {
    Simulate,
    Decide,
    Workflow,
    Verify,
    Execute,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CompanyOpVerification {
    pub verifier: String,
    pub expected: Value,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CompanyOp {
    pub schema: String,
    pub op_id: Uuid,
    pub kind: CompanyOpKind,
    pub capability: String,
    pub effect: EffectClass,
    pub input: Value,
    pub input_digest: String,
    #[serde(default)]
    pub depends_on: Vec<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verification: Option<CompanyOpVerification>,
}

impl CompanyOp {
    #[must_use]
    pub fn new(
        op_id: Uuid,
        kind: CompanyOpKind,
        capability: impl Into<String>,
        effect: EffectClass,
        input: Value,
    ) -> Self {
        let input_digest = canonical_input_digest(&input);
        Self {
            schema: COMPANY_OP_SCHEMA.into(),
            op_id,
            kind,
            capability: capability.into(),
            effect,
            input,
            input_digest,
            depends_on: Vec::new(),
            verification: None,
        }
    }

    pub fn validate(&self) -> Result<(), CompanyOpError> {
        if self.schema != COMPANY_OP_SCHEMA {
            return Err(invalid("schema", format!("expected {COMPANY_OP_SCHEMA}")));
        }
        validate_identifier("capability", &self.capability)?;
        if !self.input.is_object() {
            return Err(invalid("input", "must be a JSON object"));
        }
        if self.input_digest != canonical_input_digest(&self.input) {
            return Err(invalid("inputDigest", "does not match canonical input"));
        }
        if self.depends_on.len() > 64 {
            return Err(invalid(
                "dependsOn",
                "must contain at most 64 operation ids",
            ));
        }
        let mut dependencies = BTreeSet::new();
        for dependency in &self.depends_on {
            if *dependency == self.op_id {
                return Err(invalid("dependsOn", "an operation cannot depend on itself"));
            }
            if !dependencies.insert(*dependency) {
                return Err(invalid("dependsOn", "contains a duplicate operation id"));
            }
        }
        if matches!(
            self.kind,
            CompanyOpKind::Simulate | CompanyOpKind::Decide | CompanyOpKind::Verify
        ) && !self.effect.is_read_only()
        {
            return Err(invalid(
                "effect",
                "simulate, decide, and verify operations must be pure or read_only",
            ));
        }
        match (&self.kind, &self.verification) {
            (CompanyOpKind::Verify, Some(verification)) => {
                validate_identifier("verification.verifier", &verification.verifier)?;
                if !verification.expected.is_object() {
                    return Err(invalid("verification.expected", "must be a JSON object"));
                }
            }
            (CompanyOpKind::Verify, None) => {
                return Err(invalid("verification", "is required for verify operations"));
            }
            (_, Some(_)) => {
                return Err(invalid(
                    "verification",
                    "is allowed only on verify operations",
                ));
            }
            (_, None) => {}
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CompanyOpPlan {
    pub schema: String,
    pub plan_id: Uuid,
    pub company_id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<Uuid>,
    pub operations: Vec<CompanyOp>,
    pub digest: String,
}

impl CompanyOpPlan {
    pub fn validate(&self) -> Result<(), CompanyOpError> {
        if self.schema != COMPANY_OP_PLAN_SCHEMA {
            return Err(invalid(
                "schema",
                format!("expected {COMPANY_OP_PLAN_SCHEMA}"),
            ));
        }
        if self.operations.is_empty() || self.operations.len() > 64 {
            return Err(invalid("operations", "must contain 1..=64 operations"));
        }
        let mut prior = BTreeSet::new();
        for operation in &self.operations {
            operation.validate()?;
            if !prior.insert(operation.op_id) {
                return Err(invalid("operations", "contains a duplicate operation id"));
            }
            if operation
                .depends_on
                .iter()
                .any(|dependency| !prior.contains(dependency))
            {
                return Err(invalid(
                    "dependsOn",
                    "dependencies must refer to an earlier operation in the plan",
                ));
            }
        }
        let expected = self.canonical_digest()?;
        if self.digest != expected {
            return Err(invalid("digest", format!("expected {expected}")));
        }
        Ok(())
    }

    pub fn canonical_digest(&self) -> Result<String, CompanyOpError> {
        let mut value = serde_json::to_value(self)
            .map_err(|error| CompanyOpError::Serialization(error.to_string()))?;
        if let Value::Object(object) = &mut value {
            object.remove("digest");
        }
        Ok(canonical_input_digest(&value))
    }

    pub fn seal(mut self) -> Result<Self, CompanyOpError> {
        self.digest = self.canonical_digest()?;
        self.validate()?;
        Ok(self)
    }
}

/// Host-minted authority for one effectful operation. It is intentionally a
/// separate type rather than a field on [`CompanyOp`] or [`CompanyOpPlan`].
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CompanyOpAuthorityGrant {
    pub schema: String,
    pub grant_id: Uuid,
    pub company_id: Uuid,
    pub principal_id: String,
    pub plan_digest: String,
    pub op_id: Uuid,
    pub input_digest: String,
    pub effect: EffectClass,
    pub issued_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval_ref: Option<String>,
    pub digest: String,
}

impl CompanyOpAuthorityGrant {
    pub fn validate_for(
        &self,
        plan: &CompanyOpPlan,
        operation: &CompanyOp,
        principal_id: &str,
        now: DateTime<Utc>,
    ) -> Result<(), CompanyOpError> {
        if self.schema != COMPANY_OP_AUTHORITY_SCHEMA {
            return Err(invalid(
                "authority.schema",
                format!("expected {COMPANY_OP_AUTHORITY_SCHEMA}"),
            ));
        }
        validate_identifier("authority.principalId", &self.principal_id)?;
        if self.principal_id != principal_id
            || self.company_id != plan.company_id
            || self.plan_digest != plan.digest
            || self.op_id != operation.op_id
            || self.input_digest != operation.input_digest
            || self.effect != operation.effect
        {
            return Err(invalid(
                "authority",
                "grant does not bind the exact principal, plan, operation, input, company, and effect",
            ));
        }
        if self.issued_at > now || self.expires_at <= now || self.expires_at <= self.issued_at {
            return Err(invalid(
                "authority.expiresAt",
                "grant is not currently valid",
            ));
        }
        let expected = self.canonical_digest()?;
        if self.digest != expected {
            return Err(invalid("authority.digest", format!("expected {expected}")));
        }
        Ok(())
    }

    pub fn canonical_digest(&self) -> Result<String, CompanyOpError> {
        let mut value = serde_json::to_value(self)
            .map_err(|error| CompanyOpError::Serialization(error.to_string()))?;
        if let Value::Object(object) = &mut value {
            object.remove("digest");
        }
        Ok(canonical_input_digest(&value))
    }

    pub fn seal(mut self) -> Result<Self, CompanyOpError> {
        self.digest = self.canonical_digest()?;
        Ok(self)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompanyOpStatus {
    Succeeded,
    Failed,
    ReconciliationRequired,
    VerificationFailed,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CompanyOpReceipt {
    pub schema: String,
    pub receipt_id: Uuid,
    pub plan_digest: String,
    pub op_id: Uuid,
    pub kind: CompanyOpKind,
    pub status: CompanyOpStatus,
    pub output: Value,
    pub output_digest: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub authority_grant_digest: Option<String>,
    pub occurred_at: DateTime<Utc>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CompanyOpError {
    InvalidField { field: String, reason: String },
    Serialization(String),
}

impl std::fmt::Display for CompanyOpError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidField { field, reason } => write!(formatter, "{field}: {reason}"),
            Self::Serialization(reason) => write!(formatter, "serialization: {reason}"),
        }
    }
}

impl std::error::Error for CompanyOpError {}

fn invalid(field: impl Into<String>, reason: impl Into<String>) -> CompanyOpError {
    CompanyOpError::InvalidField {
        field: field.into(),
        reason: reason.into(),
    }
}

fn validate_identifier(field: &str, value: &str) -> Result<(), CompanyOpError> {
    if value.trim().is_empty()
        || value.len() > 256
        || value.chars().any(char::is_control)
        || !value.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-' | b':' | b'/')
        })
    {
        return Err(invalid(field, "must be a bounded portable identifier"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn plan() -> CompanyOpPlan {
        let execute = CompanyOp::new(
            Uuid::new_v4(),
            CompanyOpKind::Execute,
            "company.task.update",
            EffectClass::DatabaseMutation,
            json!({"taskId": Uuid::nil(), "state": "done"}),
        );
        let mut verify = CompanyOp::new(
            Uuid::new_v4(),
            CompanyOpKind::Verify,
            "company.task.read",
            EffectClass::ReadOnly,
            json!({"taskId": Uuid::nil()}),
        );
        verify.depends_on.push(execute.op_id);
        verify.verification = Some(CompanyOpVerification {
            verifier: "task_state_equals".into(),
            expected: json!({"state": "done"}),
        });
        CompanyOpPlan {
            schema: COMPANY_OP_PLAN_SCHEMA.into(),
            plan_id: Uuid::new_v4(),
            company_id: Uuid::new_v4(),
            task_id: Some(Uuid::nil()),
            operations: vec![execute, verify],
            digest: String::new(),
        }
        .seal()
        .unwrap()
    }

    #[test]
    fn plan_unifies_execution_and_verification_without_carrying_authority() {
        let value = plan();
        value.validate().unwrap();
        let encoded = serde_json::to_value(&value).unwrap();
        assert!(encoded.get("authority").is_none());
        assert_eq!(
            value.operations[1].depends_on,
            vec![value.operations[0].op_id]
        );
    }

    #[test]
    fn model_supplied_authority_fields_are_rejected() {
        let mut encoded = serde_json::to_value(&plan().operations[0]).unwrap();
        encoded["authority"] = json!({"granted": true});
        assert!(serde_json::from_value::<CompanyOp>(encoded).is_err());
    }

    #[test]
    fn grant_is_bound_to_the_exact_effectful_operation() {
        let value = plan();
        let operation = &value.operations[0];
        let now = Utc::now();
        let grant = CompanyOpAuthorityGrant {
            schema: COMPANY_OP_AUTHORITY_SCHEMA.into(),
            grant_id: Uuid::new_v4(),
            company_id: value.company_id,
            principal_id: "operator-1".into(),
            plan_digest: value.digest.clone(),
            op_id: operation.op_id,
            input_digest: operation.input_digest.clone(),
            effect: operation.effect,
            issued_at: now,
            expires_at: now + chrono::Duration::minutes(5),
            approval_ref: None,
            digest: String::new(),
        }
        .seal()
        .unwrap();
        grant
            .validate_for(&value, operation, "operator-1", now)
            .unwrap();

        let error = grant
            .validate_for(&value, &value.operations[1], "operator-1", now)
            .unwrap_err();
        assert!(error.to_string().contains("exact principal"));
    }
}
