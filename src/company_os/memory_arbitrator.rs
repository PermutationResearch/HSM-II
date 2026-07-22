//! Central memory write path with provenance and byte-budget enforcement.

use sqlx::{Executor, PgPool, Postgres, Transaction};
use uuid::Uuid;

use super::company_memory_hybrid as hybrid;
use super::env_flags;
use super::memory_retrieval::{
    artifact_type_from_tags, context_key_from_tags, normalize_artifact_type,
};
use super::memory_summaries::derive_summary_l0_l1;
use super::runtime_policy_activation;
use super::work_package_governance::{redact_secret_text, redact_text};

/// Governance provenance stamped on every canonical memory write.
#[derive(Clone, Debug, Default)]
pub struct MemoryWriteProvenance {
    pub written_by: Option<String>,
    pub writer_model: Option<String>,
    pub policy_version: Option<String>,
    pub run_id: Option<Uuid>,
}

/// Canonical write request — durable memory inserts should go through this helper.
#[derive(Clone, Debug)]
pub struct MemoryWriteRequest {
    pub company_id: Uuid,
    pub scope: String,
    pub company_agent_id: Option<Uuid>,
    pub title: String,
    pub body: String,
    pub tags: Vec<String>,
    pub source: String,
    pub kind: Option<String>,
    pub context_key: Option<String>,
    pub artifact_type: Option<String>,
    pub summary_l0: Option<String>,
    pub summary_l1: Option<String>,
    pub source_type: Option<String>,
    pub source_uri: Option<String>,
    pub entity_type: Option<String>,
    pub entity_id: Option<String>,
    pub provenance: MemoryWriteProvenance,
    /// When set, INSERT includes `is_latest` (context-repo supersession).
    pub is_latest: Option<bool>,
    /// Multimodal ingest substrate columns (memory_engine path).
    pub ingest: Option<MemoryIngestExtra>,
}

/// Extra columns for artifact ingest (memory_engine).
#[derive(Clone, Debug, Default)]
pub struct MemoryIngestExtra {
    pub document_date: Option<chrono::DateTime<chrono::Utc>>,
    pub event_date: Option<chrono::DateTime<chrono::Utc>>,
    pub valid_from: Option<chrono::DateTime<chrono::Utc>>,
    pub valid_to: Option<chrono::DateTime<chrono::Utc>>,
    pub contains_pii: bool,
    pub redacted_body: Option<String>,
    pub chunk_count: i32,
}

impl MemoryWriteRequest {
    pub fn shared_task_completion(
        company_id: Uuid,
        task_id: Uuid,
        title: impl Into<String>,
        body: impl Into<String>,
        actor: impl Into<String>,
    ) -> Self {
        Self {
            company_id,
            scope: "shared".into(),
            company_agent_id: None,
            title: title.into(),
            body: body.into(),
            tags: vec!["task_completion".into(), format!("task:{task_id}")],
            source: "task_completion".into(),
            kind: Some("general".into()),
            context_key: None,
            artifact_type: None,
            summary_l0: None,
            summary_l1: None,
            source_type: None,
            source_uri: None,
            entity_type: None,
            entity_id: None,
            provenance: MemoryWriteProvenance {
                written_by: Some(actor.into()),
                ..Default::default()
            },
            is_latest: None,
            ingest: None,
        }
    }

    pub fn context_map_promotion(
        company_id: Uuid,
        title: impl Into<String>,
        body: impl Into<String>,
        tags: Vec<String>,
        verifier: impl Into<String>,
    ) -> Self {
        Self {
            company_id,
            scope: "shared".into(),
            company_agent_id: None,
            title: title.into(),
            body: body.into(),
            tags,
            source: "peek_trace".into(),
            kind: Some("broadcast".into()),
            context_key: None,
            artifact_type: Some("context_map".into()),
            summary_l0: None,
            summary_l1: None,
            source_type: None,
            source_uri: None,
            entity_type: None,
            entity_id: None,
            provenance: MemoryWriteProvenance {
                written_by: Some(verifier.into()),
                ..Default::default()
            },
            is_latest: Some(true),
            ingest: None,
        }
    }

