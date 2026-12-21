//! Deterministic model-facing edit syntax selection.
//!
//! This module selects how a coding model should *describe* an edit. It never
//! selects the mutation backend: every profile is normalized into the existing
//! lease- and digest-gated Hashline publication path.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::host_model_binding::HostModelBinding;

pub const EDIT_FORMAT_SELECTION_SCHEMA_V1: &str = "hsm.company_os.edit_format_selection.v1";
pub const EDIT_FORMAT_SELECTOR_VERSION: &str = "model-family-v1";
pub const GOVERNED_HASHLINE_BACKEND: &str = "governed_hashline";

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum EditFormat {
    ApplyPatch,
    StrReplace,
    HashlineAnchored,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct EditFormatSelection {
    pub schema: &'static str,
    pub selector_version: &'static str,
    pub format: EditFormat,
    pub requested_format: Option<EditFormat>,
    pub publication_backend: &'static str,
    pub reason: &'static str,
    pub binding_digest: String,
    pub selection_digest: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EditFormatSelectionError {
    InvalidBinding(String),
    IncompatibleOverride {
        requested: EditFormat,
        selected: EditFormat,
    },
    ReceiptEncoding(String),
    ManifestShape,
}

pub fn attach_edit_format_selection(
    manifest: &mut Value,
    binding: &HostModelBinding,
    requested_format: Option<EditFormat>,
) -> Result<(), EditFormatSelectionError> {
    let selection = select_edit_format(binding, requested_format)?;
    let encoded = serde_json::to_value(selection)
        .map_err(|error| EditFormatSelectionError::ReceiptEncoding(error.to_string()))?;
    manifest
        .as_object_mut()
        .ok_or(EditFormatSelectionError::ManifestShape)?
        .insert("edit_format_selection".into(), encoded);
    Ok(())
}

#[derive(Serialize)]
struct SelectionDigestInput<'a> {
    schema: &'a str,
    selector_version: &'a str,
    format: EditFormat,
    requested_format: Option<EditFormat>,
    publication_backend: &'a str,
    reason: &'a str,
    binding_digest: &'a str,
}

pub fn select_edit_format(
    binding: &HostModelBinding,
    requested_format: Option<EditFormat>,
) -> Result<EditFormatSelection, EditFormatSelectionError> {
    binding
        .validate_for_event()
        .map_err(EditFormatSelectionError::InvalidBinding)?;

    let (format, reason) = format_for_model(&binding.effective_model);
    if let Some(requested) = requested_format {
        if requested != format {
            return Err(EditFormatSelectionError::IncompatibleOverride {
                requested,
                selected: format,
            });
        }
    }

    let binding_bytes = serde_json::to_vec(binding)
        .map_err(|error| EditFormatSelectionError::ReceiptEncoding(error.to_string()))?;
    let binding_digest = sha256(&binding_bytes);
    let digest_input = SelectionDigestInput {
        schema: EDIT_FORMAT_SELECTION_SCHEMA_V1,
        selector_version: EDIT_FORMAT_SELECTOR_VERSION,
        format,
        requested_format,
        publication_backend: GOVERNED_HASHLINE_BACKEND,
        reason,
        binding_digest: &binding_digest,
    };
    let selection_bytes = serde_json::to_vec(&digest_input)
        .map_err(|error| EditFormatSelectionError::ReceiptEncoding(error.to_string()))?;

    Ok(EditFormatSelection {
        schema: EDIT_FORMAT_SELECTION_SCHEMA_V1,
        selector_version: EDIT_FORMAT_SELECTOR_VERSION,
        format,
        requested_format,
        publication_backend: GOVERNED_HASHLINE_BACKEND,
        reason,
        binding_digest,
        selection_digest: sha256(&selection_bytes),
    })
}

fn format_for_model(model: &str) -> (EditFormat, &'static str) {
    let model = model.trim().to_ascii_lowercase();
    let leaf = model.rsplit('/').next().unwrap_or(model.as_str());

    if leaf.contains("claude") {
        return (EditFormat::StrReplace, "claude_family");
    }
    if leaf.contains("codex")
        || leaf.starts_with("gpt-")
        || matches!(leaf, "o1" | "o3" | "o4")
        || leaf.starts_with("o1-")
        || leaf.starts_with("o3-")
        || leaf.starts_with("o4-")
    {
        return (EditFormat::ApplyPatch, "codex_family");
    }

    (
        EditFormat::HashlineAnchored,
        "unknown_model_family_fallback",
    )
}

fn sha256(bytes: &[u8]) -> String {
    format!("sha256:{:x}", Sha256::digest(bytes))
}
