//! Read-only Markdown projections of canonical Company OS task context.
//!
//! This module deliberately has one direction: Postgres rows are read into a
//! bounded review artifact. There is no parser, importer, filesystem writer,
//! Git invocation, or mutation path here. An operator may save the returned
//! Markdown in a repository and review its diff, but the file never becomes a
//! source of runtime authority.

use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::{types::Json as SqlxJson, Postgres, Transaction};
use uuid::Uuid;

use super::work_package_governance::{redact_secret_text, redact_value};

pub const CONTEXT_PROJECTION_SCHEMA: &str = "hsm.company_os.read_only_context_projection.v1";

const MAX_COMPANY_CONTEXT_BYTES: usize = 16 * 1024;
const MAX_TASK_SPECIFICATION_BYTES: usize = 12 * 1024;
const MAX_TASK_JSON_BYTES: usize = 8 * 1024;
const MAX_MEMORY_SUMMARY_BYTES: usize = 2 * 1024;
const MAX_MEMORY_ENTRIES: i64 = 12;
const MAX_ACTIVE_TASKS: i64 = 16;

#[derive(sqlx::FromRow)]
struct CompanySourceRow {
    display_name: String,
    context_markdown: Option<String>,
    updated_at: String,
}

#[derive(sqlx::FromRow)]
struct TaskSourceRow {
    id: Uuid,
    title: String,
    specification: Option<String>,
    state: String,
    priority: i32,
    requires_human: bool,
    capability_refs: SqlxJson<Value>,
    context_notes: SqlxJson<Value>,
    updated_at: String,
}

#[derive(sqlx::FromRow)]
struct MemorySourceRow {
    id: Uuid,
    title: String,
    summary_l0: Option<String>,
    summary_l1: Option<String>,
    body: String,
    source: String,
    kind: String,
    updated_at: String,
}

#[derive(sqlx::FromRow)]
struct ActiveTaskSourceRow {
    id: Uuid,
    display_number: i32,
    title: String,
    state: String,
    priority: i32,
    requires_human: bool,
    updated_at: String,
}

#[derive(sqlx::FromRow)]
struct ContextManifestSourceRow {
    id: Uuid,
    rendered_digest: String,
    created_at: String,
}

/// A rendered artifact plus the digest of the canonical snapshot it represents.
///
/// The digest is intentionally over the complete source snapshot, before
/// presentation redaction and byte caps. It identifies which canonical rows
/// were reviewed without making the exported Markdown writable input.
pub(crate) struct RenderedContextProjection {
    pub markdown: String,
    pub source_snapshot_digest: String,
}

struct ContextProjectionSnapshot {
    company_id: Uuid,
    task: TaskSourceRow,
    company: CompanySourceRow,
    memories: Vec<MemorySourceRow>,
    active_tasks: Vec<ActiveTaskSourceRow>,
    latest_manifest: Option<ContextManifestSourceRow>,
}

