//! Erasure of the bytes a deleted company leaves outside Postgres (review R2).
//!
//! `DELETE FROM companies` cascades every tenant row, including the
//! `company_blob_artifacts` pointers that name the company's object-store keys,
//! so without this module those objects and the server-managed directories
//! would be orphaned. The deletion transaction calls
//! [`enqueue_company_erasure_tx`] before the cascade: it records one
//! `company_erasure_outbox` row per indexed object and per managed directory
//! that belongs to the company. The outbox has no FK to `companies`, so the rows
//! survive the cascade; nothing is erased before the deletion commits, so a
//! rolled-back delete never loses bytes. [`drain_erasure_outbox`] runs right
//! after the commit and again on every retention-collector tick until each row
//! is erased.
//!
//! Managed directories (server-chosen roots, company id in the entry name):
//! * `<appliance_home>/workspaces/agent-chat-<company_id>-*` (AgentChat threads)
//! * `<appliance_home>/workspaces/worker-<company_id simple>-*` (native workers)
//! * `<trace export root>/<company_id>` (trace-router exports)
//!
//! Deliberately retained, and reported as such: `companies.hsmii_home`
//! (operator-chosen, possibly shared between companies or a source checkout),
//! the VCS broker vault (owned by the broker user), and objects that were never
//! indexed in `company_blob_artifacts`.
//!
//! Path confinement: a row stores a root *kind* and one entry name, never a
//! path. The drain resolves the root from server configuration, re-checks that
//! the entry still names this row's company, refuses symlinks, and removes the
//! directory only when its canonical parent is the canonical root. Object keys
//! must carry the row's `company/<company_id>/` key segment.

use std::future::Future;
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::{json, Value};
use sqlx::{PgPool, Postgres, Row, Transaction};
use uuid::Uuid;

pub(crate) const ROOT_APPLIANCE_WORKSPACES: &str = "appliance_workspaces";
pub(crate) const ROOT_TRACE_EXPORTS: &str = "trace_exports";
const ROOT_MODEL_TENANTS: &str = "model_release_tenants";
const DRAIN_BATCH: i64 = 500;

/// One server-managed directory root, resolved from configuration.
#[derive(Clone, Debug)]
pub(crate) struct ManagedRoot {
    pub(crate) kind: &'static str,
    pub(crate) path: PathBuf,
}

/// The managed roots this process writes company data under.
pub(crate) fn configured_managed_roots() -> Vec<ManagedRoot> {
    let mut roots = vec![
        ManagedRoot {
            kind: ROOT_APPLIANCE_WORKSPACES,
            path: crate::harness::appliance_home().join("workspaces"),
        },
        ManagedRoot {
            kind: ROOT_TRACE_EXPORTS,
            path: super::trace_router::export_root(),
        },
    ];
    if let Some(path) = std::env::var_os("HSM_COMPANY_MODEL_RELEASE_ROOT")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
    {
        roots.push(ManagedRoot {
            kind: ROOT_MODEL_TENANTS,
            path: path.join("tenants"),
        });
    }
    roots
}

/// True when `entry` under a root of `kind` holds data of `company_id` only.
pub(crate) fn entry_belongs_to_company(kind: &str, entry: &str, company_id: Uuid) -> bool {
    if entry.is_empty()
        || entry.len() > 160
        || !entry
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return false;
    }
    match kind {
        ROOT_APPLIANCE_WORKSPACES => {
            entry.starts_with(&format!("agent-chat-{company_id}-"))
                || entry.starts_with(&format!("worker-{}-", company_id.simple()))
        }
        ROOT_TRACE_EXPORTS | ROOT_MODEL_TENANTS => entry == company_id.to_string(),
        _ => false,
    }
}

fn object_key_belongs_to_company(key: &str, company_id: Uuid) -> bool {
    let segment = format!("company/{company_id}/");
    key.starts_with(&segment) || key.contains(&format!("/{segment}"))
}

/// What a deletion queued, and what it deliberately leaves in place.
#[derive(Clone, Debug, Default, Serialize)]
pub(crate) struct ErasurePlan {
    pub(crate) queued_objects: i64,
    pub(crate) queued_directories: i64,
}

