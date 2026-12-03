//! Referential integrity for task capability requirements.
//!
//! Draft tasks may carry flexible links, but an authoritative claim must not
//! proceed when a required executable capability points at nothing in the
//! selected company's catalogs.

use serde_json::Value;
use sqlx::{PgConnection, PgPool, Postgres, Transaction};
use std::collections::BTreeSet;
use uuid::Uuid;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RequiredCapabilityRef {
    pub kind: String,
    pub reference: String,
}

// These are the stable capability keys for the two built-in pack catalogs:
// the legacy operating packs and the versioned Company Passport starter
// packs in config/company-passport-industry-packs.v1.json. They are curated
// source capabilities, so they do not require a per-company database row.
const BUILTIN_PACK_IDS: &[&str] = &[
    "email_ops",
    "support_triage",
    "finance_ops",
    "growth_campaigns",
    "fulfillment_recovery",
    "property_management",
    "gestion_velora",
    "professional_services",
    "retail_ecommerce",
    "general_business",
];

fn is_builtin_pack_reference(reference: &str) -> bool {
    BUILTIN_PACK_IDS
        .iter()
        .any(|candidate| candidate.eq_ignore_ascii_case(reference))
}

pub(crate) fn required_capability_refs(value: &Value) -> Vec<RequiredCapabilityRef> {
    let mut refs = BTreeSet::new();
    for item in value.as_array().into_iter().flatten() {
        let kind = item
            .get("kind")
            .and_then(Value::as_str)
            .unwrap_or("skill")
            .trim()
            .to_ascii_lowercase();
        let Some(reference) = item
            .get("ref")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|reference| !reference.is_empty())
        else {
            continue;
        };
        let role = item
            .get("role")
            .and_then(Value::as_str)
            .unwrap_or("required")
            .trim()
            .to_ascii_lowercase();
        if matches!(role.as_str(), "optional" | "advisory" | "related") {
            continue;
        }
        // "ticket" | "mode" | "label" are the non-capability kinds in
        // http_tasks::normalize_capability_refs's write-time whitelist
        // (skill|sop|tool|pack|agent|ticket|mode|label); this module never
        // gates them, so they are dropped here by design. Anything outside
        // that whole eight-kind vocabulary is a malformed or typo'd kind
        // (e.g. "skills") and must not be silently dropped the same way:
        // it falls through so `capability_exists`'s fail-closed default
        // refuses the claim instead of the requirement vanishing unnoticed.
        if matches!(kind.as_str(), "ticket" | "mode" | "label") {
            continue;
        }
        refs.insert((kind, reference.to_ascii_lowercase()));
    }
    refs.into_iter()
        .map(|(kind, reference)| RequiredCapabilityRef { kind, reference })
        .collect()
}

async fn capability_exists(
    connection: &mut PgConnection,
    company_id: Uuid,
    capability: &RequiredCapabilityRef,
) -> Result<bool, sqlx::Error> {
    match capability.kind.as_str() {
        "skill" => {
            sqlx::query_scalar(
                r#"SELECT
                    EXISTS(SELECT 1 FROM company_skills
                            WHERE company_id=$1 AND lower(slug)=lower($2))
                    OR EXISTS(
                        SELECT 1
                          FROM company_agents agent
                         WHERE agent.company_id=$1 AND agent.status='active'
                           AND (
                             EXISTS(SELECT 1 FROM unnest(string_to_array(COALESCE(agent.capabilities,''),',')) item
                                     WHERE lower(btrim(item))=lower($2))
                             OR EXISTS(SELECT 1
                                         FROM jsonb_array_elements_text(
                                           CASE WHEN jsonb_typeof(agent.adapter_config->'paperclip'->'skills')='array'
                                                THEN agent.adapter_config->'paperclip'->'skills'
                                                ELSE '[]'::jsonb END) item
                                        WHERE lower(btrim(item))=lower($2))
                           )
                    )"#,
            )
            .bind(company_id)
            .bind(&capability.reference)
            .fetch_one(&mut *connection)
            .await
        }
        "tool" => {
            sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM company_tool_catalog WHERE company_id=$1 AND lower(tool_key)=lower($2) AND active=true)",
            )
            .bind(company_id)
            .bind(&capability.reference)
            .fetch_one(&mut *connection)
            .await
        }
        "agent" => {
            sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM company_agents WHERE company_id=$1 AND (lower(name)=lower($2) OR id::text=$2) AND status='active')",
            )
            .bind(company_id)
            .bind(&capability.reference)
            .fetch_one(&mut *connection)
            .await
        }
        "sop" => {
            sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM company_routines WHERE company_id=$1 AND (lower(slug)=lower($2) OR id::text=$2) AND status='active')",
            )
            .bind(company_id)
            .bind(&capability.reference)
            .fetch_one(&mut *connection)
            .await
        }
        "workflow_definition" => {
            sqlx::query_scalar(
                r#"SELECT EXISTS(SELECT 1 FROM company_workflow_definitions definition
                    WHERE definition.company_id=$1 AND lower(definition.slug)=lower($2)
                      AND definition.archived_at IS NULL
                      AND EXISTS(SELECT 1 FROM company_workflow_definition_versions version
                          WHERE version.company_id=definition.company_id
                            AND version.definition_id=definition.id))"#,
            ).bind(company_id).bind(&capability.reference).fetch_one(&mut *connection).await
        }
        "pack" => Ok(is_builtin_pack_reference(&capability.reference)),
        // Reached for a kind outside the supported vocabulary that
        // `required_capability_refs` recognizes (the kinds handled above,
        // plus "ticket"/"mode"/"label" filtered out before this point) —
        // i.e. a malformed or typo'd kind. Fail closed: it is unresolved,
        // not silently resolved, so the claim gate refuses it.
        _ => Ok(false),
    }
}

