//! Read-only catalog translating the Awesome DSH Plugin ecosystem into
//! Company OS-native capability lanes. Importing this catalog never activates
//! third-party code or grants runtime authority.

use std::{collections::BTreeSet, sync::OnceLock};

use axum::{
    extract::{Extension, Path, Query, State},
    http::HeaderMap,
    http::StatusCode,
    routing::{get, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::{types::Json as SqlxJson, Postgres, Transaction};
use uuid::Uuid;
use webauthn_rs::prelude::PublicKeyCredential;

use crate::console::ConsoleState;

pub const DSH_ADAPTATION_CATALOG_SCHEMA: &str = "hsm.company_os.dsh_adaptation_catalog.v1";
const CATALOG_JSON: &str = include_str!("../../config/dsh-company-os-adaptations.v1.json");
const NATIVE_PORTS_JSON: &str = include_str!("../../config/dsh-native-capability-ports.v1.json");
const ADOPTION_SCHEMA: &str = "hsm.company_os.dsh_capability_adoption.v1";
const ADAPTATION_SCOPE: &str = super::work_package_governance::SCOPE_VALIDATION;

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct DshAdaptationSource {
    pub repository: String,
    pub commit: String,
    pub readme_url: String,
    pub headline_count_at_source: usize,
    pub parsed_count: usize,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct DshAdaptationPolicy {
    pub catalog_import_is_not_activation: bool,
    pub canonical_execution_authority: String,
    pub source_reuse_requires_license_clearance: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct DshAdaptationEntry {
    pub id: String,
    pub name: String,
    pub upstream_url: String,
    pub category: String,
    pub description: String,
    pub adaptation_lane: String,
    pub effect_class: String,
    pub status: String,
    #[serde(default)]
    pub native_refs: Vec<String>,
    #[serde(default)]
    pub blocker: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct DshAdaptationCatalog {
    pub schema: String,
    pub source: DshAdaptationSource,
    pub policy: DshAdaptationPolicy,
    pub summary: Value,
    pub entries: Vec<DshAdaptationEntry>,
}

#[derive(Clone, Debug, Deserialize)]
struct DshNativePortValidation {
    contract_test: bool,
    effect_class: String,
    permissions: Vec<String>,
}

#[derive(Clone, Debug, Deserialize)]
struct DshNativePort {
    adaptation_id: String,
    target_ref: String,
    fidelity: String,
    implementation: String,
    surface: String,
    validation: DshNativePortValidation,
}

#[derive(Clone, Debug, Deserialize)]
struct DshNativePortCatalog {
    schema: String,
    ports: Vec<DshNativePort>,
}

fn native_ports() -> Result<&'static DshNativePortCatalog, String> {
    static PORTS: OnceLock<Result<DshNativePortCatalog, String>> = OnceLock::new();
    PORTS
        .get_or_init(|| {
            let ports: DshNativePortCatalog = serde_json::from_str(NATIVE_PORTS_JSON)
                .map_err(|error| format!("DSH native port catalog decode failed: {error}"))?;
            if ports.schema != "hsm.company_os.dsh_native_capability_ports.v1"
                || ports.ports.len() != 20
            {
                return Err("DSH native port catalog must contain exactly 20 v1 ports".to_string());
            }
            let mut adaptations = BTreeSet::new();
            let mut targets = BTreeSet::new();
            for port in &ports.ports {
                if !adaptations.insert(port.adaptation_id.as_str())
                    || !targets.insert(port.target_ref.as_str())
                    || !matches!(port.fidelity.as_str(), "native" | "partial")
                    || port.implementation.trim().is_empty()
                    || port.surface.trim().is_empty()
                    || !port.validation.contract_test
                    || !matches!(port.validation.effect_class.as_str(), "pure" | "read_only")
                    || !port.validation.permissions.is_empty()
                {
                    return Err(format!("invalid DSH native port {}", port.adaptation_id));
                }
            }
            Ok(ports)
        })
        .as_ref()
        .map_err(Clone::clone)
}

fn native_port_for_target(reference: &str) -> bool {
    native_ports().is_ok_and(|ports| ports.ports.iter().any(|port| port.target_ref == reference))
}

impl DshAdaptationCatalog {
    fn validate(&self) -> Result<(), String> {
        if self.schema != DSH_ADAPTATION_CATALOG_SCHEMA {
            return Err(format!("unsupported catalog schema {}", self.schema));
        }
        if self.entries.len() != 95 || self.source.parsed_count != self.entries.len() {
            return Err(format!(
                "catalog count mismatch: source={}, entries={}",
                self.source.parsed_count,
                self.entries.len()
            ));
        }
        if !self.policy.catalog_import_is_not_activation
            || self.policy.canonical_execution_authority != "Company OS"
            || !self.policy.source_reuse_requires_license_clearance
        {
            return Err("catalog safety policy is incomplete".to_string());
        }
        let ports = native_ports()?;
        let allowed_categories = BTreeSet::from([
            "ui_enhancements",
            "sessions_messages",
            "tools_capabilities",
            "workflow_automation",
            "notifications_integrations",
            "development_runtime",
            "just_for_fun",
        ]);
        let allowed_lanes = BTreeSet::from([
            "native_tool",
            "company_skill",
            "company_console",
            "connector_gateway",
            "external_adapter",
            "universal_extension",
            "workflow",
            "optional_experiment",
        ]);
        let allowed_effects = BTreeSet::from([
            "pure",
            "read_only",
            "local_artifact",
            "database_mutation",
            "workspace_mutation",
            "external_mutation",
            "financial_effect",
            "communication_effect",
            "identity_or_permission_change",
            "destructive_effect",
        ]);
        let allowed_statuses = BTreeSet::from([
            "native_equivalent",
            "partial_equivalent",
            "candidate",
            "blocked",
        ]);
        let mut ids = BTreeSet::new();
        let mut urls = BTreeSet::new();
        for entry in &self.entries {
            if entry.id.trim().is_empty()
                || entry.name.trim().is_empty()
                || entry.description.trim().is_empty()
                || !entry.upstream_url.starts_with("https://github.com/")
                || !allowed_categories.contains(entry.category.as_str())
                || !allowed_lanes.contains(entry.adaptation_lane.as_str())
                || !allowed_effects.contains(entry.effect_class.as_str())
                || !allowed_statuses.contains(entry.status.as_str())
            {
                return Err(format!("invalid adaptation entry {}", entry.id));
            }
            if !ids.insert(entry.id.as_str()) || !urls.insert(entry.upstream_url.as_str()) {
                return Err(format!("duplicate adaptation identity {}", entry.id));
            }
            if entry.status == "blocked" && entry.blocker.as_deref().unwrap_or("").trim().is_empty()
            {
                return Err(format!("blocked adaptation {} needs a blocker", entry.id));
            }
            if entry.status == "native_equivalent" && entry.native_refs.is_empty() {
                return Err(format!("native adaptation {} needs native refs", entry.id));
            }
        }
        for port in &ports.ports {
            let entry = self
                .entries
                .iter()
                .find(|entry| entry.id == port.adaptation_id)
                .ok_or_else(|| {
                    format!("native port {} has no catalog entry", port.adaptation_id)
                })?;
            if !entry.native_refs.contains(&port.target_ref)
                || entry.effect_class != port.validation.effect_class
                || entry.status
                    != if port.fidelity == "native" {
                        "native_equivalent"
                    } else {
                        "partial_equivalent"
                    }
            {
                return Err(format!(
                    "native port {} disagrees with catalog",
                    port.adaptation_id
                ));
            }
        }
        Ok(())
    }
}

pub(crate) fn catalog() -> Result<&'static DshAdaptationCatalog, String> {
    static CATALOG: OnceLock<Result<DshAdaptationCatalog, String>> = OnceLock::new();
    CATALOG
        .get_or_init(|| {
            let catalog: DshAdaptationCatalog = serde_json::from_str(CATALOG_JSON)
                .map_err(|error| format!("DSH adaptation catalog decode failed: {error}"))?;
            catalog.validate()?;
            Ok(catalog)
        })
        .as_ref()
        .map_err(Clone::clone)
}

fn find_adaptation(adaptation_id: &str) -> Result<&'static DshAdaptationEntry, String> {
    let requested = if adaptation_id.starts_with("dsh/") {
        adaptation_id.to_string()
    } else {
        format!("dsh/{adaptation_id}")
    };
    catalog()?
        .entries
        .iter()
        .find(|entry| entry.id == requested)
        .ok_or_else(|| "DSH adaptation not found".to_string())
}

#[derive(Debug, Default, Deserialize)]
struct CatalogQuery {
    #[serde(default)]
    q: Option<String>,
    #[serde(default)]
    category: Option<String>,
    #[serde(default)]
    lane: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    limit: Option<usize>,
}

fn matches_query(entry: &DshAdaptationEntry, query: &CatalogQuery) -> bool {
    let text_matches = query.q.as_deref().is_none_or(|needle| {
        let needle = needle.trim().to_ascii_lowercase();
        needle.is_empty()
            || entry.name.to_ascii_lowercase().contains(&needle)
            || entry.description.to_ascii_lowercase().contains(&needle)
            || entry
                .native_refs
                .iter()
                .any(|reference| reference.to_ascii_lowercase().contains(&needle))
    });
    text_matches
        && query
            .category
            .as_deref()
            .is_none_or(|value| value == entry.category)
        && query
            .lane
            .as_deref()
            .is_none_or(|value| value == entry.adaptation_lane)
        && query
            .status
            .as_deref()
            .is_none_or(|value| value == entry.status)
}

async fn list_adaptations(
    Query(query): Query<CatalogQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let catalog = catalog().map_err(invalid_catalog)?;
    let limit = query.limit.unwrap_or(200).clamp(1, 500);
    let adaptations: Vec<_> = catalog
        .entries
        .iter()
        .filter(|entry| matches_query(entry, &query))
        .take(limit)
        .collect();
    Ok(Json(json!({
        "schema": catalog.schema,
        "source": catalog.source,
        "policy": catalog.policy,
        "summary": catalog.summary,
        "count": adaptations.len(),
        "adaptations": adaptations,
    })))
}

async fn get_adaptation(
    Path(adaptation_id): Path<String>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let catalog = catalog().map_err(invalid_catalog)?;
    let adaptation = find_adaptation(&adaptation_id).map_err(not_found)?;
    Ok(Json(json!({
        "schema": catalog.schema,
        "source": catalog.source,
        "policy": catalog.policy,
        "adaptation": adaptation,
    })))
}

async fn list_native_ports() -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let ports = native_ports().map_err(invalid_catalog)?;
    Ok(Json(json!({
        "schema": ports.schema,
        "count": ports.ports.len(),
        "ports": ports.ports.iter().map(|port| json!({
            "adaptation_id": port.adaptation_id,
            "target_ref": port.target_ref,
            "fidelity": port.fidelity,
            "implementation": port.implementation,
            "surface": port.surface,
            "effect_class": port.validation.effect_class,
            "permissions": port.validation.permissions,
            "contract_validated": port.validation.contract_test,
        })).collect::<Vec<_>>()
    })))
}

fn not_found(error: String) -> (StatusCode, Json<Value>) {
    (StatusCode::NOT_FOUND, Json(json!({"error":error})))
}

fn invalid_catalog(error: String) -> (StatusCode, Json<Value>) {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({"error": error})),
    )
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct CapabilityTarget {
    kind: String,
    #[serde(rename = "ref")]
    reference: String,
    #[serde(default)]
    version: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PrepareAdoptionBody {
    expected_version: i64,
    #[serde(default)]
    targets: Vec<CapabilityTarget>,
    #[serde(default)]
    requested_permissions: Vec<String>,
    #[serde(default)]
    granted_permissions: Vec<String>,
    #[serde(default)]
    budget_policy: Value,
    #[serde(default)]
    approval_required: Option<bool>,
    #[serde(default)]
    license_status: Option<String>,
    #[serde(default)]
    provenance: Value,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct LifecycleBody {
    expected_version: i64,
    #[serde(default)]
    reason: String,
    #[serde(default)]
    webauthn_ceremony_id: Option<Uuid>,
    #[serde(default)]
    webauthn_response: Option<PublicKeyCredential>,
}

#[derive(Debug, sqlx::FromRow, Serialize)]
struct AdoptionRow {
    id: Uuid,
    company_id: Uuid,
    adaptation_id: String,
    catalog_commit: String,
    targets: SqlxJson<Value>,
    requested_permissions: SqlxJson<Value>,
    granted_permissions: SqlxJson<Value>,
    effect_class: String,
    lifecycle: String,
    budget_policy: SqlxJson<Value>,
    approval_required: bool,
    license_status: String,
    provenance: SqlxJson<Value>,
    target_resolved: bool,
    validation_result: SqlxJson<Value>,
    validation_digest: Option<String>,
    validated_at: Option<String>,
    validated_by: Option<String>,
    promoted_at: Option<String>,
    promoted_by: Option<String>,
    version: i64,
    created_at: String,
    updated_at: String,
}

fn normalize_named_values(values: Vec<String>, label: &str) -> Result<Vec<String>, String> {
    let mut normalized = BTreeSet::new();
    for value in values {
        let value = value.trim();
        if value.is_empty() || value.len() > 160 {
            return Err(format!("invalid {label}"));
        }
        normalized.insert(value.to_string());
    }
    Ok(normalized.into_iter().collect())
}

fn effect_requires_human(effect_class: &str) -> bool {
    matches!(
        effect_class,
        "financial_effect"
            | "communication_effect"
            | "identity_or_permission_change"
            | "destructive_effect"
    )
}

fn required_permissions(entry: &DshAdaptationEntry) -> Vec<String> {
    let scope = match entry.effect_class.as_str() {
        "pure" | "read_only" => return Vec::new(),
        "workspace_mutation" | "local_artifact" => {
            super::work_package_governance::SCOPE_WORKSPACE_FILES
        }
        "communication_effect" | "external_mutation" => {
            super::work_package_governance::SCOPE_CONNECTORS
        }
        "financial_effect" | "identity_or_permission_change" | "destructive_effect" => {
            super::work_package_governance::SCOPE_POLICY
        }
        _ if entry.adaptation_lane == "workflow" => super::work_package_governance::SCOPE_WORKFLOW,
        _ => super::work_package_governance::SCOPE_TOOLS,
    };
    vec![scope.to_string()]
}

fn derived_targets(entry: &DshAdaptationEntry) -> Vec<CapabilityTarget> {
    let mut registry = crate::tools::ToolRegistry::new();
    crate::tools::register_all_tools(&mut registry);
    entry
        .native_refs
        .iter()
        .map(|reference| CapabilityTarget {
            kind: if entry.adaptation_lane == "native_tool" && registry.has(reference) {
                "native_tool"
            } else {
                "native_feature"
            }
            .to_string(),
            reference: reference.clone(),
            version: None,
        })
        .collect()
}

fn validate_targets(targets: Vec<CapabilityTarget>) -> Result<Vec<CapabilityTarget>, String> {
    if targets.len() > 64 {
        return Err("at most 64 targets are allowed".to_string());
    }
    let allowed = BTreeSet::from([
        "native_tool",
        "native_feature",
        "company_skill",
        "workflow_definition",
        "connector",
        "external_adapter",
        "universal_extension",
    ]);
    let mut unique = BTreeSet::new();
    let mut normalized = Vec::with_capacity(targets.len());
    for target in targets {
        let kind = target.kind.trim().to_ascii_lowercase();
        let reference = target.reference.trim().to_string();
        let version = target
            .version
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty());
        if !allowed.contains(kind.as_str())
            || reference.is_empty()
            || reference.len() > 200
            || version.as_ref().is_some_and(|value| value.len() > 100)
        {
            return Err("invalid capability target".to_string());
        }
        if unique.insert((kind.clone(), reference.clone(), version.clone())) {
            normalized.push(CapabilityTarget {
                kind,
                reference,
                version,
            });
        }
    }
    Ok(normalized)
}

async fn fetch_adoption_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    adaptation_id: &str,
) -> Result<Option<AdoptionRow>, sqlx::Error> {
    sqlx::query_as::<_, AdoptionRow>(
        r#"SELECT id,company_id,adaptation_id,catalog_commit,targets,
                  requested_permissions,granted_permissions,effect_class,lifecycle,
                  budget_policy,approval_required,license_status,provenance,
                  target_resolved,validation_result,validation_digest,
                  validated_at::text,validated_by,promoted_at::text,promoted_by,
                  version,created_at::text,updated_at::text
             FROM company_dsh_capability_adaptations
            WHERE company_id=$1 AND adaptation_id=$2"#,
    )
    .bind(company_id)
    .bind(adaptation_id)
    .fetch_optional(&mut **tx)
    .await
}