    pub fn trace2skill_promotion(
        company_id: Uuid,
        title: impl Into<String>,
        body: impl Into<String>,
        tags: Vec<String>,
        verifier: impl Into<String>,
    ) -> Self {
        Self {
            company_id,
            scope: "shared".into(),
            company_agent_id: None,
            title: title.into(),
            body: body.into(),
            tags,
            source: "trace2skill".into(),
            kind: Some("general".into()),
            context_key: None,
            artifact_type: None,
            summary_l0: None,
            summary_l1: None,
            source_type: None,
            source_uri: None,
            entity_type: None,
            entity_id: None,
            provenance: MemoryWriteProvenance {
                written_by: Some(verifier.into()),
                ..Default::default()
            },
            is_latest: None,
            ingest: None,
        }
    }

    pub fn http_create(
        company_id: Uuid,
        scope: String,
        company_agent_id: Option<Uuid>,
        title: String,
        body: String,
        tags: Vec<String>,
        source: String,
        kind: String,
        context_key: Option<String>,
        artifact_type: String,
        summary_l0: Option<String>,
        summary_l1: Option<String>,
        written_by: Option<String>,
    ) -> Self {
        Self {
            company_id,
            scope,
            company_agent_id,
            title,
            body,
            tags,
            source,
            kind: Some(kind),
            context_key,
            artifact_type: Some(artifact_type),
            summary_l0,
            summary_l1,
            source_type: None,
            source_uri: None,
            entity_type: None,
            entity_id: None,
            provenance: MemoryWriteProvenance {
                written_by,
                ..Default::default()
            },
            is_latest: None,
            ingest: None,
        }
    }

    pub fn store_promotion_roodb(
        company_id: Uuid,
        title: String,
        body: String,
        tags: Vec<String>,
        source_uri: String,
        promoted_by: impl Into<String>,
    ) -> Self {
        Self {
            company_id,
            scope: "shared".into(),
            company_agent_id: None,
            title,
            body,
            tags,
            source: "roodb_promotion".into(),
            kind: Some("general".into()),
            context_key: None,
            artifact_type: Some("playbook".into()),
            summary_l0: None,
            summary_l1: None,
            source_type: Some("api".into()),
            source_uri: Some(source_uri),
            entity_type: None,
            entity_id: None,
            provenance: MemoryWriteProvenance {
                written_by: Some(promoted_by.into()),
                ..Default::default()
            },
            is_latest: None,
            ingest: None,
        }
    }

    pub fn store_promotion_ladybug(
        company_id: Uuid,
        title: String,
        body: String,
        tags: Vec<String>,
        source_label: String,
        source_uri: String,
        summary_l0: Option<String>,
        summary_l1: Option<String>,
        promoted_by: impl Into<String>,
    ) -> Self {
        Self {
            company_id,
            scope: "shared".into(),
            company_agent_id: None,
            title,
            body,
            tags,
            source: source_label,
            kind: Some("general".into()),
            context_key: None,
            artifact_type: None,
            summary_l0,
            summary_l1,
            source_type: Some("file".into()),
            source_uri: Some(source_uri),
            entity_type: None,
            entity_id: None,
            provenance: MemoryWriteProvenance {
                written_by: Some(promoted_by.into()),
                ..Default::default()
            },
            is_latest: None,
            ingest: None,
        }
    }

    pub fn self_improvement_proposal(
        company_id: Uuid,
        proposal_id: Uuid,
        patch_kind: impl Into<String>,
        target_surface: impl Into<String>,
        rationale: impl Into<String>,
        actor: impl Into<String>,
    ) -> Self {
        let patch_kind = patch_kind.into();
        let target_surface = target_surface.into();
        let rationale = rationale.into();
        Self {
            company_id,
            scope: "shared".into(),
            company_agent_id: None,
            title: format!("Self-improvement fix: {patch_kind}"),
            body: format!(
                "Applied proposal `{proposal_id}`.\nTarget surface: `{target_surface}`.\nRationale: {rationale}"
            ),
            tags: vec!["self-improvement".into(), patch_kind.clone()],
            source: "self_improvement".into(),
            kind: Some("general".into()),
            context_key: None,
            artifact_type: Some("runbook".into()),
            summary_l0: None,
            summary_l1: None,
            source_type: Some("api".into()),
            source_uri: None,
            entity_type: Some("proposal".into()),
            entity_id: Some(proposal_id.to_string()),
            provenance: MemoryWriteProvenance {
                written_by: Some(actor.into()),
                ..Default::default()
            },
            is_latest: None,
            ingest: None,
        }
    }