pub(crate) async fn unresolved_required_capability_refs_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    refs: &Value,
) -> Result<Vec<RequiredCapabilityRef>, sqlx::Error> {
    let mut unresolved = Vec::new();
    for capability in required_capability_refs(refs) {
        if !capability_exists(tx, company_id, &capability).await? {
            unresolved.push(capability);
        }
    }
    Ok(unresolved)
}

pub(crate) async fn required_capability_resolution(
    pool: &PgPool,
    company_id: Uuid,
    refs: &Value,
) -> Result<Value, sqlx::Error> {
    let mut connection = pool.acquire().await?;
    let required = required_capability_refs(refs);
    let mut rows = Vec::with_capacity(required.len());
    for capability in required {
        let resolved = capability_exists(&mut connection, company_id, &capability).await?;
        rows.push(serde_json::json!({
            "kind": capability.kind,
            "ref": capability.reference,
            "required": true,
            "status": if resolved { "verified" } else { "missing" },
        }));
    }
    let admission = if rows.iter().all(|row| row["status"] == "verified") {
        "eligible"
    } else {
        "refused_unresolved_required_capability"
    };
    Ok(serde_json::json!({
        "schema": "company_os.capability_resolution.v1",
        "company_id": company_id,
        "requirements": rows,
        "admission": admission,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn extracts_only_required_executable_capabilities() {
        assert_eq!(
            required_capability_refs(&json!([
                {"kind":"skill","ref":" Rust "},
                {"kind":"tool","ref":"weekly-report"},
                {"kind":"agent","ref":"reviewer","role":"optional"},
                {"kind":"label","ref":"urgent"},
                {"kind":"sop","ref":"release"},
                {"kind":"skill","ref":"rust"}
            ])),
            vec![
                RequiredCapabilityRef {
                    kind: "skill".into(),
                    reference: "rust".into()
                },
                RequiredCapabilityRef {
                    kind: "sop".into(),
                    reference: "release".into()
                },
                RequiredCapabilityRef {
                    kind: "tool".into(),
                    reference: "weekly-report".into()
                },
            ]
        );
    }

    #[test]
    fn recognizes_legacy_and_company_passport_pack_capabilities() {
        for reference in [
            "email_ops",
            "gestion_velora",
            "property_management",
            "professional_services",
            "retail_ecommerce",
            "general_business",
        ] {
            assert!(
                is_builtin_pack_reference(reference),
                "expected built-in pack {reference}"
            );
        }
        assert!(!is_builtin_pack_reference("invented_pack"));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn resolves_company_catalogs_and_reports_missing_required_refs(pool: PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('capability-integrity','Capability Integrity') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO company_agents(company_id,name,status,capabilities) VALUES($1,'builder','active','rust')",
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO company_tool_catalog(company_id,tool_key,display_name,active) VALUES($1,'weekly-report','Weekly Report',true)",
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .unwrap();

        let resolved = required_capability_resolution(
            &pool,
            company_id,
            &json!([
                {"kind":"skill","ref":"rust"},
                {"kind":"tool","ref":"weekly-report"},
                {"kind":"pack","ref":"gestion_velora"}
            ]),
        )
        .await
        .unwrap();
        assert_eq!(resolved["admission"], "eligible");

        let missing = required_capability_resolution(
            &pool,
            company_id,
            &json!([{"kind":"tool","ref":"invented-tool"}]),
        )
        .await
        .unwrap();
        assert_eq!(
            missing["admission"],
            "refused_unresolved_required_capability"
        );
        assert_eq!(missing["requirements"][0]["status"], "missing");
    }
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn archived_workflow_definition_is_not_an_executable_capability(pool: PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) \
         VALUES('capability-workflow-archive','Capability Workflow Archive') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("seed workflow capability company");
        let definition_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_workflow_definitions(company_id,slug,created_by) \
         VALUES($1,'deploy-reviewed','test') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("seed workflow definition");
        sqlx::query(
            r#"INSERT INTO company_workflow_definition_versions(
               company_id,definition_id,version,source_text,source_hash,
               definition_hash,compiled_ir,created_by
           ) VALUES(
               $1,$2,1,'source',
               'sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa',
               'sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb',
               $3,'test'
           )"#,
        )
        .bind(company_id)
        .bind(definition_id)
        .bind(sqlx::types::Json(json!({
            "schema": "hsm.company_os.workflow_definition.v2",
            "name": "deploy-reviewed",
            "version": 1,
            "root": {"kind": "task", "id": "work"},
        })))
        .execute(&pool)
        .await
        .expect("seed workflow definition version");

        let required = json!([{
            "kind": "workflow_definition",
            "ref": "deploy-reviewed",
            "required": true,
        }]);
        let active = required_capability_resolution(&pool, company_id, &required)
            .await
            .expect("resolve active workflow definition");
        assert_eq!(active["admission"], "eligible");
        assert_eq!(active["requirements"][0]["status"], "verified");

        sqlx::query(
            "UPDATE company_workflow_definitions \
         SET archived_at=clock_timestamp(),archived_by='test' \
         WHERE company_id=$1 AND id=$2",
        )
        .bind(company_id)
        .bind(definition_id)
        .execute(&pool)
        .await
        .expect("archive workflow definition");

        let archived = required_capability_resolution(&pool, company_id, &required)
            .await
            .expect("resolve archived workflow definition");
        assert_eq!(
            archived["admission"],
            "refused_unresolved_required_capability"
        );
        assert_eq!(archived["requirements"][0]["status"], "missing");
    }
}