async fn record_transition_tx(
    tx: &mut Transaction<'_, Postgres>,
    row: &AdoptionRow,
    actor: &str,
    governance: &Value,
    event_type: &str,
    from_lifecycle: Option<&str>,
    expected_version: i64,
    evidence: Value,
) -> Result<(), (StatusCode, Json<Value>)> {
    let receipt_id = super::tool_catalog::record_governed_receipt_returning_id_tx(
        tx,
        row.company_id,
        actor,
        &format!("dsh_adaptation_{event_type}"),
        "dsh_capability_adaptation",
        &row.adaptation_id,
        json!({
            "schema": ADOPTION_SCHEMA,
            "adaptation_row_id": row.id,
            "catalog_commit": row.catalog_commit,
            "from_lifecycle": from_lifecycle,
            "to_lifecycle": row.lifecycle,
            "expected_version": expected_version,
            "resulting_version": row.version,
            "evidence": evidence,
        }),
        governance,
    )
    .await?;
    sqlx::query(
        r#"INSERT INTO company_dsh_capability_adaptation_events
              (company_id,adaptation_row_id,sequence,event_type,from_lifecycle,
               to_lifecycle,actor,expected_version,resulting_version,evidence,
               governance_receipt_id)
            VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11)"#,
    )
    .bind(row.company_id)
    .bind(row.id)
    .bind(row.version)
    .bind(event_type)
    .bind(from_lifecycle)
    .bind(&row.lifecycle)
    .bind(actor)
    .bind(expected_version)
    .bind(row.version)
    .bind(SqlxJson(evidence))
    .bind(receipt_id)
    .execute(&mut **tx)
    .await
    .map_err(|error| super::db_err("DSH adaptation event", error))?;
    Ok(())
}