    pub fn bundle_import(
        company_id: Uuid,
        scope: String,
        company_agent_id: Option<Uuid>,
        title: String,
        body: String,
        tags: Vec<String>,
        source: String,
        kind: String,
        summary_l0: Option<String>,
        summary_l1: Option<String>,
    ) -> Self {
        Self {
            company_id,
            scope,
            company_agent_id,
            title,
            body,
            tags,
            source,
            kind: Some(kind),
            context_key: None,
            artifact_type: None,
            summary_l0,
            summary_l1,
            source_type: Some("import".into()),
            source_uri: None,
            entity_type: None,
            entity_id: None,
            provenance: MemoryWriteProvenance {
                written_by: Some("bundle_import".into()),
                ..Default::default()
            },
            is_latest: None,
            ingest: None,
        }
    }

    pub fn context_repo_snapshot(
        company_id: Uuid,
        title: String,
        body: String,
        session_key: &str,
        summary_l0: Option<String>,
        summary_l1: Option<String>,
    ) -> Self {
        Self {
            company_id,
            scope: "shared".into(),
            company_agent_id: None,
            title,
            body,
            tags: vec!["context-repo".into(), format!("session:{session_key}")],
            source: "context_repo:snapshot".into(),
            kind: Some("general".into()),
            context_key: None,
            artifact_type: None,
            summary_l0,
            summary_l1,
            source_type: None,
            source_uri: None,
            entity_type: None,
            entity_id: None,
            provenance: MemoryWriteProvenance {
                written_by: Some("context_repo".into()),
                ..Default::default()
            },
            is_latest: Some(true),
            ingest: None,
        }
    }

    pub fn dream_episodic(
        company_id: Uuid,
        title: String,
        body: String,
        tags: Vec<String>,
        written_by: &str,
    ) -> Self {
        Self {
            company_id,
            scope: "shared".into(),
            company_agent_id: None,
            title,
            body,
            tags,
            source: "dream_engine".into(),
            kind: Some("general".into()),
            context_key: Some(format!("dream:{}", chrono::Utc::now().format("%Y%m%d"))),
            artifact_type: Some("dream".into()),
            summary_l0: None,
            summary_l1: None,
            source_type: Some("system".into()),
            source_uri: None,
            entity_type: None,
            entity_id: None,
            provenance: MemoryWriteProvenance {
                written_by: Some(written_by.into()),
                ..Default::default()
            },
            is_latest: None,
            ingest: None,
        }
    }
}

#[derive(Clone, Debug)]
struct WorkerMemoryEntry {
    title: String,
    body: String,
    source: String,
    written_by: Option<String>,
    policy_version: Option<String>,
}

pub fn memory_body_byte_budget() -> usize {
    std::env::var("HSM_COMPANY_MEMORY_WRITE_MAX_BYTES")
        .ok()
        .and_then(|s| s.parse().ok())
        .filter(|n| *n > 0)
        .unwrap_or(8192)
}

pub fn worker_context_memory_byte_budget() -> usize {
    std::env::var("HSM_COMPANY_MEMORY_LLM_CONTEXT_MAX_BYTES")
        .ok()
        .and_then(|s| s.parse().ok())
        .filter(|n| *n > 0)
        .unwrap_or(3072)
}

pub fn truncate_to_byte_budget(body: &str, max_bytes: usize) -> String {
    if body.len() <= max_bytes {
        return body.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !body.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &body[..end])
}

pub fn task_memory_auto_promote_enabled() -> bool {
    env_flags::task_memory_auto_promote_enabled()
}

async fn active_policy_version_label(pool: &PgPool, company_id: Uuid) -> Option<String> {
    runtime_policy_activation::active_runtime_policy(pool, company_id)
        .await
        .ok()
        .flatten()
        .map(|p| p.version)
}

/// Transaction-scoped active policy version lookup, so a memory written inside
/// an open transaction gets the same provenance stamp as one written on the
/// pool. Without this, `write_memory_tx` callers (e.g. the HTTP memory create
/// path) persist a NULL `policy_version` and lose the link to the policy in
/// force at write time.
async fn active_policy_version_label_tx<'e, E>(
    executor: E,
    company_id: Uuid,
) -> Result<Option<String>, sqlx::Error>
where
    E: Executor<'e, Database = Postgres>,
{
    sqlx::query_scalar::<_, String>(
        r#"SELECT version FROM runtime_policy_versions
           WHERE company_id = $1 AND is_active = true
           ORDER BY activated_at DESC
           LIMIT 1"#,
    )
    .bind(company_id)
    .fetch_optional(executor)
    .await
}