pub(crate) fn retained_locations() -> Value {
    json!([
        {
            "location": "companies.hsmii_home",
            "reason": "operator-chosen directory that may be shared or a source checkout; remove it by hand if it held only this company",
        },
        {
            "location": "vcs_broker_vault",
            "reason": "owned by the VCS broker user; the broker reconciles orphaned repositories",
        },
        {
            "location": "unindexed_object_store_keys",
            "reason": "only objects indexed in company_blob_artifacts are known to the server",
        },
    ])
}

/// Record every erasure target of `company_id` in the deletion transaction,
/// before the tenant cascade removes the rows that name them. The caller's
/// transaction must carry the company's tenant context.
pub(crate) async fn enqueue_company_erasure_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    deletion_receipt_id: Uuid,
    roots: &[ManagedRoot],
) -> Result<ErasurePlan, sqlx::Error> {
    let queued_objects = sqlx::query(
        r#"INSERT INTO company_erasure_outbox
               (company_id, deletion_receipt_id, target_kind, bucket, object_key)
           SELECT DISTINCT $1, $2, 'object', fil_one_bucket, fil_one_key
             FROM company_blob_artifacts
            WHERE company_id = $1
              AND btrim(coalesce(fil_one_bucket, '')) <> ''
              AND btrim(coalesce(fil_one_key, '')) <> ''"#,
    )
    .bind(company_id)
    .bind(deletion_receipt_id)
    .execute(&mut **tx)
    .await?
    .rows_affected() as i64;

    let mut queued_directories = 0;
    for root in roots {
        let entries = match company_entries(root, company_id).await {
            Ok(entries) => entries,
            Err(error) => {
                sqlx::query(
                    "INSERT INTO company_erasure_outbox
                    (company_id,deletion_receipt_id,target_kind,root_kind,last_error)
                    VALUES ($1,$2,'managed_root_scan',$3,left($4,1000))",
                )
                .bind(company_id)
                .bind(deletion_receipt_id)
                .bind(root.kind)
                .bind(error.to_string())
                .execute(&mut **tx)
                .await?;
                queued_directories += 1;
                continue;
            }
        };
        for entry in entries {
            sqlx::query(
                r#"INSERT INTO company_erasure_outbox
                       (company_id, deletion_receipt_id, target_kind, root_kind, entry)
                   VALUES ($1, $2, 'managed_directory', $3, $4)"#,
            )
            .bind(company_id)
            .bind(deletion_receipt_id)
            .bind(root.kind)
            .bind(&entry)
            .execute(&mut **tx)
            .await?;
            queued_directories += 1;
        }
    }
    Ok(ErasurePlan {
        queued_objects,
        queued_directories,
    })
}

async fn company_entries(root: &ManagedRoot, company_id: Uuid) -> std::io::Result<Vec<String>> {
    let mut reader = match tokio::fs::read_dir(&root.path).await {
        Ok(reader) => reader,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut entries = Vec::new();
    while let Some(entry) = reader.next_entry().await? {
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if !entry_belongs_to_company(root.kind, &name, company_id) {
            continue;
        }
        if tokio::fs::symlink_metadata(entry.path()).await?.is_dir() {
            entries.push(name);
        }
    }
    entries.sort();
    Ok(entries)
}

async fn erase_after_scan(root: &ManagedRoot, company: Uuid) -> Result<(), String> {
    for entry in company_entries(root, company)
        .await
        .map_err(|e| format!("scan managed root: {e}"))?
    {
        erase_managed_directory(&root.path, &entry).await?;
    }
    Ok(())
}

/// Remove one managed directory, refusing anything that is not a real
/// directory directly under the configured root. A directory that is already
/// gone counts as erased.
async fn erase_managed_directory(root: &Path, entry: &str) -> Result<(), String> {
    let canonical_root = match tokio::fs::canonicalize(root).await {
        Ok(path) => path,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(format!("managed root unavailable: {error}")),
    };
    let target = canonical_root.join(entry);
    let meta = match tokio::fs::symlink_metadata(&target).await {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(format!("inspect target: {error}")),
    };
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err("refusing to erase a target that is not a real directory".into());
    }
    let canonical_target = tokio::fs::canonicalize(&target)
        .await
        .map_err(|error| format!("resolve target: {error}"))?;
    if canonical_target.parent() != Some(canonical_root.as_path()) {
        return Err("target escaped the managed root".into());
    }
    match tokio::fs::remove_dir_all(&canonical_target).await {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(format!("remove directory: {error}")),
    }
}