async fn list_company_adoptions(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let pool = st.company_db.as_ref().ok_or_else(super::no_db)?;
    super::verify_company(pool, company_id).await?;
    let rows = sqlx::query_as::<_, AdoptionRow>(
        r#"SELECT id,company_id,adaptation_id,catalog_commit,targets,
                  requested_permissions,granted_permissions,effect_class,lifecycle,
                  budget_policy,approval_required,license_status,provenance,
                  target_resolved,validation_result,validation_digest,
                  validated_at::text,validated_by,promoted_at::text,promoted_by,
                  version,created_at::text,updated_at::text
             FROM company_dsh_capability_adaptations
            WHERE company_id=$1 ORDER BY updated_at DESC,adaptation_id"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(|error| super::db_err("DSH adaptations list", error))?;
    Ok(Json(json!({
        "schema": ADOPTION_SCHEMA,
        "company_id": company_id,
        "count": rows.len(),
        "adaptations": rows,
    })))
}

async fn prepare_adoption(
    State(st): State<ConsoleState>,
    Path((company_id, adaptation_id)): Path<(Uuid, String)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<PrepareAdoptionBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    admission.require_company(company_id)?;
    if body.expected_version < 0 {
        return Err(super::bad_request("expected_version must be non-negative"));
    }
    let entry = find_adaptation(&adaptation_id).map_err(not_found)?;
    let catalog = catalog().map_err(invalid_catalog)?;
    if entry.status == "blocked" {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({"error":"catalog entry is governance blocked","blocker":entry.blocker})),
        ));
    }
    let supplied_targets = if body.targets.is_empty() {
        derived_targets(entry)
    } else {
        body.targets
    };
    let targets = validate_targets(supplied_targets)
        .map_err(|error| (StatusCode::BAD_REQUEST, Json(json!({"error":error}))))?;
    if targets.is_empty() {
        return Err(super::bad_request(
            "at least one canonical Company OS target is required",
        ));
    }
    let requested_permissions = normalize_named_values(body.requested_permissions, "permission")
        .map_err(|error| (StatusCode::BAD_REQUEST, Json(json!({"error":error}))))?;
    let granted_permissions = normalize_named_values(body.granted_permissions, "permission")
        .map_err(|error| (StatusCode::BAD_REQUEST, Json(json!({"error":error}))))?;
    let required_permissions = required_permissions(entry);
    if !granted_permissions
        .iter()
        .all(|permission| requested_permissions.contains(permission))
        || !required_permissions
            .iter()
            .all(|permission| granted_permissions.contains(permission))
    {
        return Err(super::bad_request(
            "grants must be requested and include every effect-required permission",
        ));
    }
    if !body.budget_policy.is_object() || !body.provenance.is_object() {
        return Err(super::bad_request(
            "budget_policy and provenance must be objects",
        ));
    }
    let license_status = body.license_status.as_deref().unwrap_or("pending");
    if !matches!(
        license_status,
        "pending" | "not_required" | "cleared" | "blocked"
    ) {
        return Err(super::bad_request("invalid license_status"));
    }
    let approval_required = body
        .approval_required
        .unwrap_or_else(|| effect_requires_human(&entry.effect_class));
    if effect_requires_human(&entry.effect_class) && !approval_required {
        return Err(super::bad_request(
            "consequential effect classes require human approval",
        ));
    }
    let pool = st.company_db.as_ref().ok_or_else(super::no_db)?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| super::db_err("DSH adaptation prepare", error))?;
    super::http_api::lock_mutation_authority_tx(&mut tx, company_id, ADAPTATION_SCOPE).await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        ADAPTATION_SCOPE,
    )
    .await?;
    let previous = fetch_adoption_tx(&mut tx, company_id, &entry.id)
        .await
        .map_err(|error| super::db_err("DSH adaptation prepare lookup", error))?;
    let current_version = previous.as_ref().map_or(0, |row| row.version);
    if current_version != body.expected_version {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({"error":"adaptation version conflict","current_version":current_version})),
        ));
    }
    let previous_lifecycle = previous.as_ref().map(|row| row.lifecycle.clone());
    let row = sqlx::query_as::<_, AdoptionRow>(
        r#"INSERT INTO company_dsh_capability_adaptations
              (company_id,adaptation_id,catalog_commit,targets,requested_permissions,
               granted_permissions,effect_class,lifecycle,budget_policy,
               approval_required,license_status,provenance,version)
            VALUES($1,$2,$3,$4,$5,$6,$7,'candidate',$8,$9,$10,$11,1)
            ON CONFLICT(company_id,adaptation_id) DO UPDATE SET
              catalog_commit=EXCLUDED.catalog_commit,targets=EXCLUDED.targets,
              requested_permissions=EXCLUDED.requested_permissions,
              granted_permissions=EXCLUDED.granted_permissions,
              effect_class=EXCLUDED.effect_class,lifecycle='candidate',
              budget_policy=EXCLUDED.budget_policy,
              approval_required=EXCLUDED.approval_required,
              license_status=EXCLUDED.license_status,provenance=EXCLUDED.provenance,
              target_resolved=FALSE,validation_result='{}'::jsonb,
              validation_digest=NULL,validated_at=NULL,validated_by=NULL,
              promoted_at=NULL,promoted_by=NULL,version=company_dsh_capability_adaptations.version+1,
              updated_at=now()
            WHERE company_dsh_capability_adaptations.version=$12
            RETURNING id,company_id,adaptation_id,catalog_commit,targets,
              requested_permissions,granted_permissions,effect_class,lifecycle,
              budget_policy,approval_required,license_status,provenance,target_resolved,
              validation_result,validation_digest,validated_at::text,validated_by,
              promoted_at::text,promoted_by,version,created_at::text,updated_at::text"#,
    )
    .bind(company_id)
    .bind(&entry.id)
    .bind(&catalog.source.commit)
    .bind(SqlxJson(json!(targets)))
    .bind(SqlxJson(json!(requested_permissions)))
    .bind(SqlxJson(json!(granted_permissions)))
    .bind(&entry.effect_class)
    .bind(SqlxJson(body.budget_policy))
    .bind(approval_required)
    .bind(license_status)
    .bind(SqlxJson(body.provenance))
    .bind(body.expected_version)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| super::db_err("DSH adaptation prepare write", error))?
    .ok_or_else(|| {
        (
            StatusCode::CONFLICT,
            Json(json!({"error":"adaptation version conflict"})),
        )
    })?;
    record_transition_tx(
        &mut tx,
        &row,
        &actor,
        &governance,
        "prepared",
        previous_lifecycle.as_deref(),
        body.expected_version,
        json!({"targets":row.targets.0,"effect_class":row.effect_class}),
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error| super::db_err("DSH adaptation prepare commit", error))?;
    Ok(Json(json!({"schema":ADOPTION_SCHEMA,"adaptation":row})))
}

