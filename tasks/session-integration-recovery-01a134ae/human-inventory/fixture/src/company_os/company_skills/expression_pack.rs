//! Read-only projection of a promoted portable company expression skill.

use std::collections::BTreeSet;

use axum::{
    extract::{Path, State},
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use hsm_api_contract::canonical_input_digest;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::{types::Json as SqlxJson, PgPool};
use uuid::Uuid;

use crate::{
    company_os::{
        http_helpers::{db_err, no_db},
        http_ops,
    },
    console::ConsoleState,
};

pub const EXPRESSION_SCHEMA: &str = "hsm.company_expression_pack.v1";
const MAX_BODY: usize = 128 * 1024;
const MAX_RESOURCE_COUNT: usize = 32;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ExpressionResourceRights {
    InternalApproved,
    PublicApproved,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct ExpressionResource {
    pub name: String,
    pub version: String,
    pub href: String,
    #[serde(alias = "mediaType")]
    pub media_type: String,
    #[serde(alias = "sha256")]
    pub digest: String,
    pub rights: ExpressionResourceRights,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct ExpressionSpec {
    pub schema: String,
    pub surfaces: SurfaceSpec,
    #[serde(default)]
    pub foundation: Vec<ExpressionResource>,
    #[serde(default)]
    pub assets: Vec<ExpressionResource>,
    #[serde(default)]
    pub eval: EvalSpec,
    pub publication: String,
    #[serde(default)]
    pub public_approval: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct SurfaceSpec {
    pub supported: Vec<String>,
    pub default: String,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
pub struct EvalSpec {
    #[serde(default)]
    pub fixture_ids: Vec<String>,
    #[serde(default)]
    pub promotion_evidence_summary: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct ExpressionFrontMatter {
    pub name: String,
    pub description: String,
    pub expression: ExpressionSpec,
}

#[derive(Debug, sqlx::FromRow)]
struct ExpressionRow {
    id: Uuid,
    company_id: Uuid,
    slug: String,
    version: String,
    body: String,
    eval_fixtures: SqlxJson<Value>,
    promotion_evidence: SqlxJson<Value>,
    lifecycle: String,
    content_sha256: String,
    runtime_promoted: bool,
    trust_state: String,
    enabled: bool,
}

#[derive(Debug)]
struct ResolvedExpression {
    row: ExpressionRow,
    front: ExpressionFrontMatter,
    markdown: String,
    body_sha256: String,
    selected_surface: String,
    projection_digest: String,
}

fn fail(code: &str) -> String {
    code.to_string()
}

fn valid_bounded_text(value: &str, max: usize) -> bool {
    !value.trim().is_empty() && value.len() <= max && !value.chars().any(char::is_control)
}

fn valid_sha256(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

pub fn parse_expression_body(body: &str) -> Result<(ExpressionFrontMatter, String), String> {
    if body.len() > MAX_BODY || !body.starts_with("---\n") {
        return Err(fail("expression_pack_frontmatter_invalid"));
    }
    let rest = &body[4..];
    let end = rest
        .find("\n---\n")
        .ok_or_else(|| fail("expression_pack_frontmatter_invalid"))?;
    let yaml = &rest[..end];
    // `end` is the byte offset where the ASCII delimiter "\n---\n" (5 bytes)
    // begins; the markdown body starts right after it, at `end + 5`. That
    // offset always lands on a char boundary because the delimiter is pure
    // ASCII, so this cannot panic even when the first markdown character is
    // multi-byte UTF-8 (unlike `end + 6`, which used to both drop the
    // markdown's first byte and land mid-character on such input).
    let markdown = &rest[end + 5..];
    let parsed: ExpressionFrontMatter =
        serde_yaml::from_str(yaml).map_err(|_| fail("expression_pack_frontmatter_invalid"))?;
    if !valid_bounded_text(&parsed.name, 128) || !valid_bounded_text(&parsed.description, 512) {
        return Err(fail("expression_pack_frontmatter_invalid"));
    }
    validate_expression(&parsed.expression)?;
    Ok((parsed, markdown.to_string()))
}

pub fn validate_expression(spec: &ExpressionSpec) -> Result<(), String> {
    if spec.schema != EXPRESSION_SCHEMA
        || !matches!(spec.publication.as_str(), "private" | "public_eligible")
        || spec.surfaces.supported.is_empty()
        || !spec.surfaces.supported.contains(&spec.surfaces.default)
    {
        return Err(fail("expression_pack_frontmatter_invalid"));
    }
    let mut surfaces = BTreeSet::new();
    if spec.surfaces.supported.iter().any(|surface| {
        !valid_bounded_text(surface, 64)
            || !surfaces.insert(surface)
            || !matches!(surface.as_str(), "reports" | "proposals" | "microsites")
    }) {
        return Err(fail("expression_pack_surface_unsupported"));
    }
    if spec.foundation.len() + spec.assets.len() > MAX_RESOURCE_COUNT {
        return Err(fail("expression_pack_frontmatter_invalid"));
    }
    let mut names = BTreeSet::new();
    for item in spec.foundation.iter().chain(spec.assets.iter()) {
        if !valid_bounded_text(&item.name, 128)
            || !names.insert(item.name.to_ascii_lowercase())
            || !valid_bounded_text(&item.version, 128)
            || !valid_bounded_text(&item.href, 512)
            || item.href.contains("..")
            || item.href.starts_with("//")
            || !(item.href.starts_with("https://")
                || item.href.starts_with('/')
                || !item.href.contains(':'))
            || !valid_bounded_text(&item.media_type, 128)
            || !valid_sha256(&item.digest)
        {
            return Err(fail("expression_pack_frontmatter_invalid"));
        }
    }
    let mut fixture_ids = BTreeSet::new();
    if spec.eval.fixture_ids.is_empty()
        || spec
            .eval
            .fixture_ids
            .iter()
            .any(|id| !valid_bounded_text(id, 128) || !fixture_ids.insert(id))
    {
        return Err(fail("expression_pack_eval_fixtures_invalid"));
    }
    if spec
        .eval
        .promotion_evidence_summary
        .as_deref()
        .is_some_and(|summary| !valid_bounded_text(summary, 2048))
    {
        return Err(fail("expression_pack_frontmatter_invalid"));
    }
    Ok(())
}

pub fn validate_public_eligibility(spec: &ExpressionSpec, trust_state: &str) -> Result<(), String> {
    if spec.publication != "public_eligible"
        || trust_state != "trusted"
        || spec
            .public_approval
            .as_deref()
            .is_none_or(|approval| !valid_bounded_text(approval, 512))
        || spec
            .foundation
            .iter()
            .chain(spec.assets.iter())
            .any(|resource| resource.rights != ExpressionResourceRights::PublicApproved)
    {
        return Err(fail("expression_pack_public_eligibility_refused"));
    }
    Ok(())
}

fn validate_eval_fixtures(spec: &ExpressionSpec, stored: &Value) -> Result<(), String> {
    let stored_ids = stored
        .as_array()
        .ok_or_else(|| fail("expression_pack_eval_fixtures_invalid"))?
        .iter()
        .map(|fixture| {
            fixture
                .get("fixture_id")
                .and_then(Value::as_str)
                .filter(|id| valid_bounded_text(id, 128))
                .map(str::to_string)
                .ok_or_else(|| fail("expression_pack_eval_fixtures_invalid"))
        })
        .collect::<Result<BTreeSet<_>, _>>()?;
    if spec
        .eval
        .fixture_ids
        .iter()
        .any(|fixture_id| !stored_ids.contains(fixture_id))
    {
        return Err(fail("expression_pack_eval_fixtures_unverified"));
    }
    Ok(())
}

pub fn select_expression_ref(refs: &[Value]) -> Result<String, String> {
    let mut selected = BTreeSet::new();
    for value in refs {
        let object = value.as_object();
        let kind = object
            .and_then(|object| object.get("kind"))
            .and_then(Value::as_str);
        let reference = object
            .and_then(|object| object.get("ref"))
            .and_then(Value::as_str);
        if kind == Some("pack")
            && reference.is_some_and(|reference| reference.starts_with("expression:"))
            && object
                .and_then(|object| object.get("role"))
                .and_then(Value::as_str)
                .unwrap_or("required")
                == "required"
        {
            selected.insert(reference.unwrap().to_string());
        }
    }
    match selected.len() {
        0 => Err(fail("expression_pack_not_bound")),
        1 => Ok(selected.into_iter().next().unwrap()),
        _ => Err(fail("expression_pack_binding_ambiguous")),
    }
}

pub fn projection_digest(value: &Value) -> String {
    canonical_input_digest(value)
}

fn error_response(code: String) -> (StatusCode, Json<Value>) {
    let status = if code == "expression_pack_not_found" {
        StatusCode::NOT_FOUND
    } else if matches!(
        code.as_str(),
        "expression_pack_disabled"
            | "expression_pack_quarantined"
            | "expression_pack_public_eligibility_refused"
    ) {
        StatusCode::FORBIDDEN
    } else {
        StatusCode::UNPROCESSABLE_ENTITY
    };
    (status, Json(json!({"error": code})))
}

async fn fetch_row(
    pool: &PgPool,
    company_id: Uuid,
    slug: &str,
) -> Result<ExpressionRow, (StatusCode, Json<Value>)> {
    sqlx::query_as::<_, ExpressionRow>(
        r#"SELECT id, company_id, slug, version, body, eval_fixtures,
                  promotion_evidence, lifecycle, content_sha256,
                  lifecycle='promoted' AS runtime_promoted,
                  COALESCE(metadata->>'trust_state','reviewed') AS trust_state,
                  COALESCE((metadata->>'enabled')::bool, true) AS enabled
           FROM company_skills
           WHERE company_id=$1 AND slug=$2"#,
    )
    .bind(company_id)
    .bind(slug)
    .fetch_optional(pool)
    .await
    .map_err(|error| db_err("load company expression pack", error))?
    .ok_or_else(|| error_response("expression_pack_not_found".into()))
}

fn resolve_row(row: ExpressionRow) -> Result<ResolvedExpression, String> {
    if row.lifecycle != "promoted" || !row.runtime_promoted {
        return Err(fail("expression_pack_not_promoted"));
    }
    if !row.enabled {
        return Err(fail("expression_pack_disabled"));
    }
    if row.trust_state == "quarantined" {
        return Err(fail("expression_pack_quarantined"));
    }
    if !matches!(row.trust_state.as_str(), "reviewed" | "trusted")
        || !valid_sha256(&row.content_sha256)
    {
        return Err(fail("expression_pack_frontmatter_invalid"));
    }
    let (front, markdown) = parse_expression_body(&row.body)?;
    validate_eval_fixtures(&front.expression, &row.eval_fixtures.0)?;
    if front.expression.publication == "public_eligible" {
        validate_public_eligibility(&front.expression, &row.trust_state)?;
    }
    let body_sha256 = format!("{:x}", Sha256::digest(row.body.as_bytes()));
    let selected_surface = front.expression.surfaces.default.clone();
    let projection_digest = projection_digest(&json!({
        "schema": EXPRESSION_SCHEMA,
        "company_id": row.company_id,
        "skill": {
            "id": row.id,
            "slug": row.slug,
            "version": row.version,
            "content_sha256": row.content_sha256,
        },
        "body_sha256": body_sha256,
        "spec": front.expression,
        "selected_surface": selected_surface,
    }));
    Ok(ResolvedExpression {
        row,
        front,
        markdown,
        body_sha256,
        selected_surface,
        projection_digest,
    })
}

async fn resolve_company_pack(
    state: &ConsoleState,
    company_id: Uuid,
    slug: &str,
    headers: &HeaderMap,
) -> Result<ResolvedExpression, (StatusCode, Json<Value>)> {
    let pool = state.company_db.as_ref().ok_or_else(no_db)?;
    http_ops::require_company_read_principal(pool, company_id, headers).await?;
    resolve_row(fetch_row(pool, company_id, slug).await?).map_err(error_response)
}

async fn resolve_task_pack(
    state: &ConsoleState,
    task_id: Uuid,
    headers: &HeaderMap,
) -> Result<(ResolvedExpression, String), (StatusCode, Json<Value>)> {
    let pool = state.company_db.as_ref().ok_or_else(no_db)?;
    let task = sqlx::query_as::<_, (Uuid, SqlxJson<Value>)>(
        "SELECT company_id, capability_refs FROM tasks WHERE id=$1",
    )
    .bind(task_id)
    .fetch_optional(pool)
    .await
    .map_err(|error| db_err("load task expression binding", error))?
    .ok_or_else(|| error_response("expression_pack_not_found".into()))?;
    // The task is looked up by bare id, across every company, before we know
    // which company's read principal to require. If an authorization failure
    // here were returned as-is (401/403), a caller with no valid token could
    // tell a task id apart from one that doesn't exist anywhere by the status
    // code alone — a company-boundary existence oracle. Fold that case into
    // the same not-found response used above; let a genuine server error
    // (never 401/403) surface unchanged.
    if let Err((status, body)) =
        http_ops::require_company_read_principal(pool, task.0, headers).await
    {
        return Err(match status {
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
                error_response("expression_pack_not_found".into())
            }
            _ => (status, body),
        });
    }
    let reference = select_expression_ref(task.1 .0.as_array().map(Vec::as_slice).unwrap_or(&[]))
        .map_err(error_response)?;
    let slug = reference.trim_start_matches("expression:");
    let resolved = resolve_row(fetch_row(pool, task.0, slug).await?).map_err(error_response)?;
    Ok((resolved, reference))
}

fn snapshot(resolved: &ResolvedExpression, task_id: Option<Uuid>, binding: Option<&str>) -> Value {
    json!({
        "schema": EXPRESSION_SCHEMA,
        "company_id": resolved.row.company_id,
        "task_id": task_id,
        "skill": {
            "id": resolved.row.id,
            "slug": resolved.row.slug,
            "version": resolved.row.version,
            "content_sha256": resolved.row.content_sha256,
            "body_sha256": resolved.body_sha256,
        },
        "selected_surface": resolved.selected_surface,
        "supported_surfaces": resolved.front.expression.surfaces.supported,
        "guidance_markdown": resolved.markdown,
        "foundation": resolved.front.expression.foundation,
        "assets": resolved.front.expression.assets,
        "eval": {
            "fixture_ids": resolved.front.expression.eval.fixture_ids,
            "declared_summary": resolved.front.expression.eval.promotion_evidence_summary,
            "declared_summary_is_authoritative": false,
            "stored_fixtures": resolved.row.eval_fixtures,
            "promotion_evidence": resolved.row.promotion_evidence,
        },
        "publication": {"eligibility": resolved.front.expression.publication},
        "binding": binding,
        "canonical_projection_digest": resolved.projection_digest,
    })
}

fn design_response(resolved: ResolvedExpression) -> Response {
    let etag = format!("\"sha256:{}\"", resolved.body_sha256);
    let projection_digest = resolved.projection_digest.clone();
    let mut response = resolved.row.body.into_response();
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/markdown; charset=utf-8"),
    );
    headers.insert(
        header::ETAG,
        HeaderValue::try_from(etag).expect("SHA-256 ETag is a valid header value"),
    );
    headers.insert(
        "x-expression-pack-digest",
        HeaderValue::try_from(projection_digest)
            .expect("canonical projection digest is a valid header value"),
    );
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-store"),
    );
    response
}

async fn company_pack(
    State(state): State<ConsoleState>,
    Path((company_id, skill_slug)): Path<(Uuid, String)>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let resolved = resolve_company_pack(&state, company_id, &skill_slug, &headers).await?;
    Ok(Json(snapshot(&resolved, None, None)))
}

async fn company_design(
    State(state): State<ConsoleState>,
    Path((company_id, skill_slug)): Path<(Uuid, String)>,
    headers: HeaderMap,
) -> Result<Response, (StatusCode, Json<Value>)> {
    Ok(design_response(
        resolve_company_pack(&state, company_id, &skill_slug, &headers).await?,
    ))
}

async fn task_pack(
    State(state): State<ConsoleState>,
    Path(task_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let (resolved, binding) = resolve_task_pack(&state, task_id, &headers).await?;
    Ok(Json(snapshot(&resolved, Some(task_id), Some(&binding))))
}

async fn task_design(
    State(state): State<ConsoleState>,
    Path(task_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Response, (StatusCode, Json<Value>)> {
    let (resolved, _) = resolve_task_pack(&state, task_id, &headers).await?;
    Ok(design_response(resolved))
}

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/expression-packs/:skill_slug",
            get(company_pack),
        )
        .route(
            "/api/company/companies/:company_id/expression-packs/:skill_slug/design.md",
            get(company_design),
        )
        .route(
            "/api/company/tasks/:task_id/expression-pack",
            get(task_pack),
        )
        .route(
            "/api/company/tasks/:task_id/expression-pack/design.md",
            get(task_design),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    const HASH: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

    fn body(publication: &str, rights: &str, surface: &str) -> String {
        format!(
            "---\nname: company-artifact-design\ndescription: Company artifact design guidance.\nexpression:\n  schema: hsm.company_expression_pack.v1\n  surfaces:\n    supported: [{surface}]\n    default: {surface}\n  foundation:\n    - name: company-brand.css\n      version: 1.0.0\n      href: assets/company-brand.css\n      media_type: text/css\n      digest: {HASH}\n      rights: {rights}\n  eval:\n    fixture_ids: [artifact-design-baseline]\n  publication: {publication}\n{}---\nhello\n",
            if publication == "public_eligible" {
                "  public_approval: approval:design-dri:2026-09-01\n"
            } else {
                ""
            }
        )
    }

    fn row() -> ExpressionRow {
        ExpressionRow {
            id: Uuid::from_u128(1),
            company_id: Uuid::from_u128(2),
            slug: "company-artifact-design".into(),
            version: "1.0.0".into(),
            body: body("private", "internal_approved", "reports"),
            eval_fixtures: SqlxJson(json!([{
                "fixture_id": "artifact-design-baseline",
                "prompt": "render a report"
            }])),
            promotion_evidence: SqlxJson(json!({
                "reviewer": "design-dri",
                "trace_ids": ["trace-1"],
                "gate_verdicts": ["pass"]
            })),
            lifecycle: "promoted".into(),
            content_sha256: HASH.into(),
            runtime_promoted: true,
            trust_state: "reviewed".into(),
            enabled: true,
        }
    }

    #[test]
    fn private_frontmatter_and_digest_are_stable() {
        let body = body("private", "internal_approved", "reports");
        let (_, markdown) = parse_expression_body(&body).unwrap();
        assert_eq!(markdown, "hello\n");
        // Hashing one literal against itself could not fail regardless of
        // what `projection_digest` actually does. Check the two properties
        // the test name promises instead: re-parsing the same body
        // independently yields the same digest, and a different body does
        // not collide onto it.
        let (_, markdown_again) = parse_expression_body(&body).unwrap();
        assert_eq!(
            projection_digest(&json!({"body": markdown})),
            projection_digest(&json!({"body": markdown_again})),
            "re-parsing the same body must project to the same digest"
        );
        assert_ne!(
            projection_digest(&json!({"body": markdown_again})),
            projection_digest(&json!({"body": "a different body\n"})),
            "a different body must not collide onto the same digest"
        );
    }

    #[test]
    fn markdown_starting_with_multibyte_utf8_is_not_truncated_or_panicking() {
        // "世" is a 3-byte UTF-8 character: the buggy `end + 6` offset used
        // to land one byte inside it (not a char boundary) and panic.
        let body =
            body("private", "internal_approved", "reports").replace("hello\n", "世界hello\n");
        let (_, markdown) = parse_expression_body(&body).unwrap();
        assert_eq!(markdown, "世界hello\n");
    }

    #[test]
    fn markdown_immediately_following_the_delimiter_is_empty_not_panicking() {
        // The buggy `end + 6` offset was one past the end of `rest` when the
        // body ended right after the closing "---\n", which panics on an
        // out-of-bounds slice.
        let body = body("private", "internal_approved", "reports").replace("hello\n", "");
        let (_, markdown) = parse_expression_body(&body).unwrap();
        assert_eq!(markdown, "");
    }

    #[test]
    fn malformed_frontmatter_and_invalid_resources_are_refused() {
        assert_eq!(
            parse_expression_body("no frontmatter").unwrap_err(),
            "expression_pack_frontmatter_invalid"
        );
        let missing_agent_skill_fields = body("private", "internal_approved", "reports")
            .replace("name: company-artifact-design\n", "")
            .replace("description: Company artifact design guidance.\n", "");
        assert_eq!(
            parse_expression_body(&missing_agent_skill_fields).unwrap_err(),
            "expression_pack_frontmatter_invalid"
        );
        for invalid in [
            body("private", "internal_approved", "reports")
                .replace("href: assets/company-brand.css", "href: ''"),
            body("private", "internal_approved", "reports")
                .replace("media_type: text/css", "media_type: ''"),
            body("private", "internal_approved", "reports")
                .replace("version: 1.0.0", "version: ''"),
            body("private", "unreviewed", "reports"),
        ] {
            assert_eq!(
                parse_expression_body(&invalid).unwrap_err(),
                "expression_pack_frontmatter_invalid"
            );
        }
    }

    #[test]
    fn unsupported_surfaces_and_unverified_fixtures_are_refused() {
        assert_eq!(
            parse_expression_body(&body("private", "internal_approved", "email")).unwrap_err(),
            "expression_pack_surface_unsupported"
        );
        let mut row = row();
        row.eval_fixtures = SqlxJson(json!([{"fixture_id": "different-fixture"}]));
        assert_eq!(
            resolve_row(row).unwrap_err(),
            "expression_pack_eval_fixtures_unverified"
        );
    }

    #[test]
    fn public_eligibility_requires_trust_approval_and_asset_rights() {
        let public = parse_expression_body(&body("public_eligible", "public_approved", "reports"))
            .unwrap()
            .0;
        assert!(validate_public_eligibility(&public.expression, "trusted").is_ok());
        assert_eq!(
            validate_public_eligibility(&public.expression, "reviewed").unwrap_err(),
            "expression_pack_public_eligibility_refused"
        );
        let internal =
            parse_expression_body(&body("public_eligible", "internal_approved", "reports"))
                .unwrap()
                .0;
        assert_eq!(
            validate_public_eligibility(&internal.expression, "trusted").unwrap_err(),
            "expression_pack_public_eligibility_refused"
        );
    }

    #[test]
    fn lifecycle_enablement_and_quarantine_are_consistent() {
        let mut candidate = row();
        candidate.lifecycle = "candidate".into();
        candidate.runtime_promoted = false;
        assert_eq!(
            resolve_row(candidate).unwrap_err(),
            "expression_pack_not_promoted"
        );
        let mut disabled = row();
        disabled.enabled = false;
        assert_eq!(
            resolve_row(disabled).unwrap_err(),
            "expression_pack_disabled"
        );
        let mut quarantined = row();
        quarantined.trust_state = "quarantined".into();
        assert_eq!(
            resolve_row(quarantined).unwrap_err(),
            "expression_pack_quarantined"
        );
    }

    #[test]
    fn digest_changes_with_company_skill_body_spec_and_surface() {
        let baseline = resolve_row(row()).unwrap().projection_digest;

        let mut different_company = row();
        different_company.company_id = Uuid::from_u128(3);
        assert_ne!(
            baseline,
            resolve_row(different_company).unwrap().projection_digest
        );

        let mut different_skill = row();
        different_skill.version = "1.0.1".into();
        assert_ne!(
            baseline,
            resolve_row(different_skill).unwrap().projection_digest
        );

        let mut different_contract = row();
        different_contract.content_sha256 =
            "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".into();
        assert_ne!(
            baseline,
            resolve_row(different_contract).unwrap().projection_digest
        );

        let mut different_body = row();
        different_body.body = different_body.body.replace("hello", "goodbye");
        assert_ne!(
            baseline,
            resolve_row(different_body).unwrap().projection_digest
        );

        let mut different_surface = row();
        different_surface.body = body("private", "internal_approved", "proposals");
        assert_ne!(
            baseline,
            resolve_row(different_surface).unwrap().projection_digest
        );
    }

    #[test]
    fn capability_selector_converges_duplicates_and_rejects_ambiguity() {
        let first = json!({"kind":"pack","ref":"expression:a","role":"required"});
        assert_eq!(
            select_expression_ref(&[first.clone(), first]).unwrap(),
            "expression:a"
        );
        assert_eq!(
            select_expression_ref(&[
                json!({"kind":"pack","ref":"expression:a"}),
                json!({"kind":"pack","ref":"expression:b"})
            ])
            .unwrap_err(),
            "expression_pack_binding_ambiguous"
        );
    }
}
