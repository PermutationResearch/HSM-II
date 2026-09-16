//! The non-LLM governance boundary for Company OS intelligence.
//!
//! This module is deliberately transport-independent.  It models the order in which a
//! regulated question becomes eligible for a model explanation:
//!
//! 1. resolve a canonical tenant/principal identity;
//! 2. enforce the identity's permission scope;
//! 3. bind the request to the approved ontology and definitions;
//! 4. prefer an existing deterministic query;
//! 5. only when explicitly enabled, validate a generated read-only SQL plan;
//! 6. establish a result with integrity, semantic, freshness, and reconciliation evidence;
//! 7. project only that established evidence to the model.
//!
//! The type transitions are intentionally one-way.  There is no method that lets an
//! [`IdentityContext`] retrieve data, and the model-facing projection contains no SQL,
//! credentials, permission tokens, or private reasoning.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use uuid::Uuid;

pub const PIPELINE_SCHEMA: &str = "hsm.company_os.governed_intelligence.pipeline.v1";
pub const EXPLANATION_SCHEMA: &str = "hsm.company_os.governed_intelligence.explanation.v1";
const DEFAULT_MAX_SQL_BYTES: usize = 256 * 1024;

fn digest_json(value: &Value) -> String {
    let bytes = serde_json::to_vec(value).expect("serde_json::Value is serializable");
    format!("sha256:{:x}", Sha256::digest(bytes))
}