async fn resolve_target_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    target: &CapabilityTarget,
) -> Result<bool, sqlx::Error> {
    match target.kind.as_str() {
        "native_tool" => {
            let cataloged: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM company_tool_catalog WHERE company_id=$1 AND tool_key=$2 AND active)",
            )
            .bind(company_id)
            .bind(&target.reference)
            .fetch_one(&mut **tx)
            .await?;
            if !cataloged {
                return Ok(false);
            }
            let mut registry = crate::tools::ToolRegistry::new();
            crate::tools::register_all_tools(&mut registry);
            Ok(registry.has(&target.reference))
        }
        "native_feature" => Ok(known_native_feature(&target.reference)),
        "company_skill" => {
            sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM company_skills WHERE company_id=$1 AND slug=$2 AND lifecycle='promoted')",
            )
            .bind(company_id)
            .bind(&target.reference)
            .fetch_one(&mut **tx)
            .await
        }
        "workflow_definition" => {
            sqlx::query_scalar(
                r#"SELECT EXISTS(
                       SELECT 1 FROM company_workflow_definitions definition
                       WHERE definition.company_id=$1 AND definition.slug=$2
                         AND definition.archived_at IS NULL
                         AND EXISTS(
                           SELECT 1 FROM company_workflow_definition_versions version
                           JOIN LATERAL (
                             SELECT status
                             FROM company_workflow_definition_promotion_events event
                             WHERE event.version_id=version.id
                             ORDER BY event.sequence DESC LIMIT 1
                           ) promotion ON promotion.status='promoted'
                           WHERE version.company_id=$1
                             AND version.definition_id=definition.id
                             AND ($3::text IS NULL OR version.version::text=$3)
                         )
                     )"#,
            )
            .bind(company_id)
            .bind(&target.reference)
            .bind(target.version.as_deref())
            .fetch_one(&mut **tx)
            .await
        }
        "connector" => {
            sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM company_connectors WHERE company_id=$1 AND (connector_key=$2 OR provider_key=$2) AND status NOT IN ('disabled','error'))",
            )
            .bind(company_id)
            .bind(&target.reference)
            .fetch_one(&mut **tx)
            .await
        }
        "external_adapter" => {
            sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM company_external_adapter_installs WHERE company_id=$1 AND package_name=$2 AND status='verified' AND ($3::text IS NULL OR package_version=$3))",
            )
            .bind(company_id)
            .bind(&target.reference)
            .bind(target.version.as_deref())
            .fetch_one(&mut **tx)
            .await
        }
        "universal_extension" => {
            sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM company_extensions WHERE company_id=$1 AND extension_id=$2 AND status='trusted' AND ($3::text IS NULL OR version=$3))",
            )
            .bind(company_id)
            .bind(&target.reference)
            .bind(target.version.as_deref())
            .fetch_one(&mut **tx)
            .await
        }
        _ => Ok(false),
    }
}

