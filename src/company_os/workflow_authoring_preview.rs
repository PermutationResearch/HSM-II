use super::*;
use company_os_core::workflow_definition::{compile_workflow_markdown, WorkflowTreePreview};

const WORKFLOW_DEFINITION_PREVIEW_SCHEMA: &str = "hsm.company_os.workflow_definition_preview.v1";

pub(crate) fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/workflows/preview",
            post(post_workflow_definition_preview),
        )
        .route(
            "/api/company/companies/:company_id/workflow-definitions/validate",
            post(post_workflow_definition_preview),
        )
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct WorkflowDefinitionPreviewRequest {
    source: String,
}

#[derive(Debug, Serialize)]
#[serde(untagged)]
pub(crate) enum WorkflowDefinitionPreviewResponse {
    Valid(ValidWorkflowDefinitionPreview),
    Invalid(InvalidWorkflowDefinitionPreview),
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ValidWorkflowDefinitionPreview {
    schema: &'static str,
    valid: bool,
    definition: Value,
    canonical_json: String,
    content_hash: String,
    tree: WorkflowTreePreview,
    diagnostics: Vec<company_os_core::workflow_definition::WorkflowDiagnostic>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct InvalidWorkflowDefinitionPreview {
    schema: &'static str,
    valid: bool,
    error: String,
    diagnostics: Vec<company_os_core::workflow_definition::WorkflowDiagnostic>,
}

/// Compile and project authoring source without consulting or mutating runtime state.
pub(crate) fn compile_preview(source: &str) -> WorkflowDefinitionPreviewResponse {
    match compile_workflow_markdown(source) {
        Ok(compiled) => {
            let definition = serde_json::to_value(compiled.definition())
                .expect("validated workflow definitions are serializable");
            let tree = WorkflowTreePreview::from_definition(compiled.definition());
            WorkflowDefinitionPreviewResponse::Valid(ValidWorkflowDefinitionPreview {
                schema: WORKFLOW_DEFINITION_PREVIEW_SCHEMA,
                valid: true,
                definition,
                canonical_json: compiled.canonical_json().to_owned(),
                content_hash: compiled.content_hash().to_owned(),
                tree,
                diagnostics: Vec::new(),
            })
        }
        Err(diagnostics) => {
            let error = diagnostics
                .first()
                .map(|diagnostic| diagnostic.message.clone())
                .unwrap_or_else(|| "Workflow definition is invalid.".to_owned());
            WorkflowDefinitionPreviewResponse::Invalid(InvalidWorkflowDefinitionPreview {
                schema: WORKFLOW_DEFINITION_PREVIEW_SCHEMA,
                valid: false,
                error,
                diagnostics,
            })
        }
    }
}

pub(crate) async fn post_workflow_definition_preview(
    Path(_company_id): Path<Uuid>,
    Json(request): Json<WorkflowDefinitionPreviewRequest>,
) -> Response {
    // Read-only classification evidence: compile_workflow_markdown and
    // WorkflowTreePreview::from_definition are the complete projection boundary in compile_preview.
    let preview = compile_preview(&request.source);
    let status = match &preview {
        WorkflowDefinitionPreviewResponse::Valid(_) => StatusCode::OK,
        WorkflowDefinitionPreviewResponse::Invalid(_) => StatusCode::UNPROCESSABLE_ENTITY,
    };
    (status, Json(preview)).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    const VALID_SOURCE: &str = r#"---
name: Preview a reviewed change
version: 1
---

```hsm-workflow
<Sequence id="root">
  <Task id="implement" />
  <Review id="review" independent="true" />
</Sequence>
```
"#;

    #[test]
    fn valid_source_projects_definition_hash_and_authored_tree_order() {
        let WorkflowDefinitionPreviewResponse::Valid(preview) = compile_preview(VALID_SOURCE)
        else {
            panic!("valid workflow should project a preview")
        };

        assert!(preview.valid);
        assert_eq!(preview.schema, WORKFLOW_DEFINITION_PREVIEW_SCHEMA);
        assert_eq!(
            preview.definition["schema"],
            company_os_core::workflow_definition::WORKFLOW_DEFINITION_SCHEMA_V2
        );
        assert!(preview.canonical_json.contains("Preview a reviewed change"));
        assert!(preview.content_hash.starts_with("sha256:"));
        assert_eq!(preview.tree.id(), "root");
        assert_eq!(
            preview
                .tree
                .children()
                .iter()
                .map(WorkflowTreePreview::id)
                .collect::<Vec<_>>(),
            ["implement", "review"]
        );
        assert!(preview.diagnostics.is_empty());
    }

    #[test]
    fn invalid_source_projects_concise_located_diagnostics() {
        let invalid = VALID_SOURCE.replace("id=\"implement\"", "");
        let WorkflowDefinitionPreviewResponse::Invalid(preview) = compile_preview(&invalid) else {
            panic!("invalid workflow should project diagnostics")
        };

        assert!(!preview.valid);
        assert_eq!(preview.schema, WORKFLOW_DEFINITION_PREVIEW_SCHEMA);
        assert!(!preview.error.is_empty());
        assert!(!preview.diagnostics.is_empty());
        assert!(preview.diagnostics[0].span.line > 0);
        assert!(preview.diagnostics[0].span.column > 0);
    }
}
