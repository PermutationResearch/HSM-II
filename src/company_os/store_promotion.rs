//! Store promotion pipeline: RooDB / Ladybug artifacts → Postgres Company OS.
//!
//! RooDB skills and Ladybug beliefs enter the retained candidate queue. Every
//! valid claim in a batch survives for evidence review, outside live retrieval.
//!
//! Only published memories receive a `store_promotions` row or an embedding.

use axum::{
    extract::{Extension, Path, State},
    http::{HeaderMap, StatusCode},
    routing::post,
    Json, Router,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::console::ConsoleState;

use super::memory_arbitrator::{self, MemoryWriteRequest};
use super::no_db;
use super::verify_company;

const MAX_BATCH_SIZE: usize = 500;

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/promote/roodb-skills",
            post(promote_roodb_skills),
        )
        .route(
            "/api/company/companies/:company_id/promote/ladybug-bundle",
            post(import_ladybug_bundle),
        )
        .route(
            "/api/company/companies/:company_id/promote/rollback/:promotion_id",
            post(rollback_promotion),
        )
        .route(
            "/api/company/companies/:company_id/promotions",
            axum::routing::get(list_promotions),
        )
}

fn db_err(e: impl std::fmt::Display) -> (StatusCode, Json<Value>) {
    tracing::error!(target: "hsm.store_promotion", error = %e, "database error");
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({ "error": "Internal database error" })),
    )
}

// ── Types ────────────────────────────────────────────────────────────────

#[derive(Deserialize)]
struct RooDbPromoteBody {
    #[serde(default)]
    skills: Option<Vec<RooDbSkillInput>>,
    #[serde(default = "default_promoted_by", rename = "promoted_by")]
    _requested_promoter: String,
}

fn default_promoted_by() -> String {
    "operator".into()
}

#[derive(Deserialize, Serialize, Clone)]
struct RooDbSkillInput {
    skill_id: String,
    title: String,
    principle: String,
    #[serde(default = "default_level")]
    level: String,
    role: Option<String>,
    task: Option<String>,
    #[serde(default = "default_confidence")]
    confidence: f64,
    #[serde(default)]
    usage_count: u64,
    #[serde(default)]
    success_count: u64,
    #[serde(default)]
    failure_count: u64,
    #[serde(default = "default_status")]
    status: String,
}

fn default_level() -> String {
    "General".into()
}
fn default_confidence() -> f64 {
    0.5
}
fn default_status() -> String {
    "active".into()
}

#[derive(Deserialize)]
struct LadybugBundleBody {
    #[serde(default)]
    beliefs: Vec<LadybugBeliefInput>,
    #[serde(default = "default_promoted_by", rename = "promoted_by")]
    _requested_promoter: String,
}

#[derive(Deserialize, Serialize, Clone)]
struct LadybugBeliefInput {
    id: Option<String>,
    content: String,
    #[serde(default)]
    title: Option<String>,
    #[serde(default = "default_confidence")]
    confidence: f64,
    #[serde(default)]
    source: Option<String>,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    abstract_l0: Option<String>,
    #[serde(default)]
    overview_l1: Option<String>,
    #[serde(default)]
    owner_namespace: Option<String>,
}

// ── RooDB → Postgres promotion (C1: transactional, I2: company check, I5: no leak) ──