fn known_native_feature(reference: &str) -> bool {
    native_port_for_target(reference)
        || matches!(
            reference,
            "acp_server_mode"
                | "agent_budgets"
                | "agent_chat_final_output_projection"
                | "agent_red_squigglies"
                | "bead_correlation"
                | "base64"
                | "board"
                | "codex_loop"
                | "company_gateway"
                | "company_memory_append"
                | "company_memory_search"
                | "company_os_gateway_transports"
                | "company_ralph"
                | "company_scoped_routes"
                | "company_search"
                | "company_skills"
                | "company_workspace_session_run"
                | "context_map_peek"
                | "context_policy"
                | "daemon_scheduler"
                | "datetime"
                | "dialogue_store"
                | "extension_policy"
                | "extension_telemetry"
                | "hash"
                | "governed_diff_review"
                | "hsm_extension_conformance"
                | "hsm_extension_manifest.v1"
                | "memory_engine"
                | "markdown"
                | "model_gateway"
                | "notification_connectors"
                | "observability"
                | "production_readiness"
                | "provider_recovery"
                | "reading_generation"
                | "reading_store"
                | "requires_human"
                | "review_annotations"
                | "review_artifacts"
                | "routines"
                | "run_advisor"
                | "run_execution_events"
                | "run_fork"
                | "run_fork_execution"
                | "run_story"
                | "run_story_evidence_rail"
                | "run_story_node_tree"
                | "runtime_console"
                | "runtime_invariants"
                | "search_files"
                | "sentinel"
                | "spend"
                | "squads"
                | "tasks"
                | "tenant_isolation_audit"
                | "trace_skill_promotion"
                | "traces"
                | "trigger_delivery"
                | "trigger_subscriptions"
                | "url"
                | "uuid"
                | "vcs_broker"
                | "wait_poller"
                | "web_run"
                | "webauthn"
                | "workflow_authoring_preview"
                | "workflow_parallel"
                | "workspace_files"
        )
}

fn canonical_digest(value: &Value) -> Result<String, (StatusCode, Json<Value>)> {
    let bytes =
        serde_json::to_vec(value).map_err(|error| super::db_err("DSH validation digest", error))?;
    Ok(format!("sha256:{:x}", Sha256::digest(bytes)))
}