fn valid_digest(value: &str) -> bool {
    let value = value.trim();
    value.len() == 71
        && value.starts_with("sha256:")
        && value[7..].bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn non_empty(value: &str) -> bool {
    !value.trim().is_empty()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PipelineError {
    MissingIdentity(&'static str),
    InvalidIdentity(&'static str),
    MissingPermission(&'static str),
    MissingOntology(&'static str),
    InvalidOntology(String),
    NoQueryPlan,
    GeneratedSqlDisabled,
    InvalidGeneratedSql(String),
    InvalidApprovedSql(String),
    InvalidResult(String),
}

impl fmt::Display for PipelineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingIdentity(field) => write!(f, "identity requires {field}"),
            Self::InvalidIdentity(field) => write!(f, "identity has invalid {field}"),
            Self::MissingPermission(field) => write!(f, "permission scope requires {field}"),
            Self::MissingOntology(field) => write!(f, "ontology requires {field}"),
            Self::InvalidOntology(reason) => write!(f, "invalid ontology: {reason}"),
            Self::NoQueryPlan => write!(f, "no deterministic or permitted generated query plan"),
            Self::GeneratedSqlDisabled => write!(f, "generated SQL is disabled by policy"),
            Self::InvalidGeneratedSql(reason) => write!(f, "invalid generated SQL: {reason}"),
            Self::InvalidApprovedSql(reason) => write!(f, "invalid approved SQL: {reason}"),
            Self::InvalidResult(reason) => write!(f, "invalid established result: {reason}"),
        }
    }
}

impl std::error::Error for PipelineError {}

/// Canonical identity resolved by the Company OS admission layer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IdentityContext {
    pub company_id: Uuid,
    pub principal: String,
    pub identity_ref: String,
    pub identity_digest: String,
}

impl IdentityContext {
    pub fn resolve(
        company_id: Uuid,
        principal: impl Into<String>,
        identity_ref: impl Into<String>,
    ) -> Result<Self, PipelineError> {
        let principal = principal.into();
        let identity_ref = identity_ref.into();
        if company_id.is_nil() {
            return Err(PipelineError::InvalidIdentity("company_id"));
        }
        if !non_empty(&principal) {
            return Err(PipelineError::MissingIdentity("principal"));
        }
        if !non_empty(&identity_ref) {
            return Err(PipelineError::MissingIdentity("identity_ref"));
        }
        let identity_digest = digest_json(&serde_json::json!({
            "company_id": company_id,
            "principal": principal.trim(),
            "identity_ref": identity_ref.trim(),
        }));
        Ok(Self {
            company_id,
            principal: principal.trim().to_string(),
            identity_ref: identity_ref.trim().to_string(),
            identity_digest,
        })
    }

    /// Permission enforcement is the first operation available after identity resolution.
    pub fn enforce_permissions(
        self,
        permissions: PermissionScope,
    ) -> Result<AuthorizedIdentity, PipelineError> {
        permissions.validate()?;
        Ok(AuthorizedIdentity {
            identity: self,
            permissions,
        })
    }
}

/// The permission envelope used for the rest of one pipeline invocation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PermissionScope {
    pub scope: String,
    pub allowed_entities: BTreeSet<String>,
    pub allowed_relationships: BTreeSet<String>,
    pub permission_digest: String,
}

impl PermissionScope {
    pub fn new(
        scope: impl Into<String>,
        allowed_entities: impl IntoIterator<Item = impl Into<String>>,
        allowed_relationships: impl IntoIterator<Item = impl Into<String>>,
    ) -> Result<Self, PipelineError> {
        let scope = scope.into();
        let allowed_entities = allowed_entities
            .into_iter()
            .map(Into::into)
            .map(|value: String| value.trim().to_string())
            .filter(|value| !value.is_empty())
            .collect::<BTreeSet<_>>();
        let allowed_relationships = allowed_relationships
            .into_iter()
            .map(Into::into)
            .map(|value: String| value.trim().to_string())
            .filter(|value| !value.is_empty())
            .collect::<BTreeSet<_>>();
        let permission_digest = digest_json(&serde_json::json!({
            "scope": scope.trim(),
            "allowed_entities": allowed_entities,
            "allowed_relationships": allowed_relationships,
        }));
        let scope = Self {
            scope: scope.trim().to_string(),
            allowed_entities,
            allowed_relationships,
            permission_digest,
        };
        scope.validate()?;
        Ok(scope)
    }

    fn validate(&self) -> Result<(), PipelineError> {
        if !non_empty(&self.scope) {
            return Err(PipelineError::MissingPermission("scope"));
        }
        if self.allowed_entities.is_empty() {
            return Err(PipelineError::MissingPermission("allowed_entities"));
        }
        if !valid_digest(&self.permission_digest) {
            return Err(PipelineError::InvalidIdentity("permission_digest"));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthorizedIdentity {
    identity: IdentityContext,
    permissions: PermissionScope,
}

impl AuthorizedIdentity {
    pub fn identity(&self) -> &IdentityContext {
        &self.identity
    }

    pub fn permissions(&self) -> &PermissionScope {
        &self.permissions
    }

    /// Ontology binding is intentionally the only next stage.  Retrieval/query planning is not
    /// exposed until the caller has supplied the entity, relationship, and definition contract.
    pub fn bind_ontology(
        self,
        ontology: OntologyContract,
    ) -> Result<OntologyBoundContext, PipelineError> {
        ontology.validate_against(&self.permissions)?;
        Ok(OntologyBoundContext {
            authorized: self,
            ontology,
        })
    }
}

/// The semantic contract that says which entities, relationships, and definitions are valid.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OntologyContract {
    pub version: String,
    pub entities: BTreeSet<String>,
    pub relationships: BTreeSet<String>,
    pub definition_versions: BTreeMap<String, String>,
}

impl OntologyContract {
    pub fn new(
        version: impl Into<String>,
        entities: impl IntoIterator<Item = impl Into<String>>,
        relationships: impl IntoIterator<Item = impl Into<String>>,
        definition_versions: impl IntoIterator<Item = (impl Into<String>, impl Into<String>)>,
    ) -> Self {
        Self {
            version: version.into().trim().to_string(),
            entities: entities
                .into_iter()
                .map(Into::into)
                .map(|value: String| value.trim().to_string())
                .filter(|value| !value.is_empty())
                .collect(),
            relationships: relationships
                .into_iter()
                .map(Into::into)
                .map(|value: String| value.trim().to_string())
                .filter(|value| !value.is_empty())
                .collect(),
            definition_versions: definition_versions
                .into_iter()
                .map(|(key, value)| {
                    (
                        key.into().trim().to_string(),
                        value.into().trim().to_string(),
                    )
                })
                .filter(|(key, value)| !key.is_empty() && !value.is_empty())
                .collect(),
        }
    }

    /// Validate the ontology shape without applying a caller permission scope. The HTTP and
    /// database adapters use this when loading an immutable registry row; the stage method below
    /// additionally enforces the identity's admitted entity/relationship scope.
    pub fn validate(&self) -> Result<(), PipelineError> {
        if !non_empty(&self.version) {
            return Err(PipelineError::MissingOntology("version"));
        }
        if self.entities.is_empty() {
            return Err(PipelineError::MissingOntology("entities"));
        }
        if self.definition_versions.is_empty() {
            return Err(PipelineError::MissingOntology("definition_versions"));
        }
        Ok(())
    }

    fn validate_against(&self, permissions: &PermissionScope) -> Result<(), PipelineError> {
        self.validate()?;
        if !self.entities.is_subset(&permissions.allowed_entities) {
            return Err(PipelineError::InvalidOntology(
                "ontology requests an entity outside the permission scope".into(),
            ));
        }
        if !self
            .relationships
            .is_subset(&permissions.allowed_relationships)
        {
            return Err(PipelineError::InvalidOntology(
                "ontology requests a relationship outside the permission scope".into(),
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OntologyBoundContext {
    authorized: AuthorizedIdentity,
    ontology: OntologyContract,
}

impl OntologyBoundContext {
    pub fn ontology(&self) -> &OntologyContract {
        &self.ontology
    }

    pub fn authorized(&self) -> &AuthorizedIdentity {
        &self.authorized
    }

    /// An approved deterministic query wins even if a caller also supplies a generated query.
    pub fn choose_plan(
        self,
        deterministic: Option<DeterministicQuery>,
        generated: Option<GeneratedSql>,
        policy: GeneratedSqlPolicy,
    ) -> Result<PlannedQuery, PipelineError> {
        if let Some(query) = deterministic {
            query.validate()?;
            return Ok(PlannedQuery {
                context: self,
                kind: QueryPlanKind::Deterministic(query),
            });
        }
        let Some(generated) = generated else {
            return Err(PipelineError::NoQueryPlan);
        };
        if !policy.enabled {
            return Err(PipelineError::GeneratedSqlDisabled);
        }
        let sql = validate_generated_sql(&generated.sql, policy.max_sql_bytes, policy.max_rows)?;
        Ok(PlannedQuery {
            context: self,
            kind: QueryPlanKind::Generated(GeneratedQuery {
                reason: generated.reason,
                bounded_sql: sql.clone(),
                sql_digest: digest_bytes(sql.as_bytes()),
            }),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeterministicQuery {
    pub query_key: String,
    pub query_version: i32,
    pub sql_digest: String,
}

impl DeterministicQuery {
    fn validate(&self) -> Result<(), PipelineError> {
        if !non_empty(&self.query_key) || self.query_version <= 0 {
            return Err(PipelineError::InvalidApprovedSql(
                "deterministic query requires a key and positive version".into(),
            ));
        }
        if !valid_digest(&self.sql_digest) {
            return Err(PipelineError::InvalidApprovedSql(
                "deterministic query requires a sha256 SQL digest".into(),
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GeneratedSql {
    pub sql: String,
    pub reason: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GeneratedSqlPolicy {
    pub enabled: bool,
    pub max_sql_bytes: usize,
    pub max_rows: i64,
}

impl GeneratedSqlPolicy {
    pub const fn disabled() -> Self {
        Self {
            enabled: false,
            max_sql_bytes: DEFAULT_MAX_SQL_BYTES,
            max_rows: 500,
        }
    }

    pub const fn enabled(max_rows: i64) -> Self {
        Self {
            enabled: true,
            max_sql_bytes: DEFAULT_MAX_SQL_BYTES,
            max_rows,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QueryPlanKind {
    Deterministic(DeterministicQuery),
    Generated(GeneratedQuery),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GeneratedQuery {
    pub reason: String,
    pub bounded_sql: String,
    pub sql_digest: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedQuery {
    context: OntologyBoundContext,
    pub kind: QueryPlanKind,
}

impl PlannedQuery {
    /// Bind the actual SQL only after the plan has been selected.  Approved SQL is checked for
    /// read-only shape and digest equality here, immediately before execution.
    pub fn validate_sql(self, approved_sql: Option<&str>) -> Result<ValidatedQuery, PipelineError> {
        let sql = match &self.kind {
            QueryPlanKind::Deterministic(query) => {
                let sql = approved_sql.ok_or_else(|| {
                    PipelineError::InvalidApprovedSql("approved SQL is missing".into())
                })?;
                validate_read_only_sql(sql, false)?;
                if digest_bytes(sql.as_bytes()) != query.sql_digest {
                    return Err(PipelineError::InvalidApprovedSql(
                        "approved SQL digest does not match the deterministic plan".into(),
                    ));
                }
                sql.trim().to_string()
            }
            QueryPlanKind::Generated(query) => query.bounded_sql.clone(),
        };
        Ok(ValidatedQuery {
            context: self.context,
            kind: self.kind,
            sql,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedQuery {
    context: OntologyBoundContext,
    pub kind: QueryPlanKind,
    pub sql: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResultContract {
    pub allowed_columns: BTreeSet<String>,
    pub required_columns: BTreeSet<String>,
    pub units: BTreeMap<String, String>,
    pub as_of_column: String,
    pub max_age_seconds: i64,
    pub reconciliation_required: bool,
}

impl ResultContract {
    fn validate(&self) -> Result<(), PipelineError> {
        if self.allowed_columns.is_empty() {
            return Err(PipelineError::InvalidResult(
                "result contract requires an allowlisted column set".into(),
            ));
        }
        if self.required_columns.is_empty() {
            return Err(PipelineError::InvalidResult(
                "result contract requires columns".into(),
            ));
        }
        if self.units.values().any(|unit| !non_empty(unit)) {
            return Err(PipelineError::InvalidResult(
                "result contract contains an empty unit".into(),
            ));
        }
        if !non_empty(&self.as_of_column) || self.max_age_seconds < 0 {
            return Err(PipelineError::InvalidResult(
                "result contract requires a non-negative freshness bound".into(),
            ));
        }
        if !self.required_columns.is_subset(&self.allowed_columns)
            || !self
                .units
                .keys()
                .all(|column| self.allowed_columns.contains(column))
            || !self.allowed_columns.contains(&self.as_of_column)
        {
            return Err(PipelineError::InvalidResult(
                "result columns, units, and freshness column must stay within the allowlist".into(),
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResultQuality {
    pub integrity_passed: bool,
    pub reconciliation_passed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EstablishedResult {
    context: OntologyBoundContext,
    pub kind: QueryPlanKind,
    pub execution_receipt_id: Uuid,
    pub result_digest: String,
    pub rows: Vec<Value>,
    pub contract: ResultContract,
    pub as_of: DateTime<Utc>,
    pub quality: ResultQuality,
}

impl ValidatedQuery {
    #[allow(clippy::excessive_nesting, reason = "result contract validation")]
    pub fn establish_result(
        self,
        execution_receipt_id: Uuid,
        rows: Vec<Value>,
        contract: ResultContract,
        as_of: DateTime<Utc>,
        quality: ResultQuality,
    ) -> Result<EstablishedResult, PipelineError> {
        if execution_receipt_id.is_nil() {
            return Err(PipelineError::InvalidResult(
                "an established result requires an execution receipt".into(),
            ));
        }
        contract.validate()?;
        if !quality.integrity_passed
            || (contract.reconciliation_required && !quality.reconciliation_passed)
        {
            return Err(PipelineError::InvalidResult(
                "integrity or required reconciliation did not pass".into(),
            ));
        }
        let now = Utc::now();
        for (index, row) in rows.iter().enumerate() {
            let object = row.as_object().ok_or_else(|| {
                PipelineError::InvalidResult(format!("row {index} is not an object"))
            })?;
            for column in &contract.required_columns {
                if object.get(column).is_none_or(Value::is_null) {
                    return Err(PipelineError::InvalidResult(format!(
                        "row {index} lacks required column {column:?}"
                    )));
                }
            }
            if let Some(column) = object
                .keys()
                .find(|column| !contract.allowed_columns.contains(*column))
            {
                return Err(PipelineError::InvalidResult(format!(
                    "row {index} contains a column outside the approved result allowlist: {column:?}"
                )));
            }
            for (column, value) in object {
                if value.is_number()
                    && contract
                        .units
                        .get(column)
                        .is_none_or(|unit| !non_empty(unit))
                {
                    return Err(PipelineError::InvalidResult(format!(
                        "numeric column {column:?} in row {index} lacks an approved unit"
                    )));
                }
            }
            let row_as_of = object
                .get(&contract.as_of_column)
                .and_then(Value::as_str)
                .and_then(|value| DateTime::parse_from_rfc3339(value).ok())
                .map(|value| value.with_timezone(&Utc))
                .ok_or_else(|| {
                    PipelineError::InvalidResult(format!(
                        "row {index} lacks parseable freshness column {:?}",
                        contract.as_of_column
                    ))
                })?;
            let age = now.signed_duration_since(row_as_of).num_seconds();
            if age < 0 || age > contract.max_age_seconds {
                return Err(PipelineError::InvalidResult(format!(
                    "row {index} is outside the approved freshness window"
                )));
            }
        }
        let result = Value::Array(rows.clone());
        Ok(EstablishedResult {
            context: self.context,
            kind: self.kind,
            execution_receipt_id,
            result_digest: digest_json(&result),
            rows,
            contract,
            as_of,
            quality,
        })
    }
}

/// Model-safe evidence.  Deliberately no SQL, credentials, permission tokens, or reasoning.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExplanationInput {
    pub schema: String,
    pub company_id: Uuid,
    pub principal: String,
    pub execution_receipt_id: Uuid,
    pub query_key: Option<String>,
    pub query_version: Option<i32>,
    pub ontology_version: String,
    pub definition_versions: BTreeMap<String, String>,
    pub units: BTreeMap<String, String>,
    pub rows: Vec<Value>,
    pub result_digest: String,
    pub as_of: DateTime<Utc>,
    pub integrity: String,
    pub reconciliation: String,
}

impl EstablishedResult {
    pub fn explanation_input(&self) -> ExplanationInput {
        let (query_key, query_version) = match &self.kind {
            QueryPlanKind::Deterministic(query) => {
                (Some(query.query_key.clone()), Some(query.query_version))
            }
            QueryPlanKind::Generated(_) => (None, None),
        };
        ExplanationInput {
            schema: EXPLANATION_SCHEMA.to_string(),
            company_id: self.context.authorized.identity.company_id,
            principal: self.context.authorized.identity.principal.clone(),
            execution_receipt_id: self.execution_receipt_id,
            query_key,
            query_version,
            ontology_version: self.context.ontology.version.clone(),
            definition_versions: self.context.ontology.definition_versions.clone(),
            units: self.contract.units.clone(),
            rows: self.rows.clone(),
            result_digest: self.result_digest.clone(),
            as_of: self.as_of,
            integrity: if self.quality.integrity_passed {
                "passed".into()
            } else {
                "failed".into()
            },
            reconciliation: if self.quality.reconciliation_passed {
                "passed".into()
            } else {
                "not_required".into()
            },
        }
    }
}

fn digest_bytes(bytes: &[u8]) -> String {
    format!("sha256:{:x}", Sha256::digest(bytes))
}

/// Conservative generated-SQL validator.  The HTTP/database lane remains the final authority;
/// this helper prevents an unbounded or mutating plan from reaching that lane by accident.
pub fn validate_generated_sql(
    sql: &str,
    max_sql_bytes: usize,
    max_rows: i64,
) -> Result<String, PipelineError> {
    if max_rows <= 0 {
        return Err(PipelineError::InvalidGeneratedSql(
            "max_rows must be positive".into(),
        ));
    }
    let trimmed = sql.trim();
    if trimmed.is_empty() {
        return Err(PipelineError::InvalidGeneratedSql("SQL is empty".into()));
    }
    if trimmed.len() > max_sql_bytes.max(1) {
        return Err(PipelineError::InvalidGeneratedSql(
            "SQL exceeds the approved byte bound".into(),
        ));
    }
    validate_read_only_sql(trimmed, true)?;
    // Always wrap, even when the generated text already contains a LIMIT.  A caller-supplied
    // `LIMIT 1000000` must not widen the policy's row ceiling.
    let bounded = format!("SELECT * FROM ({trimmed}) AS __hsm_generated_query LIMIT {max_rows}");
    Ok(bounded)
}

fn validate_read_only_sql(sql: &str, generated: bool) -> Result<(), PipelineError> {
    let lower = sql.to_ascii_lowercase();
    if lower.contains(';') {
        return Err(if generated {
            PipelineError::InvalidGeneratedSql("multiple SQL statements are forbidden".into())
        } else {
            PipelineError::InvalidApprovedSql("multiple SQL statements are forbidden".into())
        });
    }
    let first = lower.split_whitespace().next().unwrap_or_default();
    if !matches!(first, "select" | "with") {
        let error = "only SELECT or WITH … SELECT is allowed";
        return Err(if generated {
            PipelineError::InvalidGeneratedSql(error.into())
        } else {
            PipelineError::InvalidApprovedSql(error.into())
        });
    }
    for word in [
        "insert",
        "update",
        "delete",
        "drop",
        "alter",
        "create",
        "truncate",
        "grant",
        "revoke",
        "copy",
        "call",
        "execute",
        "pg_read_file",
        "dblink",
    ] {
        if contains_token(&lower, word) {
            let error = format!("forbidden keyword or function: {word}");
            return Err(if generated {
                PipelineError::InvalidGeneratedSql(error)
            } else {
                PipelineError::InvalidApprovedSql(error)
            });
        }
    }
    Ok(())
}

fn contains_token(sql: &str, token: &str) -> bool {
    sql.split(|character: char| !character.is_ascii_alphanumeric() && character != '_')
        .any(|candidate| candidate == token)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ontology() -> OntologyContract {
        OntologyContract::new(
            "finance-v3",
            ["invoice"],
            ["invoice.belongs_to_customer"],
            [("revenue", "revenue-v5")],
        )
    }

    fn authorized() -> OntologyBoundContext {
        let identity =
            IdentityContext::resolve(Uuid::new_v4(), "alice", "internal-user:alice").unwrap();
        let permissions = PermissionScope::new(
            "company_os:analytics:read",
            ["invoice"],
            ["invoice.belongs_to_customer"],
        )
        .unwrap();
        identity
            .enforce_permissions(permissions)
            .unwrap()
            .bind_ontology(ontology())
            .unwrap()
    }

    fn deterministic(sql: &str) -> DeterministicQuery {
        DeterministicQuery {
            query_key: "finance.monthly-revenue".into(),
            query_version: 1,
            sql_digest: digest_bytes(sql.trim().as_bytes()),
        }
    }

    fn contract() -> ResultContract {
        ResultContract {
            allowed_columns: ["revenue", "as_of"]
                .into_iter()
                .map(str::to_string)
                .collect(),
            required_columns: ["revenue", "as_of"]
                .into_iter()
                .map(str::to_string)
                .collect(),
            units: [("revenue".into(), "USD".into())].into_iter().collect(),
            as_of_column: "as_of".into(),
            max_age_seconds: 60,
            reconciliation_required: true,
        }
    }

    #[test]
    fn identity_must_be_resolved_before_permission_or_ontology_binding() {
        assert_eq!(
            IdentityContext::resolve(Uuid::nil(), "alice", "internal-user:alice"),
            Err(PipelineError::InvalidIdentity("company_id"))
        );
        assert_eq!(
            IdentityContext::resolve(Uuid::new_v4(), "", "internal-user:alice"),
            Err(PipelineError::MissingIdentity("principal"))
        );
        assert!(IdentityContext::resolve(Uuid::new_v4(), "alice", "internal-user:alice").is_ok());
    }

    #[test]
    fn ontology_cannot_escape_the_permission_scope() {
        let identity =
            IdentityContext::resolve(Uuid::new_v4(), "alice", "internal-user:alice").unwrap();
        let permissions =
            PermissionScope::new("analytics", ["invoice"], std::iter::empty::<&str>()).unwrap();
        let error = identity
            .enforce_permissions(permissions)
            .unwrap()
            .bind_ontology(ontology())
            .unwrap_err();
        assert!(matches!(error, PipelineError::InvalidOntology(_)));
    }

    #[test]
    fn deterministic_query_is_preferred_and_generated_sql_is_not_even_parsed() {
        let context = authorized();
        let plan = context
            .choose_plan(
                Some(deterministic("SELECT revenue, as_of FROM invoices")),
                Some(GeneratedSql {
                    sql: "DROP TABLE invoices".into(),
                    reason: "model suggestion".into(),
                }),
                GeneratedSqlPolicy::disabled(),
            )
            .unwrap();
        assert!(matches!(plan.kind, QueryPlanKind::Deterministic(_)));
    }

    #[test]
    fn generated_sql_requires_explicit_policy_and_is_bounded_read_only() {
        let error = authorized()
            .choose_plan(
                None,
                Some(GeneratedSql {
                    sql: "SELECT revenue FROM invoices".into(),
                    reason: "no deterministic query exists".into(),
                }),
                GeneratedSqlPolicy::disabled(),
            )
            .unwrap_err();
        assert_eq!(error, PipelineError::GeneratedSqlDisabled);

        let plan = authorized()
            .choose_plan(
                None,
                Some(GeneratedSql {
                    sql: "SELECT revenue FROM invoices".into(),
                    reason: "no deterministic query exists".into(),
                }),
                GeneratedSqlPolicy::enabled(25),
            )
            .unwrap();
        let QueryPlanKind::Generated(query) = plan.kind else {
            panic!("expected generated plan")
        };
        assert!(query.bounded_sql.ends_with("LIMIT 25"));
        assert!(
            validate_generated_sql("SELECT revenue FROM invoices LIMIT 1000000", 1024, 25)
                .unwrap()
                .ends_with("LIMIT 25")
        );
        assert!(validate_generated_sql("DELETE FROM invoices", 1024, 25).is_err());
    }

    #[test]
    fn result_establishment_requires_semantics_freshness_integrity_and_reconciliation() {
        let now = Utc::now();
        let sql = "SELECT revenue, as_of FROM invoices";
        let validated = authorized()
            .choose_plan(
                Some(deterministic(sql)),
                None,
                GeneratedSqlPolicy::disabled(),
            )
            .unwrap()
            .validate_sql(Some(sql))
            .unwrap();
        let result = validated
            .establish_result(
                Uuid::new_v4(),
                vec![serde_json::json!({
                    "revenue": 125.0,
                    "as_of": now.to_rfc3339(),
                })],
                contract(),
                now,
                ResultQuality {
                    integrity_passed: true,
                    reconciliation_passed: true,
                },
            )
            .unwrap();
        assert!(valid_digest(&result.result_digest));

        let explanation = result.explanation_input();
        let serialized = serde_json::to_value(explanation).unwrap();
        assert_eq!(serialized["schema"], EXPLANATION_SCHEMA);
        assert!(serialized.get("sql").is_none());
        assert!(serialized.get("credentials").is_none());
        assert!(serialized.get("private_reasoning").is_none());
    }

    #[test]
    fn failed_reconciliation_or_stale_rows_never_become_model_evidence() {
        let now = Utc::now();
        let sql = "SELECT revenue, as_of FROM invoices";
        let validated = authorized()
            .choose_plan(
                Some(deterministic(sql)),
                None,
                GeneratedSqlPolicy::disabled(),
            )
            .unwrap()
            .validate_sql(Some(sql))
            .unwrap();
        let error = validated
            .establish_result(
                Uuid::new_v4(),
                vec![serde_json::json!({
                    "revenue": 125.0,
                    "as_of": (now - chrono::Duration::seconds(61)).to_rfc3339(),
                })],
                contract(),
                now,
                ResultQuality {
                    integrity_passed: true,
                    reconciliation_passed: false,
                },
            )
            .unwrap_err();
        assert!(matches!(error, PipelineError::InvalidResult(_)));
    }

    #[test]
    fn result_allowlist_prevents_unapproved_columns_reaching_the_model() {
        let now = Utc::now();
        let sql = "SELECT revenue, as_of FROM invoices";
        let validated = authorized()
            .choose_plan(
                Some(deterministic(sql)),
                None,
                GeneratedSqlPolicy::disabled(),
            )
            .unwrap()
            .validate_sql(Some(sql))
            .unwrap();
        let error = validated
            .establish_result(
                Uuid::new_v4(),
                vec![serde_json::json!({
                    "revenue": 125.0,
                    "as_of": now.to_rfc3339(),
                    "credential": "should never be projected",
                })],
                contract(),
                now,
                ResultQuality {
                    integrity_passed: true,
                    reconciliation_passed: true,
                },
            )
            .unwrap_err();
        assert!(matches!(error, PipelineError::InvalidResult(_)));
    }
}