async fn promote_roodb_skills(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<RooDbPromoteBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let pool = st.company_db.as_ref().ok_or_else(no_db)?;
    verify_company(pool, company_id).await?;

    let skills = match body.skills {
        Some(s) if !s.is_empty() => s,
        _ => {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(
                    json!({ "error": "Provide `skills` array (fetched from RooDB) in the request body." }),
                ),
            ));
        }
    };

    if skills.len() > MAX_BATCH_SIZE {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(
                json!({ "error": format!("Batch size {} exceeds maximum {MAX_BATCH_SIZE}", skills.len()) }),
            ),
        ));
    }

    let mut tx = pool.begin().await.map_err(db_err)?;
    admission.require_company(company_id)?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_VALIDATION,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_VALIDATION,
    )
    .await?;

    let mut promoted = 0u32;
    let mut retained_candidates = 0u32;
    let mut skipped = 0u32;
    let mut rows: Vec<Value> = Vec::new();
    let mut embed_after_commit: Vec<(Uuid, String, String)> = Vec::new();

    for skill in &skills {
        let already = sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM store_promotions WHERE company_id = $1 AND source_store = 'roodb' AND source_id = $2 AND status = 'promoted')",
        )
        .bind(company_id)
        .bind(&skill.skill_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(db_err)?;

        if already {
            skipped += 1;
            continue;
        }

        let snapshot = serde_json::to_value(skill).unwrap_or_default();

        let title = format!("[skill] {}", skill.title);
        let body_text = format!(
            "**Principle:** {}\n\n**Level:** {} | **Confidence:** {:.2} | **Usage:** {} (success {}, failure {})\n\n**Status:** {}{}{}",
            skill.principle,
            skill.level,
            skill.confidence,
            skill.usage_count,
            skill.success_count,
            skill.failure_count,
            skill.status,
            skill
                .role
                .as_deref()
                .map(|r| format!("\n**Role:** {}", r))
                .unwrap_or_default(),
            skill
                .task
                .as_deref()
                .map(|t| format!("\n**Task:** {}", t))
                .unwrap_or_default(),
        );

        let tags: Vec<String> = {
            let mut t = vec!["skill".to_string(), "roodb_promotion".to_string()];
            if let Some(ref r) = skill.role {
                t.push(format!("role:{}", r));
            }
            t
        };

        let mut mem_req = MemoryWriteRequest::store_promotion_roodb(
            company_id,
            &skill.skill_id,
            title,
            body_text,
            tags,
            format!("roodb://skills/{}", skill.skill_id),
            &actor,
        );
        let mem_id = match memory_arbitrator::write_memory_tx(&mut tx, &mut mem_req)
            .await
            .map_err(db_err)?
        {
            memory_arbitrator::MemoryWriteTxOutcome::Stored { memory_id, .. } => memory_id,
            memory_arbitrator::MemoryWriteTxOutcome::Denied { denial } => {
                if denial.receipt().action == super::memory_admission::AdmissionAction::Quarantine {
                    let candidate_id =
                        memory_arbitrator::retain_memory_candidate_tx(&mut tx, &denial)
                            .await
                            .map_err(db_err)?;
                    rows.push(json!({
                        "candidate_id": candidate_id,
                        "memory_id": Value::Null,
                        "evidence_state": "candidate",
                        "skill_id": skill.skill_id,
                        "title": skill.title,
                    }));
                    retained_candidates += 1;
                    continue;
                }
                let denial_error = denial.error();
                memory_arbitrator::rollback_and_persist_memory_denial(pool, tx, denial)
                    .await
                    .map_err(db_err)?;
                return Err(db_err(denial_error));
            }
        };
        embed_after_commit.push((mem_id, mem_req.title, mem_req.body));

        let promo_id = sqlx::query_scalar::<_, Uuid>(
            r#"INSERT INTO store_promotions
               (company_id, source_store, source_id, source_snapshot, target_table, target_id, promoted_by)
               VALUES ($1, 'roodb', $2, $3, 'company_memory_entries', $4, $5)
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(&skill.skill_id)
        .bind(&snapshot)
        .bind(mem_id)
        .bind(&actor)
        .fetch_one(&mut *tx)
        .await
        .map_err(db_err)?;

        rows.push(json!({
            "promotion_id": promo_id,
            "memory_id": mem_id,
            "skill_id": skill.skill_id,
            "title": skill.title,
        }));
        promoted += 1;
    }

    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "roodb_skills_review_requested",
        "company",
        &company_id.to_string(),
        json!({
            "promoted": promoted,
            "retained_candidates": retained_candidates,
            "skipped_already_promoted": skipped,
            "rows": &rows,
        }),
        &governance,
    )
    .await?;

    tx.commit().await.map_err(db_err)?;

    let pool_embed = pool.clone();
    for (id, title, body) in embed_after_commit {
        memory_arbitrator::spawn_memory_embed(&pool_embed, id, title, body);
    }

    Ok(Json(json!({
        "ok": true,
        "promoted": promoted,
        "retained_candidates": retained_candidates,
        "skipped_already_promoted": skipped,
        "rows": rows,
    })))
}