async fn validate_adoption(
    State(st): State<ConsoleState>,
    Path((company_id, adaptation_id)): Path<(Uuid, String)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<LifecycleBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    admission.require_company(company_id)?;
    let entry = find_adaptation(&adaptation_id).map_err(not_found)?;
    let pool = st.company_db.as_ref().ok_or_else(super::no_db)?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| super::db_err("DSH adaptation validate", error))?;
    super::http_api::lock_mutation_authority_tx(&mut tx, company_id, ADAPTATION_SCOPE).await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        ADAPTATION_SCOPE,
    )
    .await?;
    let previous = fetch_adoption_tx(&mut tx, company_id, &entry.id)
        .await
        .map_err(|error| super::db_err("DSH adaptation validate lookup", error))?
        .ok_or_else(|| not_found("adaptation has not been prepared".to_string()))?;
    if previous.version != body.expected_version {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({"error":"adaptation version conflict","current_version":previous.version})),
        ));
    }
    if matches!(previous.lifecycle.as_str(), "available" | "blocked") {
        return Err((
            StatusCode::CONFLICT,
            Json(
                json!({"error":"adaptation cannot be validated from its current lifecycle","lifecycle":previous.lifecycle}),
            ),
        ));
    }
    if previous.effect_class != entry.effect_class {
        return Err((
            StatusCode::CONFLICT,
            Json(
                json!({"error":"catalog effect classification drifted; prepare the adaptation again"}),
            ),
        ));
    }
    let targets: Vec<CapabilityTarget> = serde_json::from_value(previous.targets.0.clone())
        .map_err(|error| super::db_err("DSH adaptation targets", error))?;
    let requested: Vec<String> =
        serde_json::from_value(previous.requested_permissions.0.clone())
            .map_err(|error| super::db_err("DSH adaptation permissions", error))?;
    let granted: Vec<String> = serde_json::from_value(previous.granted_permissions.0.clone())
        .map_err(|error| super::db_err("DSH adaptation grants", error))?;
    let mut target_results = Vec::with_capacity(targets.len());
    for target in &targets {
        let resolved = resolve_target_tx(&mut tx, company_id, target)
            .await
            .map_err(|error| super::db_err("DSH target resolution", error))?;
        target_results.push(json!({"target":target,"resolved":resolved}));
    }
    let all_targets_resolved = !target_results.is_empty()
        && target_results
            .iter()
            .all(|result| result["resolved"] == true);
    let permissions_valid = requested == granted;
    let budget_valid = previous.budget_policy.0.is_object()
        && previous
            .budget_policy
            .0
            .get("max_cost_cents")
            .and_then(Value::as_i64)
            .is_none_or(|value| value >= 0)
        && previous
            .budget_policy
            .0
            .get("max_tool_calls")
            .and_then(Value::as_i64)
            .is_none_or(|value| value >= 0);
    let approval_policy_valid =
        !effect_requires_human(&previous.effect_class) || previous.approval_required;
    let provenance_valid =
        previous.provenance.0.is_object() && previous.provenance.0.get("source").is_some();
    let license_valid = matches!(previous.license_status.as_str(), "not_required" | "cleared");
    let verdict = if all_targets_resolved
        && permissions_valid
        && budget_valid
        && approval_policy_valid
        && provenance_valid
        && license_valid
    {
        "pass"
    } else {
        "fail"
    };
    let validation_result = json!({
        "schema":"hsm.company_os.dsh_capability_validation.v1",
        "verdict":verdict,
        "catalog_commit":previous.catalog_commit,
        "effect_class":previous.effect_class,
        "targets":target_results,
        "gates":{
            "targets_resolved":all_targets_resolved,
            "permissions_valid":permissions_valid,
            "budget_policy_valid":budget_valid,
            "approval_policy_valid":approval_policy_valid,
            "provenance_valid":provenance_valid,
            "license_valid":license_valid,
        },
    });
    let validation_digest = canonical_digest(&validation_result)?;
    let next_lifecycle = if verdict == "pass" {
        "validated"
    } else {
        "candidate"
    };
    let row = sqlx::query_as::<_, AdoptionRow>(
        r#"UPDATE company_dsh_capability_adaptations
              SET lifecycle=$4,target_resolved=$5,validation_result=$6,
                  validation_digest=$7,validated_at=CASE WHEN $4='validated' THEN now() ELSE NULL END,
                  validated_by=CASE WHEN $4='validated' THEN $8 ELSE NULL END,
                  version=version+1,updated_at=now()
            WHERE company_id=$1 AND adaptation_id=$2 AND version=$3
            RETURNING id,company_id,adaptation_id,catalog_commit,targets,
              requested_permissions,granted_permissions,effect_class,lifecycle,
              budget_policy,approval_required,license_status,provenance,target_resolved,
              validation_result,validation_digest,validated_at::text,validated_by,
              promoted_at::text,promoted_by,version,created_at::text,updated_at::text"#,
    )
    .bind(company_id)
    .bind(&entry.id)
    .bind(body.expected_version)
    .bind(next_lifecycle)
    .bind(all_targets_resolved)
    .bind(SqlxJson(validation_result.clone()))
    .bind(&validation_digest)
    .bind(&actor)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| super::db_err("DSH adaptation validate write", error))?
    .ok_or_else(|| {
        (
            StatusCode::CONFLICT,
            Json(json!({"error":"adaptation version conflict"})),
        )
    })?;
    let event_type = if verdict == "pass" {
        "validation_passed"
    } else {
        "validation_failed"
    };
    record_transition_tx(
        &mut tx,
        &row,
        &actor,
        &governance,
        event_type,
        Some(&previous.lifecycle),
        body.expected_version,
        validation_result,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error| super::db_err("DSH adaptation validate commit", error))?;
    Ok(Json(json!({
        "schema":ADOPTION_SCHEMA,
        "available":false,
        "adaptation":row,
    })))
}

fn promotion_signing_payload(row: &AdoptionRow, reason: &str) -> Value {
    json!({
        "schema":"hsm.company_os.dsh_capability_promotion_decision.v1",
        "company_id":row.company_id,
        "adaptation_id":row.adaptation_id,
        "catalog_commit":row.catalog_commit,
        "expected_version":row.version,
        "effect_class":row.effect_class,
        "validation_digest":row.validation_digest,
        "approval_required":row.approval_required,
        "decision":"promote",
        "reason":reason,
    })
}

pub(crate) async fn promotion_signing_payload_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    adaptation_id: &str,
    expected_version: i64,
    reason: &str,
) -> Result<Value, (StatusCode, Json<Value>)> {
    let entry = find_adaptation(adaptation_id).map_err(not_found)?;
    let row = fetch_adoption_tx(tx, company_id, &entry.id)
        .await
        .map_err(|error| super::db_err("DSH promotion approval target", error))?
        .ok_or_else(|| not_found("adaptation has not been prepared".to_string()))?;
    if row.version != expected_version || row.lifecycle != "validated" {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({
                "error":"DSH promotion target is stale or not validated",
                "current_version":row.version,
                "lifecycle":row.lifecycle,
            })),
        ));
    }
    Ok(promotion_signing_payload(
        &row,
        &super::work_package_governance::redact_text(reason.trim()),
    ))
}