/// Render a task-scoped, Git-friendly review artifact from one read-only
/// tenant transaction. `None` means that `task_id` is absent from `company_id`.
///
/// This is the module's only external seam. It accepts no Markdown input and
/// returns no mutation capability, so a checked-in copy can never back-sync
/// task, memory, or governance state.
pub(crate) async fn render_task_context_projection_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    task_id: Uuid,
) -> Result<Option<RenderedContextProjection>, sqlx::Error> {
    let task = sqlx::query_as::<_, TaskSourceRow>(
        r#"SELECT id, title, specification, state, priority, requires_human,
                  capability_refs, context_notes, updated_at::text
           FROM tasks
           WHERE id = $1 AND company_id = $2"#,
    )
    .bind(task_id)
    .bind(company_id)
    .fetch_optional(&mut **tx)
    .await?;
    let Some(task) = task else {
        return Ok(None);
    };

    let company = sqlx::query_as::<_, CompanySourceRow>(
        r#"SELECT display_name, context_markdown, updated_at::text
           FROM companies WHERE id = $1"#,
    )
    .bind(company_id)
    .fetch_one(&mut **tx)
    .await?;
    let memories = sqlx::query_as::<_, MemorySourceRow>(
        r#"SELECT id, title, summary_l0, summary_l1, body, source, kind,
                  updated_at::text
           FROM company_memory_entries
           WHERE company_id = $1 AND scope = 'shared' AND is_latest = true
           ORDER BY CASE WHEN kind = 'broadcast' THEN 0 ELSE 1 END,
                    updated_at DESC, id ASC
           LIMIT $2"#,
    )
    .bind(company_id)
    .bind(MAX_MEMORY_ENTRIES)
    .fetch_all(&mut **tx)
    .await?;
    let active_tasks = sqlx::query_as::<_, ActiveTaskSourceRow>(
        r#"SELECT id, display_number, title, state, priority, requires_human,
                  updated_at::text
           FROM tasks
           WHERE company_id = $1
             AND state NOT IN ('done', 'closed', 'cancelled')
           ORDER BY requires_human DESC, priority DESC, updated_at DESC, id ASC
           LIMIT $2"#,
    )
    .bind(company_id)
    .bind(MAX_ACTIVE_TASKS)
    .fetch_all(&mut **tx)
    .await?;
    let latest_manifest = sqlx::query_as::<_, ContextManifestSourceRow>(
        r#"SELECT id, rendered_digest, created_at::text
           FROM company_context_manifests
           WHERE company_id = $1 AND task_id = $2
             AND scope = 'company_llm_context'
           ORDER BY created_at DESC, id DESC
           LIMIT 1"#,
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_optional(&mut **tx)
    .await?;

    let snapshot = ContextProjectionSnapshot {
        company_id,
        task,
        company,
        memories,
        active_tasks,
        latest_manifest,
    };
    let source_snapshot_digest = snapshot.source_snapshot_digest();
    let markdown = snapshot.render_markdown(&source_snapshot_digest);
    Ok(Some(RenderedContextProjection {
        markdown,
        source_snapshot_digest,
    }))
}

impl ContextProjectionSnapshot {
    fn source_snapshot_digest(&self) -> String {
        let snapshot = json!({
            "schema": CONTEXT_PROJECTION_SCHEMA,
            "company_id": self.company_id,
            "company": {
                "display_name": &self.company.display_name,
                "context_markdown": &self.company.context_markdown,
                "updated_at": &self.company.updated_at,
            },
            "task": {
                "id": self.task.id,
                "title": &self.task.title,
                "specification": &self.task.specification,
                "state": &self.task.state,
                "priority": self.task.priority,
                "requires_human": self.task.requires_human,
                "capability_refs": &self.task.capability_refs.0,
                "context_notes": &self.task.context_notes.0,
                "updated_at": &self.task.updated_at,
            },
            "shared_memory": self.memories.iter().map(|memory| json!({
                "id": memory.id,
                "title": &memory.title,
                "summary_l0": &memory.summary_l0,
                "summary_l1": &memory.summary_l1,
                "body": &memory.body,
                "source": &memory.source,
                "kind": &memory.kind,
                "updated_at": &memory.updated_at,
            })).collect::<Vec<_>>(),
            "active_tasks": self.active_tasks.iter().map(|task| json!({
                "id": task.id,
                "display_number": task.display_number,
                "title": &task.title,
                "state": &task.state,
                "priority": task.priority,
                "requires_human": task.requires_human,
                "updated_at": &task.updated_at,
            })).collect::<Vec<_>>(),
            "latest_company_llm_context_manifest": self.latest_manifest.as_ref().map(|manifest| json!({
                "id": manifest.id,
                "rendered_digest": &manifest.rendered_digest,
                "created_at": &manifest.created_at,
            })),
        });
        let serialized = serde_json::to_vec(&snapshot)
            .expect("context projection source snapshot is always serializable");
        format!("sha256:{:x}", Sha256::digest(serialized))
    }

    fn render_markdown(&self, source_snapshot_digest: &str) -> String {
        let mut markdown = format!(
            "<!--\nschema: {CONTEXT_PROJECTION_SCHEMA}\nsource_of_truth: postgres\ndirection: outbound_only\ngit_role: operator_review_only\nimport: unsupported\n-->\n\n# Context projection — {}\n\n",
            inline_text(&self.task.title),
        );
        markdown.push_str(
            "> **Authority boundary:** This is a generated, read-only review projection of canonical Company OS rows. Editing it, committing it to Git, or syncing it elsewhere never updates Company OS. The runtime does not read, import, commit, or push this file.\n\n",
        );
        markdown.push_str("## Projection metadata\n\n");
        markdown.push_str(&format!(
            "- Company: `{}` ({})\n",
            self.company_id,
            inline_text(&self.company.display_name)
        ));
        markdown.push_str(&format!("- Task: `{}`\n", self.task.id));
        markdown.push_str(&format!(
            "- Source snapshot digest: `{source_snapshot_digest}`\n"
        ));
        markdown.push_str(&format!("- Task updated at: `{}`\n", self.task.updated_at));
        markdown.push_str(&format!(
            "- Company context updated at: `{}`\n\n",
            self.company.updated_at
        ));

        markdown.push_str("## Approved company context\n\n");
        markdown.push_str(&quoted_text(
            self.company.context_markdown.as_deref().unwrap_or(""),
            MAX_COMPANY_CONTEXT_BYTES,
        ));

        markdown.push_str("## Task snapshot\n\n");
        markdown.push_str(&format!("- State: `{}`\n", inline_text(&self.task.state)));
        markdown.push_str(&format!("- Priority: `{}`\n", self.task.priority));
        markdown.push_str(&format!(
            "- Requires human: `{}`\n\n",
            self.task.requires_human
        ));
        markdown.push_str("### Specification\n\n");
        markdown.push_str(&quoted_text(
            self.task.specification.as_deref().unwrap_or(""),
            MAX_TASK_SPECIFICATION_BYTES,
        ));
        markdown.push_str("### Capability references\n\n");
        markdown.push_str(&quoted_json(
            &self.task.capability_refs.0,
            MAX_TASK_JSON_BYTES,
        ));
        markdown.push_str("### Task-local notes\n\n");
        markdown.push_str(&quoted_json(
            &self.task.context_notes.0,
            MAX_TASK_JSON_BYTES,
        ));

        markdown.push_str("## Shared memory review index\n\n");
        if self.memories.is_empty() {
            markdown.push_str("_No current shared memory rows were selected._\n\n");
        } else {
            for memory in &self.memories {
                markdown.push_str(&format!("### {}\n\n", inline_text(&memory.title)));
                markdown.push_str(&format!(
                    "- Memory ID: `{}`\n- Kind: `{}`\n- Source: `{}`\n- Updated at: `{}`\n\n",
                    memory.id,
                    inline_text(&memory.kind),
                    inline_text(&memory.source),
                    memory.updated_at,
                ));
                let summary = memory
                    .summary_l1
                    .as_deref()
                    .filter(|summary| !summary.trim().is_empty())
                    .or_else(|| {
                        memory
                            .summary_l0
                            .as_deref()
                            .filter(|summary| !summary.trim().is_empty())
                    })
                    .unwrap_or("No curated summary is available. Read the canonical memory row by ID; this projection intentionally does not export its full body.");
                markdown.push_str(&quoted_text(summary, MAX_MEMORY_SUMMARY_BYTES));
            }
        }

        markdown.push_str("## Current work board\n\n");
        if self.active_tasks.is_empty() {
            markdown.push_str("_No non-terminal tasks are present._\n\n");
        } else {
            for task in &self.active_tasks {
                markdown.push_str(&format!(
                    "- `#{}` `{}` — {} (priority `{}`, requires human `{}`, updated `{}`)\n",
                    task.display_number,
                    task.id,
                    inline_text(&task.title),
                    task.priority,
                    task.requires_human,
                    task.updated_at,
                ));
            }
            markdown.push('\n');
        }

        markdown.push_str("## Latest model-context receipt\n\n");
        match &self.latest_manifest {
            Some(manifest) => markdown.push_str(&format!(
                "- Receipt: `{}`\n- Rendered prompt digest: `{}`\n- Recorded at: `{}`\n\nThis receipt describes a prior model-context assembly. It does not grant this Markdown projection any runtime authority.\n\n",
                manifest.id, manifest.rendered_digest, manifest.created_at,
            )),
            None => markdown.push_str(
                "_No Company OS model-context receipt is recorded for this task yet._\n\n",
            ),
        }

        markdown.push_str("## Recap boundary\n\n");
        markdown.push_str(
            "This projection does not synthesize or accept a mutable compaction recap. Any future recap must remain a source-linked, governed Company OS artifact; a Markdown or Git edit cannot alter task, memory, policy, or action authority.\n",
        );
        markdown
    }
}

fn inline_text(value: &str) -> String {
    redact_secret_text(value)
        .replace('\n', " ")
        .replace('\r', " ")
        .replace('`', "'")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn quoted_json(value: &Value, max_bytes: usize) -> String {
    let redacted = redact_value(value);
    let rendered = serde_json::to_string_pretty(&redacted)
        .unwrap_or_else(|_| "{\"error\":\"context projection JSON could not render\"}".to_string());
    quoted_text(&rendered, max_bytes)
}

fn quoted_text(value: &str, max_bytes: usize) -> String {
    // Redact before applying the export budget.  A credential that crosses the
    // byte boundary must not be shortened into a prefix the redactor no longer
    // recognizes and then emitted to the review repository.
    let redacted = redact_secret_text(value);
    let (bounded, truncated) = truncate_utf8(&redacted, max_bytes);
    if bounded.trim().is_empty() {
        return "_None._\n\n".to_string();
    }

    let escaped = bounded
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    let mut quoted = String::new();
    for line in escaped.lines() {
        quoted.push_str("> ");
        quoted.push_str(line);
        quoted.push('\n');
    }
    if truncated {
        quoted.push_str(">\n> _Truncated to this projection's byte budget._\n");
    }
    quoted.push('\n');
    quoted
}

fn truncate_utf8(value: &str, max_bytes: usize) -> (&str, bool) {
    if value.len() <= max_bytes {
        return (value, false);
    }
    let mut end = max_bytes;
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    (&value[..end], true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::PgPool;

    #[test]
    fn redacts_a_secret_before_a_projection_byte_cap_can_split_it() {
        let secret = "sk_live_aB3dE9fG2hJ8kL4mN7pQ1rS5tU0vW6xY";
        let source = format!("{} {secret}", "x".repeat(32));

        let rendered = quoted_text(&source, 40);

        assert!(rendered.contains("[redacted]"));
        assert!(!rendered.contains(secret));
        assert!(
            !rendered.contains("sk_live_a"),
            "a cap must not expose a credential prefix"
        );
    }

    async fn company(pool: &PgPool, slug: &str) -> Uuid {
        sqlx::query_scalar(
            "INSERT INTO companies(slug, display_name, context_markdown) \
             VALUES($1, 'Projection Co', 'Company context') RETURNING id",
        )
        .bind(slug)
        .fetch_one(pool)
        .await
        .expect("seed company")
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn projection_reads_canonical_rows_without_creating_a_second_authority(pool: PgPool) {
        let company_id = company(&pool, "context-projection-read-only").await;
        let task_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO tasks(
                   company_id, title, specification, state, priority, display_number,
                   capability_refs, context_notes
               ) VALUES(
                   $1, 'Review the source of truth', 'Use canonical records.',
                   'in_progress', 7, 1,
                   '[{"kind":"sop","ref":"memory-arbitration"}]'::jsonb,
                   '[{"actor":"operator","text":"Do not import Git edits."}]'::jsonb
               ) RETURNING id"#,
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("seed task");
        sqlx::query(
            r#"INSERT INTO company_memory_entries(
                   company_id, scope, title, body, summary_l1, source
               ) VALUES(
                   $1, 'shared', 'Authority rule', 'full body must stay out of the projection',
                   'Postgres wins; sk_live_aB3dE9fG2hJ8kL4mN7pQ1rS5tU0vW6xY is redacted.',
                   'test'
               )"#,
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("seed shared memory");

        let before: (String, i64, i64) = sqlx::query_as(
            r#"SELECT
                   (SELECT state FROM tasks WHERE id = $1),
                   (SELECT count(*) FROM company_memory_entries WHERE company_id = $2),
                   (SELECT count(*) FROM governance_events WHERE company_id = $2)"#,
        )
        .bind(task_id)
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("capture canonical state before projection");

        let mut tx =
            company_os_core::database::begin_read_only_tenant_transaction(&pool, company_id)
                .await
                .expect("begin projection read transaction");
        let projection = render_task_context_projection_tx(&mut tx, company_id, task_id)
            .await
            .expect("render projection")
            .expect("task belongs to company");
        tx.commit().await.expect("commit read-only projection");

        assert!(projection.markdown.contains("source_of_truth: postgres"));
        assert!(projection
            .markdown
            .contains("git_role: operator_review_only"));
        assert!(projection.markdown.contains("Authority rule"));
        assert!(projection.markdown.contains("[redacted]"));
        assert!(!projection
            .markdown
            .contains("sk_live_aB3dE9fG2hJ8kL4mN7pQ1rS5tU0vW6xY"));
        assert!(projection
            .markdown
            .contains(&projection.source_snapshot_digest));
        assert!(!projection
            .markdown
            .contains("full body must stay out of the projection"));

        let after: (String, i64, i64) = sqlx::query_as(
            r#"SELECT
                   (SELECT state FROM tasks WHERE id = $1),
                   (SELECT count(*) FROM company_memory_entries WHERE company_id = $2),
                   (SELECT count(*) FROM governance_events WHERE company_id = $2)"#,
        )
        .bind(task_id)
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("capture canonical state after projection");
        assert_eq!(
            after, before,
            "rendering a projection must not mutate canonical rows"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn projection_never_crosses_the_company_tenant(pool: PgPool) {
        let owner = company(&pool, "context-projection-owner").await;
        let other = company(&pool, "context-projection-other").await;
        let task_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id, title, display_number) \
             VALUES($1, 'Tenant task', 1) RETURNING id",
        )
        .bind(owner)
        .fetch_one(&pool)
        .await
        .expect("seed owner task");

        let mut tx = company_os_core::database::begin_read_only_tenant_transaction(&pool, other)
            .await
            .expect("begin other tenant read transaction");
        let projection = render_task_context_projection_tx(&mut tx, other, task_id)
            .await
            .expect("query other tenant");
        tx.commit()
            .await
            .expect("commit other tenant read transaction");

        assert!(
            projection.is_none(),
            "a projection must not cross tenant scope"
        );
    }
}