// ── Ladybug bundle → Postgres import (C1: transactional, I2: company check) ──

async fn import_ladybug_bundle(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<LadybugBundleBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let pool = st.company_db.as_ref().ok_or_else(no_db)?;
    verify_company(pool, company_id).await?;

    if body.beliefs.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "Provide `beliefs` array in the request body." })),
        ));
    }

    if body.beliefs.len() > MAX_BATCH_SIZE {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(
                json!({ "error": format!("Batch size {} exceeds maximum {MAX_BATCH_SIZE}", body.beliefs.len()) }),
            ),
        ));
    }

    let mut tx = pool.begin().await.map_err(db_err)?;
    admission.require_company(company_id)?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_VALIDATION,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_VALIDATION,
    )
    .await?;

    let mut imported = 0u32;
    let mut retained_candidates = 0u32;
    let mut skipped = 0u32;
    let mut rows: Vec<Value> = Vec::new();
    let mut embed_after_commit: Vec<(Uuid, String, String)> = Vec::new();

    for (idx, belief) in body.beliefs.iter().enumerate() {
        let source_id = belief
            .id
            .clone()
            .unwrap_or_else(|| format!("ladybug_belief_{}", idx));

        let already = sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM store_promotions WHERE company_id = $1 AND source_store = 'ladybug' AND source_id = $2 AND status = 'promoted')",
        )
        .bind(company_id)
        .bind(&source_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(db_err)?;

        if already {
            skipped += 1;
            continue;
        }

        let snapshot = serde_json::to_value(belief).unwrap_or_default();

        let title = belief
            .title
            .clone()
            .unwrap_or_else(|| truncate_title(&belief.content, 120));

        let tags: Vec<String> = {
            let mut t = belief.tags.clone();
            t.push("ladybug_import".to_string());
            if let Some(ref ns) = belief.owner_namespace {
                t.push(format!("namespace:{}", ns));
            }
            t.sort();
            t.dedup();
            t
        };

        let source_label = belief
            .source
            .clone()
            .unwrap_or_else(|| "ladybug_import".into());

        let mut mem_req = MemoryWriteRequest::store_promotion_ladybug(
            company_id,
            belief.id.clone(),
            title.clone(),
            belief.content.clone(),
            tags,
            source_label,
            format!("ladybug://beliefs/{}", source_id),
            belief.abstract_l0.clone(),
            belief.overview_l1.clone(),
            &actor,
        );
        let mem_id = match memory_arbitrator::write_memory_tx(&mut tx, &mut mem_req)
            .await
            .map_err(db_err)?
        {
            memory_arbitrator::MemoryWriteTxOutcome::Stored { memory_id, .. } => memory_id,
            memory_arbitrator::MemoryWriteTxOutcome::Denied { denial } => {
                if denial.receipt().action == super::memory_admission::AdmissionAction::Quarantine {
                    let candidate_id =
                        memory_arbitrator::retain_memory_candidate_tx(&mut tx, &denial)
                            .await
                            .map_err(db_err)?;
                    rows.push(json!({
                        "candidate_id": candidate_id,
                        "memory_id": Value::Null,
                        "evidence_state": "candidate",
                        "source_id": source_id,
                        "title": title,
                    }));
                    retained_candidates += 1;
                    continue;
                }
                let denial_error = denial.error();
                memory_arbitrator::rollback_and_persist_memory_denial(pool, tx, denial)
                    .await
                    .map_err(db_err)?;
                return Err(db_err(denial_error));
            }
        };
        embed_after_commit.push((mem_id, mem_req.title, mem_req.body));

        let promo_id = sqlx::query_scalar::<_, Uuid>(
            r#"INSERT INTO store_promotions
               (company_id, source_store, source_id, source_snapshot, target_table, target_id, promoted_by)
               VALUES ($1, 'ladybug', $2, $3, 'company_memory_entries', $4, $5)
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(&source_id)
        .bind(&snapshot)
        .bind(mem_id)
        .bind(&actor)
        .fetch_one(&mut *tx)
        .await
        .map_err(db_err)?;

        rows.push(json!({
            "promotion_id": promo_id,
            "memory_id": mem_id,
            "source_id": source_id,
            "title": title,
        }));
        imported += 1;
    }

    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "ladybug_beliefs_review_requested",
        "company",
        &company_id.to_string(),
        json!({
            "imported": imported,
            "retained_candidates": retained_candidates,
            "skipped_already_imported": skipped,
            "rows": &rows,
        }),
        &governance,
    )
    .await?;

    tx.commit().await.map_err(db_err)?;

    let pool_embed = pool.clone();
    for (id, title, body) in embed_after_commit {
        memory_arbitrator::spawn_memory_embed(&pool_embed, id, title, body);
    }

    Ok(Json(json!({
        "ok": true,
        "imported": imported,
        "retained_candidates": retained_candidates,
        "skipped_already_imported": skipped,
        "rows": rows,
    })))
}