async fn promote_adoption(
    State(st): State<ConsoleState>,
    Path((company_id, adaptation_id)): Path<(Uuid, String)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<LifecycleBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    admission.require_company(company_id)?;
    let entry = find_adaptation(&adaptation_id).map_err(not_found)?;
    let pool = st.company_db.as_ref().ok_or_else(super::no_db)?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| super::db_err("DSH adaptation promote", error))?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::http_api::HUMAN_APPROVAL_SCOPE,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::http_api::HUMAN_APPROVAL_SCOPE,
    )
    .await?;
    let previous = fetch_adoption_tx(&mut tx, company_id, &entry.id)
        .await
        .map_err(|error| super::db_err("DSH adaptation promote lookup", error))?
        .ok_or_else(|| not_found("adaptation has not been prepared".to_string()))?;
    if previous.version != body.expected_version {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({"error":"adaptation version conflict","current_version":previous.version})),
        ));
    }
    if previous.lifecycle != "validated"
        || !previous.target_resolved
        || previous.validation_result.0["verdict"] != "pass"
        || previous.validation_digest.is_none()
        || !matches!(previous.license_status.as_str(), "not_required" | "cleared")
    {
        return Err((
            StatusCode::CONFLICT,
            Json(
                json!({"error":"adaptation requires current passing validation, resolved targets, and license clearance before promotion"}),
            ),
        ));
    }
    let Some(human_authority) = super::tool_call_approvals::active_human_decider_authority_tx(
        &mut tx,
        company_id,
        &actor,
        &governance,
    )
    .await
    .map_err(|error| super::db_err("DSH promotion human authority", error))?
    else {
        let refusal = super::tool_call_approvals::human_membership_required();
        drop(tx);
        super::http_worker::record_governance_refusal(
            &st,
            company_id,
            &actor,
            "dsh_adaptation_promotion_refused",
            "dsh_capability_adaptation",
            adaptation_id.clone(),
            refusal.0,
            &refusal.1 .0,
        )
        .await;
        return Err(refusal);
    };
    let required_authority =
        super::agent_oversight::required_authority_for_effect_class(&previous.effect_class);
    if let Some(refusal) = super::agent_oversight::effect_authority_refusal(
        &previous.effect_class,
        &human_authority.role,
        "promoting a capability adaptation",
    ) {
        drop(tx);
        super::http_worker::record_governance_refusal(
            &st,
            company_id,
            &actor,
            "dsh_adaptation_promotion_refused",
            "dsh_capability_adaptation",
            adaptation_id.clone(),
            refusal.0,
            &refusal.1 .0,
        )
        .await;
        return Err(refusal);
    }
    let reason = super::work_package_governance::redact_text(body.reason.trim());
    let payload = promotion_signing_payload(&previous, &reason);
    let assertion = super::webauthn_api::verify_human_approval_tx(
        &mut tx,
        company_id,
        &actor,
        body.webauthn_ceremony_id,
        body.webauthn_response.as_ref(),
        &payload,
    )
    .await?;
    if previous.approval_required && assertion.is_none() {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({
                "error":"this adaptation effect requires a payload-bound WebAuthn human approval",
                "approval_payload":payload,
            })),
        ));
    }
    let approval_evidence = assertion
        .as_ref()
        .map(super::webauthn_api::assertion_receipt_evidence);
    let row = sqlx::query_as::<_, AdoptionRow>(
        r#"UPDATE company_dsh_capability_adaptations
              SET lifecycle='available',promoted_at=now(),promoted_by=$4,
                  version=version+1,updated_at=now()
            WHERE company_id=$1 AND adaptation_id=$2 AND version=$3
              AND lifecycle='validated' AND target_resolved
              AND validation_result->>'verdict'='pass'
              AND validation_digest IS NOT NULL
              AND license_status IN ('not_required','cleared')
            RETURNING id,company_id,adaptation_id,catalog_commit,targets,
              requested_permissions,granted_permissions,effect_class,lifecycle,
              budget_policy,approval_required,license_status,provenance,target_resolved,
              validation_result,validation_digest,validated_at::text,validated_by,
              promoted_at::text,promoted_by,version,created_at::text,updated_at::text"#,
    )
    .bind(company_id)
    .bind(&entry.id)
    .bind(body.expected_version)
    .bind(&actor)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| super::db_err("DSH adaptation promote write", error))?
    .ok_or_else(|| {
        (
            StatusCode::CONFLICT,
            Json(json!({"error":"adaptation promotion preconditions changed"})),
        )
    })?;
    record_transition_tx(
        &mut tx,
        &row,
        &actor,
        &governance,
        "promoted",
        Some(&previous.lifecycle),
        body.expected_version,
        json!({
            "reason":reason,
            "validation_digest":row.validation_digest,
            "effect_class":previous.effect_class,
            "required_authority":required_authority,
            "human_authority":{
                "principal_token_id":human_authority.token_id,
                "membership_id":human_authority.membership_id,
                "human_identity_id":human_authority.human_identity_id,
                "role":human_authority.role,
            },
            "human_approval":approval_evidence,
        }),
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error| super::db_err("DSH adaptation promote commit", error))?;
    Ok(Json(json!({
        "schema":ADOPTION_SCHEMA,
        "available":true,
        "adaptation":row,
    })))
}