/// Outcome of one drain pass.
#[derive(Clone, Debug, Default, Serialize)]
pub(crate) struct DrainReport {
    pub(crate) erased: i64,
    pub(crate) still_pending: i64,
    pub(crate) errors: Vec<String>,
}

/// Erase pending outbox rows (all companies, or one) and mark each outcome.
/// `delete_object` performs the object-store delete; it must treat a missing
/// key as success.
pub(crate) async fn drain_erasure_outbox<F, Fut>(
    pool: &PgPool,
    company_id: Option<Uuid>,
    roots: &[ManagedRoot],
    object_store_available: bool,
    delete_object: F,
) -> Result<DrainReport, sqlx::Error>
where
    F: Fn(String, String) -> Fut,
    Fut: Future<Output = Result<(), String>>,
{
    let rows = sqlx::query(
        r#"SELECT id, company_id, target_kind, bucket, object_key, root_kind, entry
             FROM company_erasure_outbox
            WHERE state = 'pending' AND ($1::uuid IS NULL OR company_id = $1)
            ORDER BY created_at, id
            LIMIT $2"#,
    )
    .bind(company_id)
    .bind(DRAIN_BATCH)
    .fetch_all(pool)
    .await?;
    let mut report = DrainReport::default();
    for row in rows {
        let id: Uuid = row.get("id");
        let row_company: Uuid = row.get("company_id");
        let outcome = match row.get::<String, _>("target_kind").as_str() {
            "object" => {
                let bucket: String = row.get("bucket");
                let key: String = row.get("object_key");
                if !object_key_belongs_to_company(&key, row_company) {
                    Err("object key is outside the company's key space".to_owned())
                } else if !object_store_available {
                    Err("object storage is not configured; erasure stays pending".to_owned())
                } else {
                    delete_object(bucket, key).await
                }
            }
            "managed_root_scan" => {
                let kind: String = row.get("root_kind");
                match roots.iter().find(|root| root.kind == kind) {
                    Some(root) => erase_after_scan(root, row_company).await,
                    None => Err(format!("managed root {kind} is not configured")),
                }
            }
            "managed_directory" => {
                let kind: String = row.get("root_kind");
                let entry: String = row.get("entry");
                match roots.iter().find(|root| root.kind == kind) {
                    None => Err(format!("managed root `{kind}` is not configured")),
                    Some(_) if !entry_belongs_to_company(&kind, &entry, row_company) => {
                        Err("directory entry does not belong to the company".to_owned())
                    }
                    Some(root) => erase_managed_directory(&root.path, &entry).await,
                }
            }
            other => Err(format!("unknown erasure target kind `{other}`")),
        };
        match outcome {
            Ok(()) => {
                sqlx::query(
                    r#"UPDATE company_erasure_outbox
                          SET state = 'erased', erased_at = clock_timestamp(),
                              attempts = attempts + 1, last_error = NULL
                        WHERE id = $1 AND state = 'pending'"#,
                )
                .bind(id)
                .execute(pool)
                .await?;
                report.erased += 1;
            }
            Err(error) => {
                let error: String = error.chars().take(1000).collect();
                sqlx::query(
                    r#"UPDATE company_erasure_outbox
                          SET attempts = attempts + 1, last_error = $2
                        WHERE id = $1 AND state = 'pending'"#,
                )
                .bind(id)
                .bind(&error)
                .execute(pool)
                .await?;
                report.still_pending += 1;
                report.errors.push(error);
            }
        }
    }
    Ok(report)
}