async fn insert_memory<'e, E>(
    executor: E,
    req: &mut MemoryWriteRequest,
) -> Result<Uuid, sqlx::Error>
where
    E: Executor<'e, Database = Postgres>,
{
    minimize_memory_request(req);
    req.body = truncate_to_byte_budget(req.body.trim(), memory_body_byte_budget());
    let kind = req.kind.clone().unwrap_or_else(|| "general".to_string());
    let (s0, s1) = match (
        req.summary_l0
            .as_ref()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty()),
        req.summary_l1
            .as_ref()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty()),
    ) {
        (Some(a), Some(b)) => (Some(a.to_string()), Some(b.to_string())),
        _ => derive_summary_l0_l1(&req.title, &req.body),
    };
    let context_key = req
        .context_key
        .clone()
        .or_else(|| context_key_from_tags(&req.tags));
    let artifact_type = normalize_artifact_type(
        req.artifact_type
            .as_deref()
            .or(artifact_type_from_tags(&req.tags).as_deref()),
    )
    .unwrap_or_else(|_| "general".to_string());

    if let Some(ref ingest) = req.ingest {
        return sqlx::query_scalar(
            r#"INSERT INTO company_memory_entries (
                   company_id, scope, company_agent_id, title, body, tags, source, summary_l0, summary_l1, kind,
                   source_type, source_uri, document_date, event_date, valid_from, valid_to,
                   entity_type, entity_id, contains_pii, redacted_body, source_artifact_count, chunk_count,
                   context_key, artifact_type,
                   written_by, writer_model, policy_version, run_id)
               VALUES (
                   $1, $2, $3, $4, $5, $6, $7, $8, $9, $10,
                   $11, $12, $13, $14, $15, $16,
                   $17, $18, $19, $20, 1, $21,
                   $22, $23,
                   $24, $25, $26, $27)
               RETURNING id"#,
        )
        .bind(req.company_id)
        .bind(&req.scope)
        .bind(req.company_agent_id)
        .bind(&req.title)
        .bind(&req.body)
        .bind(&req.tags)
        .bind(&req.source)
        .bind(s0)
        .bind(s1)
        .bind(&kind)
        .bind(req.source_type.as_deref())
        .bind(req.source_uri.as_deref())
        .bind(ingest.document_date)
        .bind(ingest.event_date)
        .bind(ingest.valid_from)
        .bind(ingest.valid_to)
        .bind(req.entity_type.as_deref())
        .bind(req.entity_id.as_deref())
        .bind(ingest.contains_pii)
        .bind(ingest.redacted_body.as_deref())
        .bind(ingest.chunk_count)
        .bind(context_key.as_deref())
        .bind(&artifact_type)
        .bind(req.provenance.written_by.as_deref())
        .bind(req.provenance.writer_model.as_deref())
        .bind(req.provenance.policy_version.as_deref())
        .bind(req.provenance.run_id)
        .fetch_one(executor)
        .await;
    }

    if req.is_latest == Some(true) {
        return sqlx::query_scalar(
            r#"INSERT INTO company_memory_entries
               (company_id, scope, company_agent_id, title, body, tags, source, summary_l0, summary_l1,
                kind, context_key, artifact_type, source_type, source_uri, entity_type, entity_id,
                written_by, writer_model, policy_version, run_id, is_latest)
               VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18, $19, $20, true)
               RETURNING id"#,
        )
        .bind(req.company_id)
        .bind(&req.scope)
        .bind(req.company_agent_id)
        .bind(&req.title)
        .bind(&req.body)
        .bind(&req.tags)
        .bind(&req.source)
        .bind(s0)
        .bind(s1)
        .bind(&kind)
        .bind(context_key.as_deref())
        .bind(&artifact_type)
        .bind(req.source_type.as_deref())
        .bind(req.source_uri.as_deref())
        .bind(req.entity_type.as_deref())
        .bind(req.entity_id.as_deref())
        .bind(req.provenance.written_by.as_deref())
        .bind(req.provenance.writer_model.as_deref())
        .bind(req.provenance.policy_version.as_deref())
        .bind(req.provenance.run_id)
        .fetch_one(executor)
        .await;
    }

    sqlx::query_scalar(
        r#"INSERT INTO company_memory_entries
           (company_id, scope, company_agent_id, title, body, tags, source, summary_l0, summary_l1,
            kind, context_key, artifact_type, source_type, source_uri, entity_type, entity_id,
            written_by, writer_model, policy_version, run_id)
           VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18, $19, $20)
           RETURNING id"#,
    )
    .bind(req.company_id)
    .bind(&req.scope)
    .bind(req.company_agent_id)
    .bind(&req.title)
    .bind(&req.body)
    .bind(&req.tags)
    .bind(&req.source)
    .bind(s0)
    .bind(s1)
    .bind(&kind)
    .bind(context_key.as_deref())
    .bind(&artifact_type)
    .bind(req.source_type.as_deref())
    .bind(req.source_uri.as_deref())
    .bind(req.entity_type.as_deref())
    .bind(req.entity_id.as_deref())
    .bind(req.provenance.written_by.as_deref())
    .bind(req.provenance.writer_model.as_deref())
    .bind(req.provenance.policy_version.as_deref())
    .bind(req.provenance.run_id)
    .fetch_one(executor)
    .await
}