async fn disable_adoption(
    State(st): State<ConsoleState>,
    Path((company_id, adaptation_id)): Path<(Uuid, String)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<LifecycleBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    admission.require_company(company_id)?;
    let entry = find_adaptation(&adaptation_id).map_err(not_found)?;
    let pool = st.company_db.as_ref().ok_or_else(super::no_db)?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| super::db_err("DSH adaptation disable", error))?;
    super::http_api::lock_mutation_authority_tx(&mut tx, company_id, ADAPTATION_SCOPE).await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        ADAPTATION_SCOPE,
    )
    .await?;
    let previous = fetch_adoption_tx(&mut tx, company_id, &entry.id)
        .await
        .map_err(|error| super::db_err("DSH adaptation disable lookup", error))?
        .ok_or_else(|| not_found("adaptation has not been prepared".to_string()))?;
    if previous.version != body.expected_version {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({"error":"adaptation version conflict","current_version":previous.version})),
        ));
    }
    let reason = super::work_package_governance::redact_text(body.reason.trim());
    if reason.is_empty() {
        return Err(super::bad_request("disable reason is required"));
    }
    let row = sqlx::query_as::<_, AdoptionRow>(
        r#"UPDATE company_dsh_capability_adaptations
              SET lifecycle='disabled',promoted_at=NULL,promoted_by=NULL,
                  version=version+1,updated_at=now()
            WHERE company_id=$1 AND adaptation_id=$2 AND version=$3
            RETURNING id,company_id,adaptation_id,catalog_commit,targets,
              requested_permissions,granted_permissions,effect_class,lifecycle,
              budget_policy,approval_required,license_status,provenance,target_resolved,
              validation_result,validation_digest,validated_at::text,validated_by,
              promoted_at::text,promoted_by,version,created_at::text,updated_at::text"#,
    )
    .bind(company_id)
    .bind(&entry.id)
    .bind(body.expected_version)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| super::db_err("DSH adaptation disable write", error))?
    .ok_or_else(|| {
        (
            StatusCode::CONFLICT,
            Json(json!({"error":"adaptation version conflict"})),
        )
    })?;
    record_transition_tx(
        &mut tx,
        &row,
        &actor,
        &governance,
        "disabled",
        Some(&previous.lifecycle),
        body.expected_version,
        json!({"reason":reason}),
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error| super::db_err("DSH adaptation disable commit", error))?;
    Ok(Json(json!({
        "schema":ADOPTION_SCHEMA,
        "available":false,
        "adaptation":row,
    })))
}

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route("/api/company/dsh-adaptations", get(list_adaptations))
        .route("/api/company/dsh-native-ports", get(list_native_ports))
        .route(
            "/api/company/dsh-adaptations/:adaptation_id",
            get(get_adaptation),
        )
        .route(
            "/api/company/companies/:company_id/dsh-adaptations",
            get(list_company_adoptions),
        )
        .route(
            "/api/company/companies/:company_id/dsh-adaptations/:adaptation_id/prepare",
            post(prepare_adoption),
        )
        .route(
            "/api/company/companies/:company_id/dsh-adaptations/:adaptation_id/validate",
            post(validate_adoption),
        )
        .route(
            "/api/company/companies/:company_id/dsh-adaptations/:adaptation_id/promote",
            post(promote_adoption),
        )
        .route(
            "/api/company/companies/:company_id/dsh-adaptations/:adaptation_id/disable",
            post(disable_adoption),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checked_in_catalog_is_exhaustive_and_truthful() {
        let catalog = catalog().expect("valid catalog");
        assert_eq!(catalog.entries.len(), 95);
        assert_eq!(
            catalog
                .entries
                .iter()
                .filter(|entry| entry.status == "native_equivalent")
                .count(),
            48
        );
        assert_eq!(
            catalog
                .entries
                .iter()
                .filter(|entry| entry.status == "blocked")
                .count(),
            7
        );
        assert_eq!(
            catalog
                .entries
                .iter()
                .filter(|entry| entry.status == "candidate")
                .count(),
            0
        );
        assert!(catalog.entries.iter().any(|entry| {
            entry.name == "dsh-tool-calculator"
                && entry.native_refs == ["calculator"]
                && entry.status == "native_equivalent"
        }));
        assert!(catalog.entries.iter().any(|entry| {
            entry.name == "dsh-custom-tool" && entry.status == "blocked" && entry.blocker.is_some()
        }));
    }

    #[test]
    fn query_filters_do_not_conflate_candidates_with_native_capabilities() {
        let catalog = catalog().expect("valid catalog");
        let query = CatalogQuery {
            status: Some("native_equivalent".to_string()),
            q: Some("calculator".to_string()),
            ..CatalogQuery::default()
        };
        let matches: Vec<_> = catalog
            .entries
            .iter()
            .filter(|entry| matches_query(entry, &query))
            .collect();
        // `dsh-toolkit` also carries `calculator` in its `native_refs`, so it
        // matches the text needle — but it is `partial_equivalent`, and the
        // status filter must exclude it. That exclusion is the whole point of
        // this test, so pin both sides by identity rather than by a bare count:
        // a count alone cannot tell "the filter worked" from "the catalog
        // gained or lost an unrelated entry".
        assert_eq!(
            matches
                .iter()
                .map(|entry| entry.name.as_str())
                .collect::<Vec<_>>(),
            ["dsh-tool-calculator"]
        );
        assert!(matches
            .iter()
            .all(|entry| entry.status == "native_equivalent"));
        assert!(
            catalog
                .entries
                .iter()
                .any(|entry| entry.name == "dsh-toolkit"
                    && entry.native_refs.iter().any(|r| r == "calculator")
                    && entry.status != "native_equivalent"),
            "dsh-toolkit must stay a native_refs-matching, status-excluded candidate"
        );
    }

    #[test]
    fn consequential_catalog_effects_carry_scopes_and_human_approval() {
        let catalog = catalog().expect("valid catalog");
        let notification = catalog
            .entries
            .iter()
            .find(|entry| entry.name == "dsh-notification")
            .expect("notification mapping");
        assert!(effect_requires_human(&notification.effect_class));
        assert_eq!(
            required_permissions(notification),
            [super::super::work_package_governance::SCOPE_CONNECTORS]
        );

        let calculator = catalog
            .entries
            .iter()
            .find(|entry| entry.name == "dsh-tool-calculator")
            .expect("calculator mapping");
        assert!(!effect_requires_human(&calculator.effect_class));
        assert!(required_permissions(calculator).is_empty());
    }

    #[test]
    fn native_catalog_targets_resolve_only_through_explicit_native_seams() {
        let catalog = catalog().expect("valid catalog");
        let calculator = catalog
            .entries
            .iter()
            .find(|entry| entry.name == "dsh-tool-calculator")
            .expect("calculator mapping");
        assert_eq!(derived_targets(calculator)[0].kind, "native_tool");

        let focus_chat = catalog
            .entries
            .iter()
            .find(|entry| entry.name == "dsh-focus-chat")
            .expect("focus-chat mapping");
        let target = &derived_targets(focus_chat)[0];
        assert_eq!(target.kind, "native_feature");
        assert!(known_native_feature(&target.reference));
        assert!(!known_native_feature("unreviewed_dynamic_feature"));
    }

    #[test]
    fn all_twenty_gap_ports_have_validated_targets_and_matching_fidelity() {
        let catalog = catalog().expect("valid catalog");
        let ports = native_ports().expect("valid native ports");
        assert_eq!(ports.ports.len(), 20);
        for port in &ports.ports {
            let entry = catalog
                .entries
                .iter()
                .find(|entry| entry.id == port.adaptation_id)
                .expect("port catalog entry");
            assert!(entry.native_refs.contains(&port.target_ref));
            assert!(known_native_feature(&port.target_ref));
            assert_eq!(entry.effect_class, port.validation.effect_class);
            assert_eq!(
                entry.status,
                if port.fidelity == "native" {
                    "native_equivalent"
                } else {
                    "partial_equivalent"
                }
            );
        }
    }
}
