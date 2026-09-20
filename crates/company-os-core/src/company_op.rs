//! Fused CompanyOp execution with host authority kept out of the proposal.

use chrono::{DateTime, Utc};
use hsm_api_contract::{
    canonical_input_digest, CompanyOp, CompanyOpAuthorityGrant, CompanyOpPlan, CompanyOpReceipt,
    CompanyOpStatus, COMPANY_OP_RECEIPT_SCHEMA,
};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

/// One adapter invocation result. The adapter must classify ambiguous effects
/// as `ReconciliationRequired`; the orchestrator never retries them.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CompanyOpExecution {
    pub status: CompanyOpStatus,
    pub output: Value,
}

/// Adapter at the CompanyOp execution seam. One fused request can use a
/// single adapter instance while authorization and receipts remain per-op.
pub trait CompanyOpExecutor {
    fn execute(&mut self, operation: &CompanyOp) -> Result<CompanyOpExecution, String>;
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FusedCompanyOpOutcome {
    pub plan_digest: String,
    pub receipts: Vec<CompanyOpReceipt>,
    pub completed: bool,
    pub reconciliation_required: bool,
}

/// Validate every effectful operation's authority before executing the first
/// effect, then execute the already-topological plan exactly once per op.
/// Verification operations remain distinct read-only receipts even though the
/// caller saves a model/tool round trip by submitting one plan.
pub fn execute_fused_company_ops(
    plan: &CompanyOpPlan,
    principal_id: &str,
    grants: &[CompanyOpAuthorityGrant],
    now: DateTime<Utc>,
    executor: &mut dyn CompanyOpExecutor,
) -> Result<FusedCompanyOpOutcome, String> {
    plan.validate().map_err(|error| error.to_string())?;
    if principal_id.trim().is_empty() {
        return Err("CompanyOp principal must not be blank".into());
    }

    let mut grants_by_op = BTreeMap::new();
    for grant in grants {
        if grants_by_op.insert(grant.op_id, grant).is_some() {
            return Err(format!(
                "multiple authority grants supplied for CompanyOp {}",
                grant.op_id
            ));
        }
    }

    let effectful: BTreeSet<_> = plan
        .operations
        .iter()
        .filter(|operation| !operation.effect.is_read_only())
        .map(|operation| operation.op_id)
        .collect();
    for operation in plan
        .operations
        .iter()
        .filter(|operation| !operation.effect.is_read_only())
    {
        grants_by_op
            .get(&operation.op_id)
            .ok_or_else(|| {
                format!(
                    "effectful CompanyOp {} has no separately minted authority grant",
                    operation.op_id
                )
            })?
            .validate_for(plan, operation, principal_id, now)
            .map_err(|error| error.to_string())?;
    }
    if let Some(unexpected) = grants_by_op.keys().find(|op_id| !effectful.contains(op_id)) {
        return Err(format!(
            "authority grant for non-effectful or unknown CompanyOp {unexpected} is not accepted"
        ));
    }

    let mut receipts = Vec::with_capacity(plan.operations.len());
    let mut successful = BTreeSet::new();
    let mut reconciliation_required = false;
    for operation in &plan.operations {
        if operation
            .depends_on
            .iter()
            .any(|dependency| !successful.contains(dependency))
        {
            let output = json!({
                "reason": "dependency_not_successful",
                "dependencies": operation.depends_on,
            });
            receipts.push(receipt(
                plan,
                operation,
                CompanyOpStatus::Failed,
                output,
                grants_by_op
                    .get(&operation.op_id)
                    .map(|grant| grant.digest.clone()),
                now,
            ));
            continue;
        }

        let execution = match executor.execute(operation) {
            Ok(execution) if execution.output.is_object() => execution,
            Ok(_) => CompanyOpExecution {
                status: if operation.effect.is_read_only() {
                    CompanyOpStatus::Failed
                } else {
                    CompanyOpStatus::ReconciliationRequired
                },
                output: json!({
                    "reason": "adapter_contract_violation",
                    "message": "adapter returned a non-object output",
                }),
            },
            Err(error) => CompanyOpExecution {
                // An adapter error does not prove an external effect did not
                // happen. Effectful errors therefore become reconciliation
                // evidence, never retry advice.
                status: if operation.effect.is_read_only() {
                    CompanyOpStatus::Failed
                } else {
                    CompanyOpStatus::ReconciliationRequired
                },
                output: json!({
                    "reason": "adapter_error",
                    "message": error,
                }),
            },
        };
        if execution.status == CompanyOpStatus::ReconciliationRequired {
            reconciliation_required = true;
        }
        if execution.status == CompanyOpStatus::Succeeded {
            successful.insert(operation.op_id);
        }
        receipts.push(receipt(
            plan,
            operation,
            execution.status,
            execution.output,
            grants_by_op
                .get(&operation.op_id)
                .map(|grant| grant.digest.clone()),
            now,
        ));
        if reconciliation_required {
            break;
        }
    }

    let completed = receipts.len() == plan.operations.len()
        && receipts
            .iter()
            .all(|receipt| receipt.status == CompanyOpStatus::Succeeded);
    Ok(FusedCompanyOpOutcome {
        plan_digest: plan.digest.clone(),
        receipts,
        completed,
        reconciliation_required,
    })
}

fn receipt(
    plan: &CompanyOpPlan,
    operation: &CompanyOp,
    status: CompanyOpStatus,
    output: Value,
    authority_grant_digest: Option<String>,
    occurred_at: DateTime<Utc>,
) -> CompanyOpReceipt {
    CompanyOpReceipt {
        schema: COMPANY_OP_RECEIPT_SCHEMA.into(),
        receipt_id: Uuid::new_v4(),
        plan_digest: plan.digest.clone(),
        op_id: operation.op_id,
        kind: operation.kind,
        status,
        output_digest: canonical_input_digest(&output),
        output,
        authority_grant_digest,
        occurred_at,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hsm_api_contract::{
        CompanyOpKind, CompanyOpVerification, EffectClass, COMPANY_OP_AUTHORITY_SCHEMA,
        COMPANY_OP_PLAN_SCHEMA,
    };

    fn fused_plan() -> CompanyOpPlan {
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

    fn grant(plan: &CompanyOpPlan, now: DateTime<Utc>) -> CompanyOpAuthorityGrant {
        let operation = &plan.operations[0];
        CompanyOpAuthorityGrant {
            schema: COMPANY_OP_AUTHORITY_SCHEMA.into(),
            grant_id: Uuid::new_v4(),
            company_id: plan.company_id,
            principal_id: "operator-1".into(),
            plan_digest: plan.digest.clone(),
            op_id: operation.op_id,
            input_digest: operation.input_digest.clone(),
            effect: operation.effect,
            issued_at: now,
            expires_at: now + chrono::Duration::minutes(5),
            approval_ref: Some("approval-7".into()),
            digest: String::new(),
        }
        .seal()
        .unwrap()
    }

    #[derive(Default)]
    struct RecordingExecutor {
        calls: Vec<CompanyOpKind>,
        fail_verification: bool,
    }

    impl CompanyOpExecutor for RecordingExecutor {
        fn execute(&mut self, operation: &CompanyOp) -> Result<CompanyOpExecution, String> {
            self.calls.push(operation.kind);
            let status = if operation.kind == CompanyOpKind::Verify && self.fail_verification {
                CompanyOpStatus::VerificationFailed
            } else {
                CompanyOpStatus::Succeeded
            };
            Ok(CompanyOpExecution {
                status,
                output: json!({"observed": "done"}),
            })
        }
    }

    #[test]
    fn fused_mutation_and_verification_keep_separate_receipts_and_authority() {
        let plan = fused_plan();
        let now = Utc::now();
        let authority = grant(&plan, now);
        let mut executor = RecordingExecutor::default();
        let outcome = execute_fused_company_ops(
            &plan,
            "operator-1",
            &[authority.clone()],
            now,
            &mut executor,
        )
        .unwrap();

        assert!(outcome.completed);
        assert_eq!(
            executor.calls,
            vec![CompanyOpKind::Execute, CompanyOpKind::Verify]
        );
        assert_eq!(outcome.receipts.len(), 2);
        assert_eq!(
            outcome.receipts[0].authority_grant_digest.as_deref(),
            Some(authority.digest.as_str())
        );
        assert!(outcome.receipts[1].authority_grant_digest.is_none());
    }

    #[test]
    fn all_authority_is_preflighted_before_the_first_effect() {
        let plan = fused_plan();
        let mut executor = RecordingExecutor::default();
        let error = execute_fused_company_ops(&plan, "operator-1", &[], Utc::now(), &mut executor)
            .unwrap_err();
        assert!(error.contains("no separately minted authority"));
        assert!(executor.calls.is_empty());
    }

    #[test]
    fn verification_failure_never_rewrites_the_mutation_receipt() {
        let plan = fused_plan();
        let now = Utc::now();
        let mut executor = RecordingExecutor {
            fail_verification: true,
            ..RecordingExecutor::default()
        };
        let outcome = execute_fused_company_ops(
            &plan,
            "operator-1",
            &[grant(&plan, now)],
            now,
            &mut executor,
        )
        .unwrap();
        assert!(!outcome.completed);
        assert_eq!(outcome.receipts[0].status, CompanyOpStatus::Succeeded);
        assert_eq!(
            outcome.receipts[1].status,
            CompanyOpStatus::VerificationFailed
        );
    }

    #[test]
    fn effectful_adapter_errors_become_reconciliation_receipts_not_retryable_errors() {
        struct AmbiguousExecutor;
        impl CompanyOpExecutor for AmbiguousExecutor {
            fn execute(&mut self, _operation: &CompanyOp) -> Result<CompanyOpExecution, String> {
                Err("connection dropped after dispatch".into())
            }
        }

        let plan = fused_plan();
        let now = Utc::now();
        let mut executor = AmbiguousExecutor;
        let outcome = execute_fused_company_ops(
            &plan,
            "operator-1",
            &[grant(&plan, now)],
            now,
            &mut executor,
        )
        .unwrap();

        assert!(outcome.reconciliation_required);
        assert!(!outcome.completed);
        assert_eq!(outcome.receipts.len(), 1);
        assert_eq!(
            outcome.receipts[0].status,
            CompanyOpStatus::ReconciliationRequired
        );
        assert_eq!(outcome.receipts[0].output["reason"], "adapter_error");
    }
}