/// Apply secret minimization at the one persistence sink shared by HTTP,
/// workers, imports, context snapshots, and promotion paths. Company memory is
/// not a credential vault and currently has no typed protected-vault artifact;
/// any future exception must be explicit in the request type rather than
/// inferred from caller-controlled tags or source strings.
fn minimize_memory_request(req: &mut MemoryWriteRequest) {
    req.title = redact_secret_text(&req.title);
    req.body = redact_secret_text(&req.body);
    req.tags = req
        .tags
        .iter()
        .map(|value| redact_secret_text(value))
        .collect();
    req.source = redact_text(&req.source);
    req.kind = req.kind.as_deref().map(redact_text);
    req.context_key = req.context_key.as_deref().map(redact_text);
    req.artifact_type = req.artifact_type.as_deref().map(redact_text);
    req.summary_l0 = req.summary_l0.as_deref().map(redact_secret_text);
    req.summary_l1 = req.summary_l1.as_deref().map(redact_secret_text);
    req.source_type = req.source_type.as_deref().map(redact_text);
    req.source_uri = req.source_uri.as_deref().map(redact_text);
    req.entity_type = req.entity_type.as_deref().map(redact_text);
    req.entity_id = req.entity_id.as_deref().map(redact_text);
    req.provenance.written_by = req.provenance.written_by.as_deref().map(redact_text);
    req.provenance.writer_model = req.provenance.writer_model.as_deref().map(redact_text);
    req.provenance.policy_version = req.provenance.policy_version.as_deref().map(redact_text);
    if let Some(ingest) = req.ingest.as_mut() {
        ingest.redacted_body = ingest.redacted_body.as_deref().map(redact_secret_text);
    }
}

/// Insert with provenance; triggers async embedding refresh.
pub async fn write_memory(pool: &PgPool, mut req: MemoryWriteRequest) -> Result<Uuid, sqlx::Error> {
    if req.provenance.policy_version.is_none() {
        req.provenance.policy_version = active_policy_version_label(pool, req.company_id).await;
    }
    let id = insert_memory(pool, &mut req).await?;
    // `insert_memory` applies the central minimization pass in place. Embed the
    // sanitized values, never the pre-minimization caller payload.
    let title = req.title.clone();
    let body = req.body.clone();
    spawn_memory_embed(pool, id, title, body);
    Ok(id)
}

/// Fire-and-forget embedding refresh after a transactional memory insert.
pub fn spawn_memory_embed(pool: &PgPool, id: Uuid, title: String, body: String) {
    let pool = pool.clone();
    tokio::spawn(async move {
        hybrid::embed_row_after_write(pool, id, title, body).await;
    });
}

/// Insert inside an open transaction (call `spawn_memory_embed` after commit).
pub async fn write_memory_tx(
    tx: &mut Transaction<'_, Postgres>,
    req: &mut MemoryWriteRequest,
) -> Result<Uuid, sqlx::Error> {
    if req.provenance.policy_version.is_none() {
        req.provenance.policy_version =
            active_policy_version_label_tx(&mut **tx, req.company_id).await?;
    }
    insert_memory(&mut **tx, req).await
}