/// [`drain_erasure_outbox`] against this process's configured roots and
/// object store.
pub(crate) async fn drain_configured_erasure(
    pool: &PgPool,
    company_id: Option<Uuid>,
) -> Result<DrainReport, sqlx::Error> {
    drain_erasure_outbox(
        pool,
        company_id,
        &configured_managed_roots(),
        crate::object_storage::s3_enabled(),
        |bucket, key| async move { crate::object_storage::delete_object(&bucket, &key).await },
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn unreadable_root_is_retried_without_erasing_siblings(pool: PgPool) {
        let temp = tempfile::tempdir().unwrap();
        let company = Uuid::new_v4();
        let path = temp.path().join("tenants");
        tokio::fs::write(&path, b"not a directory").await.unwrap();
        let roots = [ManagedRoot {
            kind: "model_release_tenants",
            path: path.clone(),
        }];
        let mut tx = pool.begin().await.unwrap();
        sqlx::query("INSERT INTO companies(id,slug,display_name) VALUES($1,$2,'Training')")
            .bind(company)
            .bind(company.to_string())
            .execute(&mut *tx)
            .await
            .unwrap();
        sqlx::query("INSERT INTO company_world_events(company_id,kind,name,actor,actor_kind) VALUES ($1,'requested','example','owner','human'),($1,'call_failed','example','owner','human')")
            .bind(company).execute(&mut *tx).await.unwrap();
        let receipt = Uuid::new_v4();
        sqlx::query("INSERT INTO company_deletion_receipts(id,company_id,actor,action,subject_id,payload) VALUES($1,$2,'owner','company_deleted',$2,'{}'::jsonb)")
            .bind(receipt).bind(company).execute(&mut *tx).await.unwrap();
        enqueue_company_erasure_tx(&mut tx, company, receipt, &roots)
            .await
            .unwrap();
        sqlx::query("DELETE FROM companies WHERE id=$1")
            .bind(company)
            .execute(&mut *tx)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        let drain = || {
            drain_erasure_outbox(&pool, Some(company), &roots, false, |_, _| async {
                unreachable!()
            })
        };
        let failed = drain().await.unwrap();
        assert_eq!(failed.still_pending, 1);
        assert!(!failed.errors.is_empty());
        tokio::fs::remove_file(&path).await.unwrap();
        let adapter = path.join(company.to_string()).join("checkpoints");
        let sibling = path.join(Uuid::new_v4().to_string());
        tokio::fs::create_dir_all(&adapter).await.unwrap();
        tokio::fs::write(adapter.join("weights"), b"private")
            .await
            .unwrap();
        tokio::fs::create_dir(&sibling).await.unwrap();
        assert_eq!(drain().await.unwrap().erased, 1);
        assert!(!adapter.exists());
        assert!(sibling.exists());
        assert_eq!(drain().await.unwrap().erased, 0);
    }

    #[test]
    fn only_the_companys_own_entries_and_keys_match() {
        let company = Uuid::parse_str("aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa").unwrap();
        let other = Uuid::parse_str("bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb").unwrap();
        let chat = format!("agent-chat-{company}-thread-0123456789");
        let worker = format!("worker-{}-agent-0123456789", company.simple());
        assert!(entry_belongs_to_company(
            ROOT_APPLIANCE_WORKSPACES,
            &chat,
            company
        ));
        assert!(entry_belongs_to_company(
            ROOT_APPLIANCE_WORKSPACES,
            &worker,
            company
        ));
        assert!(!entry_belongs_to_company(
            ROOT_APPLIANCE_WORKSPACES,
            &chat,
            other
        ));
        assert!(!entry_belongs_to_company(
            ROOT_APPLIANCE_WORKSPACES,
            "..",
            company
        ));
        assert!(!entry_belongs_to_company(
            ROOT_APPLIANCE_WORKSPACES,
            "agent-chat-x/..",
            company
        ));
        assert!(entry_belongs_to_company(
            ROOT_TRACE_EXPORTS,
            &company.to_string(),
            company
        ));
        assert!(!entry_belongs_to_company(
            ROOT_TRACE_EXPORTS,
            &other.to_string(),
            company
        ));
        assert!(!entry_belongs_to_company(
            "unknown",
            &company.to_string(),
            company
        ));
        assert!(object_key_belongs_to_company(
            &format!("dev/company/{company}/tasks/t/blob.json"),
            company
        ));
        assert!(!object_key_belongs_to_company(
            &format!("dev/company/{other}/tasks/t/blob.json"),
            company
        ));
    }
}
