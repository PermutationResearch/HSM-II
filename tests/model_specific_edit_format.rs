use hyper_stigmergy::company_os::edit_format_selection::{
    attach_edit_format_selection, select_edit_format, EditFormat, EditFormatSelectionError,
    GOVERNED_HASHLINE_BACKEND,
};
use hyper_stigmergy::company_os::host_model_binding::{
    HostModelBinding, SOURCE_CLAUDE_HOST, SOURCE_CODEX_HOST,
};

fn binding(source: &str, provider: &str, model: &str) -> HostModelBinding {
    HostModelBinding::host_selected(source, provider, model, "sha256:edit-format-test")
        .expect("valid host-selected binding")
}

#[test]
fn codex_family_models_select_apply_patch() {
    let selected = select_edit_format(
        &binding(SOURCE_CODEX_HOST, "codex", "openai/gpt-5.3-codex"),
        None,
    )
    .expect("Codex family selection");

    assert_eq!(selected.format, EditFormat::ApplyPatch);
    assert_eq!(selected.publication_backend, GOVERNED_HASHLINE_BACKEND);
    assert!(selected.binding_digest.starts_with("sha256:"));
    assert!(selected.selection_digest.starts_with("sha256:"));
}

#[test]
fn claude_family_models_select_exact_replacement() {
    let selected = select_edit_format(
        &binding(SOURCE_CLAUDE_HOST, "claude", "anthropic/claude-opus-5"),
        None,
    )
    .expect("Claude family selection");

    assert_eq!(selected.format, EditFormat::StrReplace);
    assert_eq!(selected.publication_backend, GOVERNED_HASHLINE_BACKEND);
}

#[test]
fn unknown_models_use_explicit_hashline_fallback() {
    let selected = select_edit_format(
        &binding(SOURCE_CODEX_HOST, "codex", "research/novel-model-v1"),
        None,
    )
    .expect("unknown models have a safe fallback");

    assert_eq!(selected.format, EditFormat::HashlineAnchored);
    assert_eq!(selected.reason, "unknown_model_family_fallback");
}

#[test]
fn incompatible_caller_override_is_rejected() {
    let error = select_edit_format(
        &binding(SOURCE_CLAUDE_HOST, "claude", "anthropic/claude-sonnet-5"),
        Some(EditFormat::ApplyPatch),
    )
    .expect_err("caller cannot contradict the immutable model profile");

    assert_eq!(
        error,
        EditFormatSelectionError::IncompatibleOverride {
            requested: EditFormat::ApplyPatch,
            selected: EditFormat::StrReplace,
        }
    );
}

#[test]
fn matching_override_is_receipted_but_does_not_change_the_backend() {
    let selected = select_edit_format(
        &binding(SOURCE_CODEX_HOST, "codex", "openai/gpt-5.3-codex"),
        Some(EditFormat::ApplyPatch),
    )
    .expect("matching override");

    assert_eq!(selected.requested_format, Some(EditFormat::ApplyPatch));
    assert_eq!(selected.publication_backend, GOVERNED_HASHLINE_BACKEND);
}

#[test]
fn selection_receipt_is_deterministic_for_the_same_binding() {
    let binding = binding(SOURCE_CODEX_HOST, "codex", "openai/gpt-5.3-codex");
    let first = select_edit_format(&binding, None).expect("first selection");
    let second = select_edit_format(&binding, None).expect("second selection");

    assert_eq!(first, second);
}

#[test]
fn selected_format_is_attached_to_the_worker_manifest() {
    let binding = binding(SOURCE_CLAUDE_HOST, "claude", "anthropic/claude-opus-5");
    let mut manifest = serde_json::json!({"protocol_major": 1});

    attach_edit_format_selection(&mut manifest, &binding, None)
        .expect("manifest receives the model-facing edit contract");

    assert_eq!(manifest["edit_format_selection"]["format"], "str_replace");
    assert_eq!(
        manifest["edit_format_selection"]["publication_backend"],
        GOVERNED_HASHLINE_BACKEND
    );
    assert!(manifest["edit_format_selection"]["selection_digest"]
        .as_str()
        .is_some_and(|digest| digest.starts_with("sha256:")));
}