// ── Rollback (C2: atomic transaction, check DELETE affected) ─────────────

async fn rollback_promotion(
    State(st): State<ConsoleState>,
    Path((company_id, promotion_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let pool = st.company_db.as_ref().ok_or_else(no_db)?;

    let mut tx = pool.begin().await.map_err(db_err)?;
    admission.require_company(company_id)?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_VALIDATION,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_VALIDATION,
    )
    .await?;

    let row = sqlx::query_as::<_, (Uuid, Option<Uuid>, String, String)>(
        "SELECT id, target_id, target_table, status FROM store_promotions WHERE id = $1 AND company_id = $2 FOR UPDATE",
    )
    .bind(promotion_id)
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(db_err)?;

    let Some((_id, target_id, target_table, status)) = row else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "promotion not found" })),
        ));
    };

    if status != "promoted" {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({ "error": format!("promotion status is '{}', not 'promoted'", status) })),
        ));
    }

    if target_table == "company_memory_entries" {
        if let Some(tid) = target_id {
            // A rollback must not end an unresolved contradiction by removing
            // one side; a human owner or admin resolves it first.
            let contested =
                super::memory_arbitrator::unresolved_contradictions(&mut *tx, company_id, &[tid])
                    .await
                    .map_err(db_err)?;
            if let Some(others) = contested.get(&tid) {
                return Err((
                    StatusCode::CONFLICT,
                    Json(json!({
                        "error": "the promoted memory has an unresolved contradiction",
                        "reason_code": "memory_contradiction_unresolved",
                        "contested_with": others,
                        "detail": "a human owner or admin resolves it through memory-contradictions/resolve before rollback",
                    })),
                ));
            }
            sqlx::query("DELETE FROM company_memory_entries WHERE id = $1 AND company_id = $2")
                .bind(tid)
                .bind(company_id)
                .execute(&mut *tx)
                .await
                .map_err(db_err)?;
        }
    }

    sqlx::query("UPDATE store_promotions SET status = 'rolled_back' WHERE id = $1")
        .bind(promotion_id)
        .execute(&mut *tx)
        .await
        .map_err(db_err)?;

    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "promotion_rollback",
        "promotion",
        &promotion_id.to_string(),
        json!({
            "target_table": target_table,
            "target_id": target_id,
        }),
        &governance,
    )
    .await?;

    tx.commit().await.map_err(db_err)?;

    Ok(Json(json!({ "ok": true, "rolled_back": promotion_id })))
}

// ── List promotions ──────────────────────────────────────────────────────

