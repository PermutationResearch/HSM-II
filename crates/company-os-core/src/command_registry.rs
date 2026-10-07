//! Typed command-registry contract for the stable `scripts/` compatibility layer.
//!
//! The registry makes script ownership and execution policy reviewable without
//! turning shell files into the source of truth for business or governance rules.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

pub const COMMAND_REGISTRY_SCHEMA: &str = "hsm.company_os.command_registry.v1";
pub const COMMAND_EXECUTION_RECEIPT_SCHEMA: &str = "hsm.company_os.command_execution_receipt.v1";
pub const COMMAND_EXECUTION_RECEIPT_SCHEMA_DOCUMENT: &str =
    "schemas/company_os_command_execution_receipt.v1.json";
pub const COMMAND_INVENTORY_PREFIXES: [&str; 3] = ["company-os", "company_os", "companyos"];

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CommandRegistry {
    pub schema: String,
    pub schema_document: String,
    pub inventory: InventoryRule,
    pub verification_profiles: Vec<CapabilityVerificationProfile>,
    pub commands: Vec<RegisteredCommand>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct InventoryRule {
    pub root: String,
    pub filename_prefixes: Vec<String>,
    pub expected_count: usize,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RegisteredCommand {
    pub id: String,
    pub version: String,
    pub path: String,
    pub capability: Capability,
    pub classification: Classification,
    pub owner: String,
    pub inputs: Vec<String>,
    pub outputs: Vec<String>,
    pub side_effects: Vec<SideEffect>,
    pub authority: Authority,
    pub approval_class: ApprovalClass,
    pub timeout: TimeoutPolicy,
    pub retry_policy: RetryPolicy,
    pub idempotency: IdempotencyPolicy,
    pub receipt_schema: String,
    pub test_tier: TestTier,
    pub deprecation: Deprecation,
    pub migration: Migration,
    /// Executable, typed operations exposed by this compatibility path.
    ///
    /// The inventory entry remains path-based so migration coverage is
    /// reproducible. These operation ids are the stable execution identities
    /// that the command runner records in receipts.
    #[serde(default)]
    pub execution: Vec<ExecutionOperation>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ExecutionOperation {
    pub id: String,
    pub version: String,
    /// Arguments prepended to the compatibility path's arguments when the
    /// typed target is invoked. This is routing metadata, not shell text.
    pub argv: Vec<String>,
    pub inputs: Vec<String>,
    pub outputs: Vec<String>,
    pub side_effects: Vec<SideEffect>,
    pub authority: Authority,
    pub approval_class: ApprovalClass,
    pub timeout: TimeoutPolicy,
    pub retry_policy: RetryPolicy,
    pub idempotency: IdempotencyPolicy,
    pub receipt_schema: String,
    #[serde(default)]
    pub stdio: StdioMode,
}

/// The six standard verification commands owned by one capability.
///
/// Unit/contract/integration/e2e describe resource scope. Replay and parity
/// are orthogonal recovery and compatibility proofs, but are first-class
/// commands so migrations cannot hide them in prose.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CapabilityVerificationProfile {
    pub capability: Capability,
    pub owner: String,
    pub commands: Vec<VerificationCommand>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct VerificationCommand {
    pub kind: VerificationKind,
    pub argv: Vec<String>,
    pub evidence: Vec<String>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum VerificationKind {
    Unit,
    Contract,
    Integration,
    E2e,
    Replay,
    Parity,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Capability {
    RuntimeLifecycle,
    GovernanceAdmission,
    LedgerEvidenceReceipts,
    EvaluationMetaHarness,
    IntegrationsAdapters,
    DistributionOperations,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Classification {
    PublicCommand,
    CompatibilityWrapper,
    ReusableLibrary,
    SideEffectAdapter,
    ContractVerifierTest,
    IntegrationE2eTest,
    OneOffMigrationTool,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum SideEffect {
    None,
    Delegated,
    Filesystem,
    Process,
    Network,
    Database,
    Git,
    ExternalSystem,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Authority {
    ReadOnly,
    LocalWorkspaceWrite,
    LedgerMutation,
    ExternalSideEffect,
    PrivilegedRuntime,
    Delegated,
    NotApplicable,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ApprovalClass {
    None,
    OnMutation,
    OnExternalSideEffect,
    Required,
    Delegated,
    NotApplicable,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum StdioMode {
    #[default]
    Captured,
    Streaming,
    Interactive,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "mode", rename_all = "kebab-case", deny_unknown_fields)]
pub enum TimeoutPolicy {
    Fixed { seconds: u64 },
    Delegated,
    NotApplicable,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RetryPolicy {
    pub strategy: RetryStrategy,
    pub max_attempts: u32,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum RetryStrategy {
    None,
    BoundedFixed,
    BoundedExponential,
    ImplementationManaged,
    NotApplicable,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct IdempotencyPolicy {
    pub mode: IdempotencyMode,
    pub key_source: Option<String>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum IdempotencyMode {
    Inherent,
    Keyed,
    NonIdempotent,
    Delegated,
    NotApplicable,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum TestTier {
    Unit,
    Contract,
    Integration,
    E2e,
    NotApplicable,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Deprecation {
    pub status: DeprecationStatus,
    pub replacement: Option<String>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum DeprecationStatus {
    Active,
    FrozenCompatibility,
    Deprecated,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Migration {
    pub status: MigrationStatus,
    pub typed_target: Option<String>,
    pub parity_test: Option<String>,
    pub usage_evidence: Option<String>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum MigrationStatus {
    ScriptOwned,
    TypedImplementation,
    Library,
    TestOnly,
    MigrationOnly,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct ValidationReport {
    pub errors: Vec<String>,
}

impl ValidationReport {
    pub fn is_ok(&self) -> bool {
        self.errors.is_empty()
    }
}

impl CommandRegistry {
    pub fn load(path: &Path) -> Result<Self> {
        let bytes = fs::read(path)
            .with_context(|| format!("failed to read command registry {}", path.display()))?;
        serde_json::from_slice(&bytes)
            .with_context(|| format!("failed to parse command registry {}", path.display()))
    }

    #[allow(
        clippy::excessive_nesting,
        reason = "registry validation reports every field error"
    )]
    pub fn validate(&self, repository_root: &Path) -> ValidationReport {
        let mut errors = Vec::new();
        if self.schema != COMMAND_REGISTRY_SCHEMA {
            errors.push(format!(
                "schema must be {COMMAND_REGISTRY_SCHEMA:?}, got {:?}",
                self.schema
            ));
        }
        require_existing_path(
            repository_root,
            Some(&self.schema_document),
            "registry",
            "schema_document",
            &mut errors,
        );
        if self.inventory.root != "scripts" {
            errors.push("inventory.root must remain `scripts` for registry v1".to_owned());
        }
        let configured_prefixes: BTreeSet<_> = self
            .inventory
            .filename_prefixes
            .iter()
            .map(String::as_str)
            .collect();
        let required_prefixes: BTreeSet<_> = COMMAND_INVENTORY_PREFIXES.into_iter().collect();
        if configured_prefixes != required_prefixes
            || self.inventory.filename_prefixes.len() != COMMAND_INVENTORY_PREFIXES.len()
        {
            errors.push(format!(
                "inventory.filename_prefixes must be exactly {:?}",
                COMMAND_INVENTORY_PREFIXES
            ));
        }

        let discovered = match discover_inventory(repository_root, &self.inventory) {
            Ok(paths) => paths,
            Err(error) => {
                errors.push(error.to_string());
                BTreeSet::new()
            }
        };
        if discovered.len() != self.inventory.expected_count {
            errors.push(format!(
                "inventory expected {} files but discovered {}",
                self.inventory.expected_count,
                discovered.len()
            ));
        }

        let mut ids = BTreeSet::new();
        let mut paths = BTreeMap::<String, usize>::new();
        for (index, command) in self.commands.iter().enumerate() {
            let label = format!("commands[{index}] ({})", command.path);
            if command.id.trim().is_empty() {
                errors.push(format!("{label}: id must not be empty"));
            } else if !ids.insert(command.id.clone()) {
                errors.push(format!("{label}: duplicate id {:?}", command.id));
            }
            let expected_id = format!("script:{}", command.path);
            if command.id != expected_id {
                errors.push(format!(
                    "{label}: id must be the stable path-derived id {expected_id:?}"
                ));
            }
            if command.version.split('.').count() != 3
                || command
                    .version
                    .split('.')
                    .any(|part| part.is_empty() || part.parse::<u64>().is_err())
            {
                errors.push(format!(
                    "{label}: version must be numeric semantic version x.y.z"
                ));
            }
            *paths.entry(command.path.clone()).or_default() += 1;

            for (field, values) in [("inputs", &command.inputs), ("outputs", &command.outputs)] {
                if values.is_empty() || values.iter().any(|value| value.trim().is_empty()) {
                    errors.push(format!("{label}: {field} must contain non-empty values"));
                }
            }
            if command.owner.trim().is_empty() {
                errors.push(format!("{label}: owner must not be empty"));
            }
            if command.side_effects.is_empty() {
                errors.push(format!("{label}: side_effects must be explicit"));
            }
            if command.side_effects.contains(&SideEffect::None) && command.side_effects.len() != 1 {
                errors.push(format!(
                    "{label}: `none` cannot be combined with side effects"
                ));
            }
            if command.receipt_schema.trim().is_empty() {
                errors.push(format!(
                    "{label}: receipt_schema must be explicit (use `none`)"
                ));
            }
            if matches!(&command.timeout, TimeoutPolicy::Fixed { seconds: 0 }) {
                errors.push(format!("{label}: fixed timeout must be greater than zero"));
            }
            if command.retry_policy.max_attempts == 0 {
                errors.push(format!("{label}: retry max_attempts must be at least one"));
            }
            if command.retry_policy.strategy == RetryStrategy::None
                && command.retry_policy.max_attempts != 1
            {
                errors.push(format!(
                    "{label}: retry strategy `none` requires max_attempts=1"
                ));
            }
            if command.idempotency.mode == IdempotencyMode::Keyed
                && command
                    .idempotency
                    .key_source
                    .as_deref()
                    .is_none_or(str::is_empty)
            {
                errors.push(format!("{label}: keyed idempotency requires key_source"));
            }
            if command.deprecation.status == DeprecationStatus::Deprecated
                && command.deprecation.replacement.is_none()
            {
                errors.push(format!("{label}: deprecated command requires replacement"));
            }
            if command.deprecation.status == DeprecationStatus::Deprecated {
                require_existing_path(
                    repository_root,
                    command.deprecation.replacement.as_deref(),
                    &label,
                    "replacement",
                    &mut errors,
                );
            }
            match command.classification {
                Classification::ContractVerifierTest if command.test_tier != TestTier::Contract => {
                    errors.push(format!("{label}: contract test must declare contract tier"));
                }
                Classification::IntegrationE2eTest if command.test_tier != TestTier::E2e => {
                    errors.push(format!(
                        "{label}: integration/e2e test must declare e2e tier"
                    ));
                }
                Classification::ContractVerifierTest | Classification::IntegrationE2eTest
                    if command.migration.status != MigrationStatus::TestOnly =>
                {
                    errors.push(format!(
                        "{label}: test command must have test-only migration status"
                    ));
                }
                Classification::ReusableLibrary
                    if command.migration.status != MigrationStatus::Library =>
                {
                    errors.push(format!(
                        "{label}: reusable library must have library migration status"
                    ));
                }
                Classification::OneOffMigrationTool
                    if command.migration.status != MigrationStatus::MigrationOnly =>
                {
                    errors.push(format!(
                        "{label}: one-off tool must have migration-only status"
                    ));
                }
                _ => {}
            }
            if command.migration.status == MigrationStatus::TypedImplementation {
                require_existing_path(
                    repository_root,
                    command.migration.typed_target.as_deref(),
                    &label,
                    "typed_target",
                    &mut errors,
                );
                require_existing_path(
                    repository_root,
                    command.migration.parity_test.as_deref(),
                    &label,
                    "parity_test",
                    &mut errors,
                );
            }

            let mut execution_ids = BTreeSet::new();
            for operation in &command.execution {
                let operation_label = format!("{label} execution ({})", operation.id);
                if operation.id.trim().is_empty() || !execution_ids.insert(operation.id.clone()) {
                    errors.push(format!(
                        "{operation_label}: operation id must be non-empty and unique"
                    ));
                }
                if operation.version.split('.').count() != 3
                    || operation
                        .version
                        .split('.')
                        .any(|part| part.is_empty() || part.parse::<u64>().is_err())
                {
                    errors.push(format!(
                        "{operation_label}: version must be numeric semantic version x.y.z"
                    ));
                }
                if operation.argv.is_empty()
                    || operation
                        .argv
                        .iter()
                        .any(|argument| argument.trim().is_empty())
                {
                    errors.push(format!(
                        "{operation_label}: argv must contain non-empty arguments"
                    ));
                }
                for (field, values) in [
                    ("inputs", &operation.inputs),
                    ("outputs", &operation.outputs),
                ] {
                    if values.is_empty() || values.iter().any(|value| value.trim().is_empty()) {
                        errors.push(format!(
                            "{operation_label}: {field} must contain non-empty values"
                        ));
                    }
                }
                if operation.side_effects.is_empty() {
                    errors.push(format!("{operation_label}: side_effects must be explicit"));
                }
                if operation.side_effects.contains(&SideEffect::None)
                    && operation.side_effects.len() != 1
                {
                    errors.push(format!(
                        "{operation_label}: `none` cannot be combined with side effects"
                    ));
                }
                if operation.receipt_schema.trim().is_empty()
                    || operation.receipt_schema == "none"
                    || operation.receipt_schema != COMMAND_EXECUTION_RECEIPT_SCHEMA
                {
                    errors.push(format!(
                        "{operation_label}: executable operation requires receipt schema {COMMAND_EXECUTION_RECEIPT_SCHEMA:?}"
                    ));
                }
                if matches!(
                    operation.timeout,
                    TimeoutPolicy::Delegated | TimeoutPolicy::NotApplicable
                ) {
                    errors.push(format!(
                        "{operation_label}: executable operation requires an explicit timeout"
                    ));
                }
                if operation.retry_policy.max_attempts == 0
                    || matches!(
                        operation.retry_policy.strategy,
                        RetryStrategy::ImplementationManaged | RetryStrategy::NotApplicable
                    )
                {
                    errors.push(format!(
                        "{operation_label}: executable operation requires a bounded retry policy"
                    ));
                }
                if operation.retry_policy.strategy == RetryStrategy::None
                    && operation.retry_policy.max_attempts != 1
                {
                    errors.push(format!(
                        "{operation_label}: retry strategy `none` requires max_attempts=1"
                    ));
                }
                if matches!(
                    operation.idempotency.mode,
                    IdempotencyMode::Delegated | IdempotencyMode::NotApplicable
                ) {
                    errors.push(format!(
                        "{operation_label}: executable operation requires explicit idempotency"
                    ));
                }
                if operation.idempotency.mode == IdempotencyMode::Keyed
                    && operation
                        .idempotency
                        .key_source
                        .as_deref()
                        .is_none_or(str::is_empty)
                {
                    errors.push(format!(
                        "{operation_label}: keyed idempotency requires key_source"
                    ));
                }
                if matches!(operation.authority, Authority::Delegated)
                    || matches!(operation.approval_class, ApprovalClass::Delegated)
                {
                    errors.push(format!(
                        "{operation_label}: executable operation cannot delegate authority or approval"
                    ));
                }
                if matches!(
                    operation.stdio,
                    StdioMode::Streaming | StdioMode::Interactive
                ) && (operation.retry_policy.strategy != RetryStrategy::None
                    || operation.retry_policy.max_attempts != 1)
                {
                    errors.push(format!(
                        "{operation_label}: streaming or interactive stdio requires a single non-retried attempt"
                    ));
                }
                if command.migration.status != MigrationStatus::TypedImplementation {
                    errors.push(format!(
                        "{operation_label}: executable operations require typed-implementation migration status"
                    ));
                }
            }
        }

        let required_capabilities: BTreeSet<_> = [
            Capability::RuntimeLifecycle,
            Capability::GovernanceAdmission,
            Capability::LedgerEvidenceReceipts,
            Capability::EvaluationMetaHarness,
            Capability::IntegrationsAdapters,
            Capability::DistributionOperations,
        ]
        .into_iter()
        .collect();
        let required_verification_kinds: BTreeSet<_> = [
            VerificationKind::Unit,
            VerificationKind::Contract,
            VerificationKind::Integration,
            VerificationKind::E2e,
            VerificationKind::Replay,
            VerificationKind::Parity,
        ]
        .into_iter()
        .collect();
        let mut profile_capabilities = BTreeSet::new();
        for (index, profile) in self.verification_profiles.iter().enumerate() {
            let label = format!("verification_profiles[{index}] ({:?})", profile.capability);
            if !profile_capabilities.insert(profile.capability) {
                errors.push(format!(
                    "{label}: duplicate capability verification profile"
                ));
            }
            if profile.owner.trim().is_empty() {
                errors.push(format!("{label}: owner must not be empty"));
            }
            if !self.commands.iter().any(|command| {
                command.capability == profile.capability && command.owner == profile.owner
            }) {
                errors.push(format!(
                    "{label}: owner must own at least one registered command in the capability"
                ));
            }
            let mut kinds = BTreeSet::new();
            for command in &profile.commands {
                if !kinds.insert(command.kind) {
                    errors.push(format!(
                        "{label}: duplicate {:?} verification command",
                        command.kind
                    ));
                }
                if command.argv.is_empty()
                    || command
                        .argv
                        .iter()
                        .any(|argument| argument.trim().is_empty())
                {
                    errors.push(format!(
                        "{label}: {:?} argv must contain non-empty arguments",
                        command.kind
                    ));
                }
                if command.evidence.is_empty() {
                    errors.push(format!(
                        "{label}: {:?} must declare evidence paths",
                        command.kind
                    ));
                }
                for evidence in &command.evidence {
                    require_existing_path(
                        repository_root,
                        Some(evidence),
                        &label,
                        "evidence",
                        &mut errors,
                    );
                }
            }
            if kinds != required_verification_kinds {
                errors.push(format!(
                    "{label}: commands must contain unit, contract, integration, e2e, replay, and parity exactly once"
                ));
            }
        }
        if profile_capabilities != required_capabilities {
            errors
                .push("verification_profiles must cover every capability exactly once".to_owned());
        }

        let registered: BTreeSet<_> = paths.keys().cloned().collect();
        for missing in discovered.difference(&registered) {
            errors.push(format!("unregistered inventory file: {missing}"));
        }
        for stale in registered.difference(&discovered) {
            errors.push(format!("stale or out-of-scope registry path: {stale}"));
        }
        for (path, count) in paths {
            if count != 1 {
                errors.push(format!("registry path {path:?} appears {count} times"));
            }
        }

        ValidationReport { errors }
    }

    /// Resolve a stable typed operation id to its migration entry and policy.
    pub fn resolve_execution(
        &self,
        operation_id: &str,
    ) -> Option<(&RegisteredCommand, &ExecutionOperation)> {
        self.commands.iter().find_map(|command| {
            command
                .execution
                .iter()
                .find(|operation| operation.id == operation_id)
                .map(|operation| (command, operation))
        })
    }
}

fn require_existing_path(
    root: &Path,
    value: Option<&str>,
    label: &str,
    field: &str,
    errors: &mut Vec<String>,
) {
    match value {
        Some(path) if root.join(path).is_file() => {}
        Some(path) => errors.push(format!("{label}: {field} does not exist: {path}")),
        None => errors.push(format!("{label}: typed implementation requires {field}")),
    }
}

#[allow(clippy::excessive_nesting, reason = "recursive inventory traversal")]
fn discover_inventory(root: &Path, rule: &InventoryRule) -> Result<BTreeSet<String>> {
    let inventory_root = root.join(&rule.root);
    let mut pending = vec![inventory_root.clone()];
    let mut paths = BTreeSet::new();

    while let Some(directory) = pending.pop() {
        for entry in fs::read_dir(&directory).with_context(|| {
            format!("failed to read inventory directory {}", directory.display())
        })? {
            let entry = entry?;
            let file_type = entry.file_type()?;
            if file_type.is_dir() {
                pending.push(entry.path());
            } else if file_type.is_file() {
                let file_name = entry.file_name();
                let file_name = file_name.to_string_lossy();
                if rule
                    .filename_prefixes
                    .iter()
                    .any(|prefix| file_name.starts_with(prefix))
                {
                    let relative = entry
                        .path()
                        .strip_prefix(root)
                        .expect("inventory entry must be below repository root")
                        .to_string_lossy()
                        .replace('\\', "/");
                    paths.insert(relative);
                }
            }
        }
    }
    Ok(paths)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn repository_root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
    }

    #[test]
    fn checked_in_registry_classifies_the_complete_inventory_once() {
        let root = repository_root();
        let registry =
            CommandRegistry::load(&root.join("config/company-os-command-registry.v1.json"))
                .expect("checked-in registry must parse");
        let report = registry.validate(&root);
        assert!(report.is_ok(), "registry errors: {:#?}", report.errors);
        assert_eq!(registry.commands.len(), registry.inventory.expected_count);

        for capability in [
            Capability::RuntimeLifecycle,
            Capability::GovernanceAdmission,
            Capability::LedgerEvidenceReceipts,
            Capability::EvaluationMetaHarness,
            Capability::IntegrationsAdapters,
            Capability::DistributionOperations,
        ] {
            assert!(
                registry
                    .commands
                    .iter()
                    .any(|entry| entry.capability == capability),
                "checked-in registry must represent {capability:?}"
            );
        }

        for classification in [
            Classification::PublicCommand,
            Classification::CompatibilityWrapper,
            Classification::ReusableLibrary,
            Classification::SideEffectAdapter,
            Classification::ContractVerifierTest,
            Classification::IntegrationE2eTest,
            Classification::OneOffMigrationTool,
        ] {
            assert!(
                registry
                    .commands
                    .iter()
                    .any(|entry| entry.classification == classification),
                "checked-in registry must represent {classification:?}"
            );
        }
    }

    #[test]
    fn duplicate_paths_and_missing_inventory_entries_are_rejected() {
        let root = repository_root();
        let mut registry =
            CommandRegistry::load(&root.join("config/company-os-command-registry.v1.json"))
                .expect("checked-in registry must parse");
        registry.commands[1].path = registry.commands[0].path.clone();
        let report = registry.validate(&root);
        assert!(
            report
                .errors
                .iter()
                .any(|error| error.contains("appears 2 times")),
            "expected duplicate-path error, got {:#?}",
            report.errors
        );
        assert!(
            report
                .errors
                .iter()
                .any(|error| error.contains("unregistered inventory file")),
            "expected missing-inventory error, got {:#?}",
            report.errors
        );
    }
}
