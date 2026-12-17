//! Durable metadata the admitted runtime checks before executing a compiled definition.

use crate::{
    semantic_manifest, semantic_manifest_digest, CompileError, CompileRequest, SemanticManifest,
    COMPILER_VERSION, MAX_GROUPS,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeSet;

/// Validation-policy member carrying the compiler's scope and execution contract.
pub const EXECUTION_CONTRACT_KEY: &str = "compiled_query";

/// Compiler-owned scope and execution requirements attached to an immutable draft.
///
/// This metadata identifies a compiled calculation. It grants neither approval nor access;
/// the runtime must revalidate the admitted principal, current policies and query approval.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompiledQueryContract {
    /// Exact compiler implementation that emitted the definition.
    pub compiler_version: String,
    /// Compilation scope and business question template, with canonical dimension ordering.
    ///
    /// Period and status values are stable placeholders. The runtime must substitute actual
    /// governed parameters when reconstructing a question for execution. Original bindings
    /// remain in the draft's parameters and request digest, not its immutable definition.
    pub request: CompileRequest,
    /// Full built-in semantic snapshot reviewed with this immutable definition.
    pub semantic_manifest: SemanticManifest,
    /// Digest of that snapshot, which must match the current built-in model.
    pub model_digest: String,
    /// Mandatory runtime gate, never a claim that a query instance is certified.
    pub query_instance_certification_required: bool,
    /// Required outer executor limit; a smaller limit can hide otherwise valid groups.
    pub required_execution_limit: usize,
}

impl CompiledQueryContract {
    pub(crate) fn for_request(request: &CompileRequest) -> Self {
        let mut request = request.clone();
        request.query.dimensions = request
            .query
            .dimensions
            .iter()
            .copied()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        request.query.recorded_from = "1970-01-01T00:00:00Z".into();
        request.query.recorded_to = "1970-01-02T00:00:00Z".into();
        request.query.status = request.query.status.map(|_| "bound_parameter".into());
        Self {
            compiler_version: COMPILER_VERSION.into(),
            request,
            semantic_manifest: semantic_manifest(),
            model_digest: semantic_manifest_digest(),
            query_instance_certification_required: true,
            required_execution_limit: MAX_GROUPS,
        }
    }
}

/// Select the complete compiled result bound without permitting caller truncation.
///
/// # Errors
/// Returns `compiler_execution_limit_required` for any explicit limit other than 500.
pub fn enforced_execution_limit(requested: Option<i64>) -> Result<i64, CompileError> {
    let required = MAX_GROUPS as i64;
    match requested {
        None => Ok(required),
        Some(limit) if limit == required => Ok(required),
        Some(_) => Err(CompileError::new(
            "compiler_execution_limit_required",
            "compiled queries require limit=500 or an omitted limit; partial group publication is forbidden",
        )),
    }
}

/// Read and validate compiled-query metadata from a complete registry validation policy.
///
/// # Errors
/// Returns `invalid_compiled_contract` when metadata is absent or malformed, its compiler
/// version, semantic snapshot/digest or execution limit is unsupported, or its stored request cannot be compiled.
pub fn compiled_contract(validation_policy: &Value) -> Result<CompiledQueryContract, CompileError> {
    let value = validation_policy
        .get(EXECUTION_CONTRACT_KEY)
        .ok_or_else(|| invalid_contract("compiled-query metadata is required"))?;
    let contract: CompiledQueryContract = serde_json::from_value(value.clone())
        .map_err(|error| invalid_contract(format!("malformed compiled-query metadata: {error}")))?;
    if contract.compiler_version != COMPILER_VERSION {
        return Err(invalid_contract(
            "compiled-query compiler version is unsupported",
        ));
    }
    if contract.semantic_manifest != semantic_manifest()
        || contract.model_digest != semantic_manifest_digest()
    {
        return Err(invalid_contract(
            "compiled-query semantic snapshot or digest does not match the current built-in model",
        ));
    }
    if !contract.query_instance_certification_required {
        return Err(invalid_contract(
            "compiled-query instance certification is required and cannot be disabled",
        ));
    }
    if contract.required_execution_limit != MAX_GROUPS {
        return Err(invalid_contract(
            "compiled-query execution limit must be 500",
        ));
    }
    crate::compile::validate(&contract.request)
        .map_err(|error| invalid_contract(format!("invalid compiled-query request: {error}")))?;
    Ok(contract)
}

fn invalid_contract(message: impl Into<String>) -> CompileError {
    CompileError::new("invalid_compiled_contract", message)
}