#[derive(Deserialize)]
struct ListPromotionsQuery {
    #[serde(default)]
    source_store: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default = "default_limit")]
    limit: i64,
}

fn default_limit() -> i64 {
    100
}

async fn list_promotions(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    axum::extract::Query(q): axum::extract::Query<ListPromotionsQuery>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let pool = st.company_db.as_ref().ok_or_else(no_db)?;
    // Promoted memory ids, promoting actors, and source snapshots are company
    // data; the transport bearer alone does not bind this read to the company.
    super::http_ops::require_company_read_principal(pool, company_id, &headers).await?;

    let rows = sqlx::query_as::<
        _,
        (
            Uuid,
            Uuid,
            String,
            String,
            Value,
            String,
            Option<Uuid>,
            String,
            String,
            String,
        ),
    >(
        r#"SELECT id, company_id, source_store, source_id, source_snapshot,
                  target_table, target_id, promoted_by, status, created_at::text
           FROM store_promotions
           WHERE company_id = $1
             AND ($2::text IS NULL OR source_store = $2)
             AND ($3::text IS NULL OR status = $3)
           ORDER BY created_at DESC
           LIMIT $4"#,
    )
    .bind(company_id)
    .bind(&q.source_store)
    .bind(&q.status)
    .bind(q.limit.min(500))
    .fetch_all(pool)
    .await
    .map_err(db_err)?;

    let promotions: Vec<Value> = rows
        .into_iter()
        .map(
            |(
                id,
                cid,
                source_store,
                source_id,
                snapshot,
                target_table,
                target_id,
                promoted_by,
                status,
                created_at,
            )| {
                json!({
                    "id": id,
                    "company_id": cid,
                    "source_store": source_store,
                    "source_id": source_id,
                    "source_snapshot": snapshot,
                    "target_table": target_table,
                    "target_id": target_id,
                    "promoted_by": promoted_by,
                    "status": status,
                    "created_at": created_at,
                })
            },
        )
        .collect();

    Ok(Json(json!({ "promotions": promotions })))
}

// ── Helpers (C4: UTF-8 safe truncate) ────────────────────────────────────