async fn fetch_worker_memory_entries(
    pool: &PgPool,
    company_id: Uuid,
    actor: &str,
) -> Vec<WorkerMemoryEntry> {
    if actor.trim().is_empty() {
        return Vec::new();
    }

    let agent_uuid: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM company_agents WHERE company_id = $1 AND name = $2 LIMIT 1",
    )
    .bind(company_id)
    .bind(actor)
    .fetch_optional(pool)
    .await
    .unwrap_or(None);

    #[derive(sqlx::FromRow)]
    struct MemRow {
        title: String,
        body: String,
        source: String,
        written_by: Option<String>,
        policy_version: Option<String>,
    }

    let rows: Vec<MemRow> = if let Some(aid) = agent_uuid {
        sqlx::query_as::<_, MemRow>(
            "SELECT title, LEFT(body, 400) as body, source, written_by, policy_version
             FROM company_memory_entries
             WHERE company_id = $1 AND (company_agent_id = $2 OR scope = 'shared')
             ORDER BY updated_at DESC LIMIT 12",
        )
        .bind(company_id)
        .bind(aid)
        .fetch_all(pool)
        .await
        .unwrap_or_default()
    } else {
        sqlx::query_as::<_, MemRow>(
            "SELECT title, LEFT(body, 400) as body, source, written_by, policy_version
             FROM company_memory_entries
             WHERE company_id = $1 AND scope = 'shared'
             ORDER BY updated_at DESC LIMIT 8",
        )
        .bind(company_id)
        .fetch_all(pool)
        .await
        .unwrap_or_default()
    };

    rows.into_iter()
        .map(|m| WorkerMemoryEntry {
            title: m.title,
            body: m.body.trim().to_string(),
            source: m.source,
            written_by: m.written_by,
            policy_version: m.policy_version,
        })
        .collect()
}

/// Append provenance-aware memory section to worker context prefix.
pub async fn append_worker_memory_section(
    out: &mut String,
    pool: &PgPool,
    company_id: Uuid,
    actor: &str,
) {
    let entries = fetch_worker_memory_entries(pool, company_id, actor).await;
    if entries.is_empty() {
        return;
    }
    out.push_str("## Agent memory\n\n");
    let formatted: Vec<_> = entries
        .iter()
        .map(|m| {
            (
                m.title.clone(),
                m.body.clone(),
                m.source.clone(),
                m.written_by.clone(),
                m.policy_version.clone(),
            )
        })
        .collect();
    out.push_str(&format_memory_block(
        &formatted,
        worker_context_memory_byte_budget(),
    ));
}

pub fn format_memory_block(
    entries: &[(String, String, String, Option<String>, Option<String>)],
    max_bytes: usize,
) -> String {
    let mut out = String::new();
    let mut used = 0usize;
    for (title, body, source, written_by, policy_version) in entries {
        let prov = match (written_by.as_deref(), policy_version.as_deref()) {
            (Some(w), Some(p)) => format!(" · source=`{source}` · by `{w}` · policy `{p}`"),
            (Some(w), None) => format!(" · source=`{source}` · by `{w}`"),
            (None, Some(p)) => format!(" · source=`{source}` · policy `{p}`"),
            _ => format!(" · source=`{source}`"),
        };
        let block = format!("### {title}{prov}\n{body}\n\n");
        if used + block.len() > max_bytes {
            break;
        }
        used += block.len();
        out.push_str(&block);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncates_on_char_boundary() {
        let s = "hello 🌍 world";
        let out = truncate_to_byte_budget(s, 8);
        assert!(out.ends_with('…'));
        assert!(out.len() <= 12);
    }

    #[test]
    fn central_memory_sink_redacts_every_ordinary_write_request() {
        let secret = "sk_live_memory_sink_secret_123456789";
        let mut request = MemoryWriteRequest::shared_task_completion(
            Uuid::new_v4(),
            Uuid::new_v4(),
            format!("Title {secret}"),
            format!("Body {secret}"),
            secret.to_string(),
        );
        request.tags.push(secret.to_string());
        request.summary_l0 = Some(format!("summary {secret}"));
        request.context_key = Some(secret.to_string());

        minimize_memory_request(&mut request);

        assert!(!format!("{request:?}").contains(secret));
        assert!(request.title.contains("Title"));
        assert!(request.body.contains("Body"));
    }
}
