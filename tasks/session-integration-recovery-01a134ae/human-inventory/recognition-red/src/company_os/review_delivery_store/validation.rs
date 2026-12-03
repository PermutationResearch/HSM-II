use std::collections::BTreeSet;

use serde_json::Value;
use sqlx::{Postgres, Transaction};

use crate::company_os::{
    review_artifacts::ReviewArtifact,
    review_delivery::ReviewDeliveryPreview,
    review_manifest::{parse_diff_manifest, DiffManifest, ValidatedReviewMap},
};

fn exact_keys(value: &Value, expected: &[&str], label: &str) -> Result<(), String> {
    let keys = value
        .as_object()
        .ok_or_else(|| format!("stored {label} must be an object"))?
        .keys()
        .map(String::as_str)
        .collect::<BTreeSet<_>>();
    let expected = expected.iter().copied().collect::<BTreeSet<_>>();
    if keys != expected {
        return Err(format!("stored {label} schema is not exact"));
    }
    Ok(())
}

fn exact_array_objects(
    value: Option<&Value>,
    expected: &[&str],
    label: &str,
) -> Result<(), String> {
    let values = value
        .and_then(Value::as_array)
        .ok_or_else(|| format!("stored {label} must be an array"))?;
    for value in values {
        exact_keys(value, expected, label)?;
    }
    Ok(())
}

pub(super) fn validate_stored_map(
    artifact: &ReviewArtifact,
    review_map_id: uuid::Uuid,
    projection_id: uuid::Uuid,
    patch_digest: &str,
    manifest_digest: &str,
    map_digest: &str,
    recomputed_map_digest: &str,
    manifest_value: Value,
    map_value: Value,
) -> Result<(DiffManifest, ValidatedReviewMap), String> {
    exact_keys(
        &manifest_value,
        &[
            "schema",
            "patch_digest",
            "manifest_digest",
            "files",
            "hunks",
            "changed_rows",
            "untrusted_patch_data",
        ],
        "diff manifest",
    )?;
    exact_array_objects(
        manifest_value.get("files"),
        &[
            "id",
            "old_path",
            "new_path",
            "display_path",
            "status",
            "binary",
            "sensitive",
            "sensitive_reasons",
            "hunk_ids",
        ],
        "diff manifest files",
    )?;
    exact_array_objects(
        manifest_value.get("hunks"),
        &[
            "id",
            "file_id",
            "old_start",
            "old_count",
            "new_start",
            "new_count",
            "header",
            "physical_start_line",
            "physical_end_line",
            "additions",
            "deletions",
            "context_rows",
        ],
        "diff manifest hunks",
    )?;
    exact_keys(
        &map_value,
        &[
            "schema",
            "projection_id",
            "review_artifact_id",
            "patch_digest",
            "manifest_digest",
            "summary",
            "change_type",
            "blast_radius",
            "focuses",
            "coverage",
            "evidence_basis_counts",
            "authority",
        ],
        "review map",
    )?;
    exact_keys(
        map_value
            .get("coverage")
            .ok_or_else(|| "stored review map coverage is missing".to_string())?,
        &["covered_hunks", "uncovered_hunks", "uncovered_files"],
        "review map coverage",
    )?;
    exact_array_objects(
        map_value.get("focuses"),
        &[
            "id",
            "title",
            "logical_flow",
            "explanation",
            "reviewer_questions",
            "risk",
            "risk_reasons",
            "tags",
            "hunk_refs",
            "evidence",
        ],
        "review map focuses",
    )?;
    for focus in map_value
        .get("focuses")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        exact_array_objects(
            focus.get("evidence"),
            &["id", "kind", "basis", "summary"],
            "review map focus evidence",
        )?;
    }
    if recomputed_map_digest != map_digest {
        return Err("stored review map digest does not match the database-canonical JSON".into());
    }
    let manifest: DiffManifest =
        serde_json::from_value(manifest_value).map_err(|error| error.to_string())?;
    let parsed = parse_diff_manifest(&artifact.patch, &artifact.patch_digest)?;
    if manifest != parsed
        || manifest.patch_digest != patch_digest
        || manifest.manifest_digest != manifest_digest
    {
        return Err("stored manifest is not the exact authoritative artifact manifest".into());
    }
    let review_map: ValidatedReviewMap =
        serde_json::from_value(map_value).map_err(|error| error.to_string())?;
    if review_map.schema != "company-os.review-map/v1"
        || review_map.authority != "intelligence_only"
        || review_map.projection_id != projection_id
        || review_map.review_artifact_id != artifact.id
        || review_map.patch_digest != artifact.patch_digest
        || review_map.manifest_digest != manifest.manifest_digest
        || review_map_id.is_nil()
    {
        return Err("stored review map authority or immutable binding is invalid".into());
    }
    Ok((manifest, review_map))
}

pub(super) async fn validate_persisted_findings(
    tx: &mut Transaction<'_, Postgres>,
    artifact: &ReviewArtifact,
    preview: &ReviewDeliveryPreview,
) -> Result<(), String> {
    let ids = preview
        .findings
        .iter()
        .map(|finding| finding.finding_outcome_id)
        .collect::<Vec<_>>();
    let rows = sqlx::query_as::<_, (uuid::Uuid, uuid::Uuid, String, String, i32, i32, String)>(
        r#"SELECT o.id,o.annotation_id,o.outcome,a.path,a.start_line,a.end_line,a.body
           FROM company_review_finding_outcomes o
           JOIN company_os_review_annotations a ON a.company_id=o.company_id
             AND a.id=o.annotation_id AND a.task_id=o.task_id AND a.run_id=o.run_id
             AND a.review_artifact_id=o.review_artifact_id
           WHERE o.company_id=$1 AND o.task_id=$2 AND o.run_id=$3
             AND o.review_artifact_id=$4 AND o.id=ANY($5)"#,
    )
    .bind(artifact.company_id)
    .bind(artifact.task_id)
    .bind(artifact.run_id)
    .bind(artifact.id)
    .bind(&ids)
    .fetch_all(&mut **tx)
    .await
    .map_err(|error| error.to_string())?;
    if rows.len() != preview.findings.len()
        || preview.findings.iter().any(|finding| {
            !rows
                .iter()
                .any(|(outcome, annotation, _, path, start, end, body)| {
                    *outcome == finding.finding_outcome_id
                        && *annotation == finding.annotation_id
                        && finding.side == "new"
                        && path == &finding.path
                        && u32::try_from(*start).ok() == Some(finding.start_line)
                        && u32::try_from(*end).ok() == Some(finding.end_line)
                        && body == &finding.summary
                })
        })
    {
        return Err(
            "review delivery finding does not exactly match its persisted annotation".into(),
        );
    }
    Ok(())
}

#[cfg(test)]
pub(super) async fn promotable_outcome(
    tx: &mut Transaction<'_, Postgres>,
    company_id: uuid::Uuid,
    finding_outcome_id: uuid::Uuid,
) -> Result<bool, String> {
    let outcome: Option<String> = sqlx::query_scalar(
        "SELECT outcome FROM company_review_finding_outcomes WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(finding_outcome_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|error| error.to_string())?;
    Ok(matches!(outcome.as_deref(), Some("accepted" | "disputed")))
}
