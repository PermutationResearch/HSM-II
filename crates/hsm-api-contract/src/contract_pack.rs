//! Regenerable contract-pack DAGs for volatile adapters and plugins.
//!
//! Contract packs describe deterministic derivation and reconciliation. They
//! do not execute recipes, write files, or grant authority.

use crate::extension::canonical_input_digest;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

pub const REGENERABLE_CONTRACT_PACK_SCHEMA: &str = "hsm.company_os.regenerable_contract_pack.v1";
pub const CONTRACT_RECONCILIATION_PACK_SCHEMA: &str =
    "hsm.company_os.contract_reconciliation_pack.v1";

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContractTargetClass {
    Adapter,
    Plugin,
    Schema,
    Documentation,
    TestFixture,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContractNodeKind {
    Source,
    Generated,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ContractRecipe {
    pub generator: String,
    pub version: String,
    #[serde(default)]
    pub parameters: Value,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ContractNode {
    pub id: String,
    pub kind: ContractNodeKind,
    pub path: String,
    pub digest: String,
    #[serde(default)]
    pub depends_on: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recipe: Option<ContractRecipe>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RegenerableContractPack {
    pub schema: String,
    pub id: String,
    pub version: String,
    pub target_class: ContractTargetClass,
    pub design_documents: Vec<String>,
    pub nodes: Vec<ContractNode>,
    pub digest: String,
}

impl RegenerableContractPack {
    pub fn validate(&self) -> Result<(), ContractPackError> {
        if self.schema != REGENERABLE_CONTRACT_PACK_SCHEMA {
            return Err(invalid(
                "schema",
                format!("expected {REGENERABLE_CONTRACT_PACK_SCHEMA}"),
            ));
        }
        validate_identifier("id", &self.id)?;
        validate_identifier("version", &self.version)?;
        if self.design_documents.is_empty() {
            return Err(invalid(
                "designDocuments",
                "must identify at least one authoritative design source",
            ));
        }
        if self.nodes.is_empty() || self.nodes.len() > 512 {
            return Err(invalid("nodes", "must contain 1..=512 nodes"));
        }
        let mut seen_ids = BTreeSet::new();
        let mut seen_paths = BTreeSet::new();
        let mut prior = BTreeSet::new();
        for node in &self.nodes {
            validate_identifier("nodes.id", &node.id)?;
            validate_relative_path("nodes.path", &node.path)?;
            validate_digest("nodes.digest", &node.digest)?;
            if !seen_ids.insert(node.id.clone()) {
                return Err(invalid("nodes.id", format!("duplicate node {}", node.id)));
            }
            if !seen_paths.insert(node.path.clone()) {
                return Err(invalid(
                    "nodes.path",
                    format!("duplicate path {}", node.path),
                ));
            }
            if node
                .depends_on
                .iter()
                .any(|dependency| !prior.contains(dependency))
            {
                return Err(invalid(
                    "nodes.dependsOn",
                    "dependencies must refer to earlier nodes (topological order)",
                ));
            }
            match (node.kind, node.recipe.as_ref()) {
                (ContractNodeKind::Source, None) => {
                    if !node.depends_on.is_empty() {
                        return Err(invalid(
                            "nodes.dependsOn",
                            "authoritative source nodes cannot depend on generated material",
                        ));
                    }
                }
                (ContractNodeKind::Generated, Some(recipe)) => {
                    if node.depends_on.is_empty() {
                        return Err(invalid(
                            "nodes.dependsOn",
                            "generated nodes require at least one input",
                        ));
                    }
                    validate_identifier("nodes.recipe.generator", &recipe.generator)?;
                    validate_identifier("nodes.recipe.version", &recipe.version)?;
                    if !recipe.parameters.is_object() && !recipe.parameters.is_null() {
                        return Err(invalid(
                            "nodes.recipe.parameters",
                            "must be an object or null",
                        ));
                    }
                }
                (ContractNodeKind::Source, Some(_)) => {
                    return Err(invalid("nodes.recipe", "source nodes cannot have recipes"));
                }
                (ContractNodeKind::Generated, None) => {
                    return Err(invalid("nodes.recipe", "generated nodes require a recipe"));
                }
            }
            prior.insert(node.id.clone());
        }
        for path in &self.design_documents {
            let design_node = self.nodes.iter().find(|node| node.path == *path);
            if design_node.is_none() {
                return Err(invalid(
                    "designDocuments",
                    format!("design document {path} is not a declared node"),
                ));
            }
            if design_node.is_some_and(|node| node.kind != ContractNodeKind::Source) {
                return Err(invalid(
                    "designDocuments",
                    format!("design document {path} must be an authoritative source node"),
                ));
            }
        }
        let expected = self.canonical_digest()?;
        if self.digest != expected {
            return Err(invalid("digest", format!("expected {expected}")));
        }
        Ok(())
    }

    pub fn canonical_digest(&self) -> Result<String, ContractPackError> {
        let mut value = serde_json::to_value(self)
            .map_err(|error| ContractPackError::Serialization(error.to_string()))?;
        if let Value::Object(object) = &mut value {
            object.remove("digest");
        }
        Ok(canonical_input_digest(&value))
    }

    pub fn seal(mut self) -> Result<Self, ContractPackError> {
        self.digest = self.canonical_digest()?;
        self.validate()?;
        Ok(self)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContractReconciliationStatus {
    Current,
    Drifted,
    Missing,
    Blocked,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ContractReconciliationEntry {
    pub node_id: String,
    pub path: String,
    pub expected_digest: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actual_digest: Option<String>,
    pub status: ContractReconciliationStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ContractReconciliationPack {
    pub schema: String,
    pub source_pack_digest: String,
    pub generator_versions: BTreeMap<String, String>,
    pub entries: Vec<ContractReconciliationEntry>,
    pub reconciled: bool,
    pub digest: String,
}

impl ContractReconciliationPack {
    pub fn canonical_digest(&self) -> Result<String, ContractPackError> {
        let mut value = serde_json::to_value(self)
            .map_err(|error| ContractPackError::Serialization(error.to_string()))?;
        if let Value::Object(object) = &mut value {
            object.remove("digest");
        }
        Ok(canonical_input_digest(&value))
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ContractPackError {
    InvalidField { field: String, reason: String },
    Serialization(String),
}

impl std::fmt::Display for ContractPackError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidField { field, reason } => write!(formatter, "{field}: {reason}"),
            Self::Serialization(reason) => write!(formatter, "serialization: {reason}"),
        }
    }
}

impl std::error::Error for ContractPackError {}

fn invalid(field: impl Into<String>, reason: impl Into<String>) -> ContractPackError {
    ContractPackError::InvalidField {
        field: field.into(),
        reason: reason.into(),
    }
}

fn validate_identifier(field: &str, value: &str) -> Result<(), ContractPackError> {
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

fn validate_relative_path(field: &str, value: &str) -> Result<(), ContractPackError> {
    if value.is_empty()
        || value.len() > 512
        || value.starts_with('/')
        || value.contains('\\')
        || value
            .split('/')
            .any(|segment| segment.is_empty() || matches!(segment, "." | ".."))
    {
        return Err(invalid(field, "must be a safe relative path"));
    }
    Ok(())
}

fn validate_digest(field: &str, value: &str) -> Result<(), ContractPackError> {
    let Some(hex) = value.strip_prefix("sha256:") else {
        return Err(invalid(field, "must use sha256:<64 lowercase hex>"));
    };
    if hex.len() != 64
        || !hex
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(invalid(field, "must use sha256:<64 lowercase hex>"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn pack_requires_a_topologically_ordered_design_doc_dag() {
        let source = ContractNode {
            id: "design".into(),
            kind: ContractNodeKind::Source,
            path: "design/adapter.md".into(),
            digest: format!("sha256:{}", "a".repeat(64)),
            depends_on: vec![],
            recipe: None,
        };
        let generated = ContractNode {
            id: "schema".into(),
            kind: ContractNodeKind::Generated,
            path: "generated/adapter.schema.json".into(),
            digest: format!("sha256:{}", "b".repeat(64)),
            depends_on: vec!["design".into()],
            recipe: Some(ContractRecipe {
                generator: "schema-from-design".into(),
                version: "1.0.0".into(),
                parameters: json!({}),
            }),
        };
        let pack = RegenerableContractPack {
            schema: REGENERABLE_CONTRACT_PACK_SCHEMA.into(),
            id: "acme.adapter-contracts".into(),
            version: "1.0.0".into(),
            target_class: ContractTargetClass::Adapter,
            design_documents: vec![source.path.clone()],
            nodes: vec![source, generated],
            digest: String::new(),
        }
        .seal()
        .unwrap();
        pack.validate().unwrap();
    }

    #[test]
    fn stateful_core_is_not_an_available_regeneration_target() {
        let encoded = json!({
            "schema": REGENERABLE_CONTRACT_PACK_SCHEMA,
            "id": "bad",
            "version": "1.0.0",
            "targetClass": "stateful_core",
            "designDocuments": ["design.md"],
            "nodes": [],
            "digest": "sha256:00"
        });
        assert!(serde_json::from_value::<RegenerableContractPack>(encoded).is_err());
    }

    #[test]
    fn design_documents_must_be_authoritative_source_nodes() {
        let source = ContractNode {
            id: "design".into(),
            kind: ContractNodeKind::Source,
            path: "design/adapter.md".into(),
            digest: format!("sha256:{}", "a".repeat(64)),
            depends_on: vec![],
            recipe: None,
        };
        let generated = ContractNode {
            id: "generated-doc".into(),
            kind: ContractNodeKind::Generated,
            path: "generated/adapter.md".into(),
            digest: format!("sha256:{}", "b".repeat(64)),
            depends_on: vec!["design".into()],
            recipe: Some(ContractRecipe {
                generator: "docs-from-design".into(),
                version: "1.0.0".into(),
                parameters: json!({}),
            }),
        };
        let pack = RegenerableContractPack {
            schema: REGENERABLE_CONTRACT_PACK_SCHEMA.into(),
            id: "acme.generated-design".into(),
            version: "1.0.0".into(),
            target_class: ContractTargetClass::Documentation,
            design_documents: vec![generated.path.clone()],
            nodes: vec![source, generated],
            digest: String::new(),
        };

        let error = pack.seal().unwrap_err();
        assert!(error.to_string().contains("authoritative source node"));
    }

    #[test]
    fn digests_require_lowercase_hex() {
        assert!(validate_digest("digest", &format!("sha256:{}", "A".repeat(64))).is_err());
    }
}