fn truncate_title(s: &str, max: usize) -> String {
    let first_line = s.lines().next().unwrap_or(s);
    if first_line.len() <= max {
        first_line.to_string()
    } else {
        let boundary = first_line
            .char_indices()
            .take_while(|(i, _)| *i <= max)
            .last()
            .map(|(i, _)| i)
            .unwrap_or(0);
        format!("{}…", &first_line[..boundary])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::PgPool;

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn imported_batches_retain_every_claim_without_publishing_memory(pool: PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('store-candidates','Store candidates') RETURNING id",
        ).fetch_one(&pool).await.unwrap();
        let owner_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role) VALUES($1,'import-reviewer','owner') RETURNING id",
        ).bind(company_id).fetch_one(&pool).await.unwrap();
        let token = "hsm_principal_store_candidates";
        sqlx::query(
            "INSERT INTO company_principal_tokens(company_id,principal,token_hash,created_by,principal_kind,principal_id)
             VALUES($1,'import-reviewer',$2,'import-reviewer','company_agent',$3)",
        ).bind(company_id)
            .bind(crate::company_os::work_package_governance::hash_principal_token(token))
            .bind(owner_id).execute(&pool).await.unwrap();
        let mut headers = HeaderMap::new();
        headers.insert(
            crate::company_os::work_package_governance::PRINCIPAL_TOKEN_HEADER,
            token.parse().unwrap(),
        );
        let admission = super::super::http_api::VerifiedMutationAdmission {
            company_id,
            actor: "import-reviewer".into(),
            platform_authority: false,
        };
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-store-candidates"),
            Some(pool.clone()),
        );
        let Json(roodb) = promote_roodb_skills(
            State(state.clone()),
            Path(company_id),
            headers.clone(),
            Extension(admission.clone()),
            Json(
                serde_json::from_value(json!({
                    "promoted_by":"forged-writer",
                    "skills":[{"skill_id":"one","title":"One","principle":"First claim"},
                        {"skill_id":"two","title":"Two","principle":"Second claim"}]
                }))
                .unwrap(),
            ),
        )
        .await
        .expect("whole RooDB batch must be retained");
        let Json(ladybug) = import_ladybug_bundle(
            State(state),
            Path(company_id),
            headers,
            Extension(admission),
            Json(
                serde_json::from_value(json!({
                    "promoted_by":"forged-writer",
                    "beliefs":[{"id":"one","content":"First belief"},
                        {"id":"two","content":"Second belief"}]
                }))
                .unwrap(),
            ),
        )
        .await
        .expect("whole Ladybug batch must be retained");
        assert_eq!(roodb["promoted"], 0);
        assert_eq!(ladybug["imported"], 0);
        for response in [&roodb, &ladybug] {
            assert_eq!(response["retained_candidates"], 2);
            let rows = response["rows"].as_array().unwrap();
            assert_eq!(rows.len(), 2);
            for row in rows {
                let candidate_id = Uuid::parse_str(row["candidate_id"].as_str().unwrap()).unwrap();
                assert_eq!(row["evidence_state"], "candidate");
                assert!(row["memory_id"].is_null());
                let stored:(String,Option<String>,Option<Uuid>)=sqlx::query_as(
                    "SELECT review_state,written_by,writer_principal_id FROM company_memory_quarantine WHERE company_id=$1 AND candidate_id=$2",
                ).bind(company_id).bind(candidate_id).fetch_one(&pool).await.unwrap();
                assert_eq!(
                    stored,
                    (
                        "pending".into(),
                        Some("import-reviewer".into()),
                        Some(owner_id)
                    )
                );
            }
        }
        let published: i64 =
            sqlx::query_scalar("SELECT count(*) FROM company_memory_entries WHERE company_id=$1")
                .bind(company_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        let promotions: i64 =
            sqlx::query_scalar("SELECT count(*) FROM store_promotions WHERE company_id=$1")
                .bind(company_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(
            published, 0,
            "held claims must not enter retrieval or receive embeddings"
        );
        assert_eq!(
            promotions, 0,
            "held claims must not be reported as published promotions"
        );
        let receipts:i64=sqlx::query_scalar(
            "SELECT count(*) FROM company_memory_admission_receipts WHERE company_id=$1 AND decision='quarantine'",
        ).bind(company_id).fetch_one(&pool).await.unwrap();
        assert_eq!(
            receipts, 4,
            "every retained claim must have an admission receipt"
        );
    }

    /// Seeds an active company agent with a principal token and returns the
    /// headers that authenticate as it.
    async fn read_principal_headers(pool: &PgPool, company_id: Uuid, name: &str) -> HeaderMap {
        let principal_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,$2,'worker','active') RETURNING id",
        )
        .bind(company_id)
        .bind(name)
        .fetch_one(pool)
        .await
        .expect("seed principal");
        let token = format!("hsmp_promotion_read_{}", Uuid::new_v4().simple());
        sqlx::query(
            "INSERT INTO company_principal_tokens(company_id,principal,token_hash,created_by,principal_kind,principal_id) VALUES($1,$2,$3,'test','company_agent',$4)",
        )
        .bind(company_id)
        .bind(name)
        .bind(crate::company_os::work_package_governance::hash_principal_token(&token))
        .bind(principal_id)
        .execute(pool)
        .await
        .expect("seed principal token");
        let mut headers = HeaderMap::new();
        headers.insert(
            crate::company_os::work_package_governance::PRINCIPAL_TOKEN_HEADER,
            token.parse().expect("principal token header"),
        );
        headers
    }

    /// Rolling back a promotion deletes its memory; while that memory is one
    /// side of an unresolved contradiction the rollback waits for a human
    /// resolution instead of quietly ending the conflict.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn rollback_refuses_while_the_promoted_memory_is_contested(pool: PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('promotion-contested','Promotion contested') RETURNING id",
        ).fetch_one(&pool).await.unwrap();
        let owner_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role) VALUES($1,'import-reviewer','owner') RETURNING id",
        ).bind(company_id).fetch_one(&pool).await.unwrap();
        let token = "hsm_principal_promotion_contested";
        sqlx::query(
            "INSERT INTO company_principal_tokens(company_id,principal,token_hash,created_by,principal_kind,principal_id)
             VALUES($1,'import-reviewer',$2,'import-reviewer','company_agent',$3)",
        ).bind(company_id)
            .bind(crate::company_os::work_package_governance::hash_principal_token(token))
            .bind(owner_id).execute(&pool).await.unwrap();
        let mut headers = HeaderMap::new();
        headers.insert(
            crate::company_os::work_package_governance::PRINCIPAL_TOKEN_HEADER,
            token.parse().unwrap(),
        );
        let admission = super::super::http_api::VerifiedMutationAdmission {
            company_id,
            actor: "import-reviewer".into(),
            platform_authority: false,
        };
        let promoted: Uuid = sqlx::query_scalar(
            "INSERT INTO company_memory_entries(company_id,scope,title,body) VALUES($1,'shared','owner','Alice owns billing') RETURNING id",
        ).bind(company_id).fetch_one(&pool).await.unwrap();
        let rival: Uuid = sqlx::query_scalar(
            "INSERT INTO company_memory_entries(company_id,scope,title,body) VALUES($1,'shared','owner','Bob owns billing') RETURNING id",
        ).bind(company_id).fetch_one(&pool).await.unwrap();
        sqlx::query(
            "INSERT INTO memory_edges(company_id,from_memory_id,to_memory_id,relation_type) VALUES($1,$2,$3,'contradicts')",
        ).bind(company_id).bind(rival).bind(promoted).execute(&pool).await.unwrap();
        let promotion_id: Uuid = sqlx::query_scalar(
            "INSERT INTO store_promotions(company_id,source_store,source_id,target_table,target_id)
             VALUES($1,'roodb','skill-one','company_memory_entries',$2) RETURNING id",
        )
        .bind(company_id)
        .bind(promoted)
        .fetch_one(&pool)
        .await
        .unwrap();
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-promotion-contested"),
            Some(pool.clone()),
        );

        let refused = rollback_promotion(
            State(state),
            Path((company_id, promotion_id)),
            headers,
            Extension(admission),
        )
        .await
        .expect_err("a contested promoted memory is not rolled back");
        assert_eq!(refused.0, StatusCode::CONFLICT, "{:?}", refused.1);
        let still_there: bool =
            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM company_memory_entries WHERE id=$1)")
                .bind(promoted)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert!(still_there, "the refused rollback deletes nothing");
    }

    /// Promoted memory ids, promoting actors, and source snapshots are company
    /// data: the shared transport bearer alone must not list them, only a
    /// principal of this company may.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn promotion_listing_requires_a_principal_of_this_company(pool: PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('promotion-read','Promotion read') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("seed company");
        let other_company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('promotion-read-other','Other') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("seed other company");
        let own = read_principal_headers(&pool, company_id, "promotion-reader").await;
        let foreign = read_principal_headers(&pool, other_company_id, "foreign-reader").await;
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-promotion-read"),
            Some(pool.clone()),
        );
        let query = || ListPromotionsQuery {
            source_store: None,
            status: None,
            limit: default_limit(),
        };

        for headers in [HeaderMap::new(), foreign] {
            let refused = list_promotions(
                State(state.clone()),
                Path(company_id),
                axum::extract::Query(query()),
                headers,
            )
            .await
            .expect_err("promotion listing needs a principal of this company");
            assert_eq!(refused.0, StatusCode::UNAUTHORIZED);
        }

        let Json(listing) = list_promotions(
            State(state),
            Path(company_id),
            axum::extract::Query(query()),
            own,
        )
        .await
        .expect("a principal of this company lists its promotions");
        assert!(listing["promotions"].is_array());
    }
}
