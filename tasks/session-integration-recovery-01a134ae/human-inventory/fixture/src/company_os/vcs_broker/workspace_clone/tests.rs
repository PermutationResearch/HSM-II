//! Focused PostgreSQL and filesystem regressions for governed CoW clones.
//!
//! Kept outside the production lifecycle module so the parent remains a
//! reviewable composition surface and its line budget cannot hide test growth.

use super::*;
use crate::company_os::vcs_broker::tests::broker_vault_fixture;
use sqlx::PgPool;

fn test_broker_identity(root: &std::path::Path) -> (u32, u32) {
    let metadata = std::fs::metadata(root).expect("test broker root metadata");
    (metadata.uid(), metadata.gid())
}

#[test]
fn linux_reflink_probe_degrades_only_for_unsupported_filesystems() {
    for errno in [libc::EOPNOTSUPP, libc::EXDEV, libc::ENOTTY, libc::EINVAL] {
        assert!(
            super::linux_reflink_errno_is_fallback(errno),
            "errno {errno}"
        );
    }
    for errno in [libc::EIO, libc::EPERM, libc::ENOSPC, libc::EROFS] {
        assert!(
            !super::linux_reflink_errno_is_fallback(errno),
            "errno {errno}"
        );
    }
}

#[test]
fn apple_clonefile_probe_degrades_only_for_unsupported_filesystems() {
    for errno in [libc::ENOTSUP, libc::EOPNOTSUPP, libc::EXDEV] {
        assert!(
            super::apple_clonefile::apple_clonefile_errno_is_fallback(errno),
            "errno {errno}"
        );
    }
    for errno in [
        libc::EIO,
        libc::EPERM,
        libc::ENOSPC,
        libc::EROFS,
        libc::EINVAL,
    ] {
        assert!(
            !super::apple_clonefile::apple_clonefile_errno_is_fallback(errno),
            "errno {errno}"
        );
    }
}

#[test]
fn workspace_clone_capacity_policy_enforces_its_low_water_floor() {
    use super::capacity::{ensure_workspace_clone_capacity, WorkspaceCloneCapacityPhase};

    ensure_workspace_clone_capacity(
        256 * 1024 * 1024,
        256 * 1024 * 1024,
        WorkspaceCloneCapacityPhase::BeforeMaterialization,
    )
    .unwrap();
    let error = ensure_workspace_clone_capacity(
        256 * 1024 * 1024 - 1,
        256 * 1024 * 1024,
        WorkspaceCloneCapacityPhase::BeforePublication,
    )
    .unwrap_err();
    assert!(
        error.contains("workspace_clone_insufficient_space"),
        "{error}"
    );
    assert!(error.contains("phase=before_publication"), "{error}");
    assert!(error.contains("available_bytes=268435455"), "{error}");
    assert!(error.contains("floor_bytes=268435456"), "{error}");
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn atomic_clone_publication_is_exclusive_and_identity_preserving() {
    use std::ffi::CString;

    let root = tempfile::tempdir().unwrap();
    let directory = std::fs::File::open(root.path()).unwrap();
    let prepared = root.path().join("prepared");
    std::fs::write(&prepared, "prepared").unwrap();
    let prepared_identity = std::fs::metadata(&prepared).unwrap();
    let prepared_name = CString::new("prepared").unwrap();
    let final_name = CString::new("final").unwrap();

    super::atomic_rename::rename_direct_child_exclusive(&directory, &prepared_name, &final_name)
        .unwrap();
    assert!(!prepared.exists());
    assert_eq!(
        std::fs::read_to_string(root.path().join("final")).unwrap(),
        "prepared"
    );
    let final_identity = std::fs::metadata(root.path().join("final")).unwrap();
    assert_eq!(prepared_identity.dev(), final_identity.dev());
    assert_eq!(prepared_identity.ino(), final_identity.ino());
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn atomic_clone_publication_never_replaces_a_competing_target() {
    use std::ffi::CString;

    let root = tempfile::tempdir().unwrap();
    let directory = std::fs::File::open(root.path()).unwrap();
    std::fs::write(root.path().join("prepared"), "prepared").unwrap();
    std::fs::write(root.path().join("final"), "winner").unwrap();
    let error = super::atomic_rename::rename_direct_child_exclusive(
        &directory,
        &CString::new("prepared").unwrap(),
        &CString::new("final").unwrap(),
    )
    .unwrap_err();

    assert!(error.contains("conflict"), "{error}");
    assert_eq!(
        std::fs::read_to_string(root.path().join("prepared")).unwrap(),
        "prepared"
    );
    assert_eq!(
        std::fs::read_to_string(root.path().join("final")).unwrap(),
        "winner"
    );
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn atomic_reconciliation_exchange_swaps_both_children() {
    use std::ffi::CString;

    let root = tempfile::tempdir().unwrap();
    let directory = std::fs::File::open(root.path()).unwrap();
    std::fs::write(root.path().join("parent"), "old-parent").unwrap();
    std::fs::write(root.path().join("staged"), "new-parent").unwrap();

    super::atomic_rename::exchange_direct_children(
        &directory,
        &CString::new("parent").unwrap(),
        &CString::new("staged").unwrap(),
    )
    .unwrap();
    assert_eq!(
        std::fs::read_to_string(root.path().join("parent")).unwrap(),
        "new-parent"
    );
    assert_eq!(
        std::fs::read_to_string(root.path().join("staged")).unwrap(),
        "old-parent"
    );
}

#[cfg(not(target_os = "linux"))]
#[test]
fn linux_reflink_probe_falls_back_and_leaves_no_partial_tree_on_this_host() {
    let root = tempfile::tempdir().unwrap();
    let (uid, gid) = test_broker_identity(root.path());
    let source = broker_private_source_tree(root.path(), uid, gid);
    let destination = root.path().join("linux-probe");
    // A foreign host answers the Linux FICLONE ioctl with ENOTTY, which
    // `linux_reflink_errno_is_fallback` deliberately classifies as "this
    // filesystem cannot reflink" rather than as a hard failure -- so the probe
    // reports `Ok(None)` and the caller drops back to the recursive copy. The
    // hard-failure branch is only reachable on Linux. What still has to hold
    // here, and what this test exists to pin, is that the abandoned probe
    // cleans up after itself.
    let outcome = super::try_linux_reflink_workspace_clone(&source, &destination)
        .expect("a foreign ioctl is a soft fallback here, not a hard failure");
    assert!(
        outcome.is_none(),
        "no reflink backend can be available on this host"
    );
    assert!(
        !destination.exists(),
        "an abandoned probe must leave no partial tree"
    );
}

/// A broker-private source content tree: a 0700 root holding a 0600 file and
/// a nested 0700 directory with its own 0600 file.
fn broker_private_source_tree(root: &Path, uid: u32, gid: u32) -> PathBuf {
    let source = root.join("source");
    super::create_private_broker_directory(&source, uid, gid, "test source").unwrap();
    std::fs::write(source.join("a.txt"), "original\n").unwrap();
    std::fs::set_permissions(source.join("a.txt"), std::fs::Permissions::from_mode(0o600)).unwrap();
    let nested = source.join("nested");
    super::create_private_broker_directory(&nested, uid, gid, "test nested").unwrap();
    std::fs::write(nested.join("b.txt"), "nested\n").unwrap();
    std::fs::set_permissions(nested.join("b.txt"), std::fs::Permissions::from_mode(0o600)).unwrap();
    source
}

#[test]
fn workspace_clone_empty_tree_records_the_recursive_fallback() {
    let root = tempfile::tempdir().unwrap();
    let (uid, gid) = test_broker_identity(root.path());
    let source = root.path().join("empty-source");
    super::create_private_broker_directory(&source, uid, gid, "empty source").unwrap();
    let clone = root.path().join("empty-clone");

    let backend = super::clone_broker_content_tree_cow(&source, &clone, uid, gid, false).unwrap();
    assert_eq!(backend, super::WorkspaceCloneBackend::RecursiveCopy);
    assert!(!backend.is_copy_on_write());
    assert!(clone.is_dir());
}

#[test]
fn workspace_clone_native_probe_inherits_content_validation() {
    let root = tempfile::tempdir().unwrap();
    let (uid, gid) = test_broker_identity(root.path());
    let source = broker_private_source_tree(root.path(), uid, gid);
    super::create_private_broker_directory(&source.join(".git"), uid, gid, "test forbidden")
        .unwrap();
    let clone = root.path().join("clone-forbidden-native");

    let error = super::clone_broker_content_tree_cow(&source, &clone, uid, gid, false).unwrap_err();
    assert!(error.contains("forbidden VCS metadata"), "{error}");
    assert!(!clone.exists());
}

#[test]
fn workspace_clone_breaks_source_hard_link_aliases_for_write_isolation() {
    let root = tempfile::tempdir().unwrap();
    let (uid, gid) = test_broker_identity(root.path());
    let source = broker_private_source_tree(root.path(), uid, gid);
    std::fs::hard_link(source.join("a.txt"), source.join("alias.txt")).unwrap();
    let clone = root.path().join("clone-hard-links");

    super::clone_broker_content_tree_cow(&source, &clone, uid, gid, false).unwrap();
    let cloned_primary = std::fs::metadata(clone.join("a.txt")).unwrap();
    let cloned_alias = std::fs::metadata(clone.join("alias.txt")).unwrap();
    assert_ne!(
        cloned_primary.ino(),
        cloned_alias.ino(),
        "agent workspaces must not preserve hard-link write aliases"
    );

    std::fs::write(clone.join("a.txt"), "clone mutation\n").unwrap();
    assert_eq!(
        std::fs::read_to_string(clone.join("alias.txt")).unwrap(),
        "original\n"
    );
    assert_eq!(
        std::fs::read_to_string(source.join("a.txt")).unwrap(),
        "original\n"
    );
}

#[cfg(target_os = "macos")]
#[test]
fn workspace_clone_uses_native_clonefile_and_isolates_writes() {
    let root = tempfile::tempdir().unwrap();
    let (uid, gid) = test_broker_identity(root.path());
    let source = broker_private_source_tree(root.path(), uid, gid);

    let clone = root.path().join("clone");
    let backend = super::clone_broker_content_tree_cow(&source, &clone, uid, gid, false).unwrap();
    assert_eq!(backend, super::WorkspaceCloneBackend::AppleClonefile);
    assert!(backend.is_copy_on_write());

    assert_eq!(
        std::fs::read_to_string(clone.join("a.txt")).unwrap(),
        "original\n"
    );
    assert_eq!(
        std::fs::read_to_string(clone.join("nested/b.txt")).unwrap(),
        "nested\n"
    );

    // Copy-on-write isolation: mutating or extending the clone must not reach
    // the source snapshot — the whole point of per-subagent isolation.
    std::fs::write(clone.join("a.txt"), "mutated-in-clone\n").unwrap();
    std::fs::write(clone.join("c-new.txt"), "clone-only\n").unwrap();
    assert_eq!(
        std::fs::read_to_string(source.join("a.txt")).unwrap(),
        "original\n"
    );
    assert!(!source.join("c-new.txt").exists());
}

#[test]
fn workspace_clone_forced_fallback_is_faithful_and_isolated() {
    let root = tempfile::tempdir().unwrap();
    let (uid, gid) = test_broker_identity(root.path());
    let source = broker_private_source_tree(root.path(), uid, gid);

    let clone = root.path().join("clone-fallback");
    let backend = super::clone_broker_content_tree_cow(&source, &clone, uid, gid, true).unwrap();
    assert_eq!(backend, super::WorkspaceCloneBackend::RecursiveCopy);
    assert!(!backend.is_copy_on_write());

    assert_eq!(
        std::fs::read_to_string(clone.join("a.txt")).unwrap(),
        "original\n"
    );
    assert_eq!(
        std::fs::read_to_string(clone.join("nested/b.txt")).unwrap(),
        "nested\n"
    );
    // A recursive copy is inherently independent of its source.
    std::fs::write(clone.join("a.txt"), "mutated\n").unwrap();
    assert_eq!(
        std::fs::read_to_string(source.join("a.txt")).unwrap(),
        "original\n"
    );
}

#[test]
fn workspace_clone_fallback_inherits_content_validation() {
    let root = tempfile::tempdir().unwrap();
    let (uid, gid) = test_broker_identity(root.path());
    let source = broker_private_source_tree(root.path(), uid, gid);
    // Forbidden VCS metadata the recursive copy must reject, proving the
    // fallback inherits the same containment rules as initial provisioning.
    super::create_private_broker_directory(&source.join(".git"), uid, gid, "test forbidden")
        .unwrap();

    let clone = root.path().join("clone-forbidden");
    let error = super::clone_broker_content_tree_cow(&source, &clone, uid, gid, true).unwrap_err();
    assert!(
        error.contains("forbidden VCS metadata"),
        "unexpected error: {error}"
    );
    // The rejected clone is atomic — no partial tree is left behind.
    assert!(!clone.exists());
}

#[test]
fn workspace_clone_refuses_an_existing_destination() {
    let root = tempfile::tempdir().unwrap();
    let (uid, gid) = test_broker_identity(root.path());
    let source = broker_private_source_tree(root.path(), uid, gid);
    let clone = root.path().join("clone-existing");
    super::create_private_broker_directory(&clone, uid, gid, "pre-existing").unwrap();

    let error = super::clone_broker_content_tree_cow(&source, &clone, uid, gid, false).unwrap_err();
    assert!(
        error.contains("already exists"),
        "unexpected error: {error}"
    );
}

/// Materializes a governed published parent workspace (a 0700 broker dir
/// with a 0600 file) directly under the vault's `published/` root, without
/// the full envelope/snapshot machinery.
fn published_parent_workspace(vault: &VcsBrokerVault, uid: u32, gid: u32, slug: &str) -> PathBuf {
    let parent = vault.published_root().join(slug);
    super::create_private_broker_directory(&parent, uid, gid, "test parent").unwrap();
    std::fs::write(parent.join("file.txt"), "parent-content\n").unwrap();
    std::fs::set_permissions(
        parent.join("file.txt"),
        std::fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    parent
}

#[cfg(target_os = "macos")]
#[test]
fn clone_published_workspace_uses_clonefile_and_isolates() {
    let root = broker_vault_fixture();
    let identity = std::fs::metadata(root.path()).unwrap();
    let vault = VcsBrokerVault::open(root.path(), identity.uid(), identity.gid()).unwrap();
    let parent_slug = format!("workspace-{}", "a".repeat(32));
    let clone_slug = format!("workspace-{}", "b".repeat(32));
    let parent = published_parent_workspace(&vault, identity.uid(), identity.gid(), &parent_slug);
    let parent_digest = super::digest_broker_content_root(&parent).unwrap();

    let receipt = vault
        .clone_published_workspace(&parent_slug, &clone_slug, false)
        .unwrap();
    assert_eq!(
        receipt.backend(),
        super::WorkspaceCloneBackend::AppleClonefile
    );
    assert_eq!(receipt.clone_slug(), clone_slug);
    assert_eq!(receipt.content_digest(), parent_digest);

    let clone_root = vault.published_root().join(&clone_slug);
    assert_eq!(
        std::fs::read_to_string(clone_root.join("file.txt")).unwrap(),
        "parent-content\n"
    );
    // Isolation: mutating the clone must not reach the parent workspace.
    std::fs::write(clone_root.join("file.txt"), "mutated\n").unwrap();
    assert_eq!(
        std::fs::read_to_string(parent.join("file.txt")).unwrap(),
        "parent-content\n"
    );
}

#[test]
fn clone_published_workspace_forced_fallback_is_faithful_and_isolated() {
    let root = broker_vault_fixture();
    let identity = std::fs::metadata(root.path()).unwrap();
    let vault = VcsBrokerVault::open(root.path(), identity.uid(), identity.gid()).unwrap();
    let parent_slug = format!("workspace-{}", "a".repeat(32));
    let clone_slug = format!("workspace-{}", "b".repeat(32));
    let parent = published_parent_workspace(&vault, identity.uid(), identity.gid(), &parent_slug);
    let parent_digest = super::digest_broker_content_root(&parent).unwrap();

    let receipt = vault
        .clone_published_workspace(&parent_slug, &clone_slug, true)
        .unwrap();
    assert_eq!(
        receipt.backend(),
        super::WorkspaceCloneBackend::RecursiveCopy
    );
    assert_eq!(receipt.content_digest(), parent_digest);

    let clone_root = vault.published_root().join(&clone_slug);
    assert_eq!(
        std::fs::read_to_string(clone_root.join("file.txt")).unwrap(),
        "parent-content\n"
    );
    std::fs::write(clone_root.join("file.txt"), "mutated\n").unwrap();
    assert_eq!(
        std::fs::read_to_string(parent.join("file.txt")).unwrap(),
        "parent-content\n"
    );
}

#[test]
fn clone_published_workspace_rejects_ungoverned_slugs() {
    let root = broker_vault_fixture();
    let identity = std::fs::metadata(root.path()).unwrap();
    let vault = VcsBrokerVault::open(root.path(), identity.uid(), identity.gid()).unwrap();
    let parent_slug = format!("workspace-{}", "a".repeat(32));
    let clone_slug = format!("workspace-{}", "b".repeat(32));
    published_parent_workspace(&vault, identity.uid(), identity.gid(), &parent_slug);

    // An ungoverned target slug (path separator) must be refused before any
    // filesystem work — a clone can never name an arbitrary published child.
    let error = vault
        .clone_published_workspace(&parent_slug, "../escape", true)
        .unwrap_err();
    assert!(
        error.contains("governed workspace slug"),
        "unexpected error: {error}"
    );
    // An ungoverned parent slug is likewise refused.
    let error = vault
        .clone_published_workspace("not-a-workspace", &clone_slug, true)
        .unwrap_err();
    assert!(
        error.contains("governed workspace slug"),
        "unexpected error: {error}"
    );
}

#[test]
fn clone_published_workspace_refuses_existing_target() {
    let root = broker_vault_fixture();
    let identity = std::fs::metadata(root.path()).unwrap();
    let vault = VcsBrokerVault::open(root.path(), identity.uid(), identity.gid()).unwrap();
    let parent_slug = format!("workspace-{}", "a".repeat(32));
    let clone_slug = format!("workspace-{}", "b".repeat(32));
    published_parent_workspace(&vault, identity.uid(), identity.gid(), &parent_slug);
    super::create_private_broker_directory(
        &vault.published_root().join(&clone_slug),
        identity.uid(),
        identity.gid(),
        "pre-existing clone",
    )
    .unwrap();

    let error = vault
        .clone_published_workspace(&parent_slug, &clone_slug, false)
        .unwrap_err();
    assert!(
        error.contains("already exists"),
        "unexpected error: {error}"
    );
}

struct CloneLedgerScope {
    company_id: Uuid,
    repository_id: Uuid,
    task_id: Uuid,
    run_id: Uuid,
    parent_slug: String,
    clone_slug: String,
}

/// Sets up the FK prerequisites for a clone-ledger registration — a company,
/// task, agent run, and a registered repository (generation 7) — and derives
/// governed parent/clone workspace slugs. Does NOT issue the clone
/// capability; each test issues (or withholds) it to exercise the gate.
async fn clone_ledger_scope(pool: &PgPool, marker: &str) -> CloneLedgerScope {
    let company_id = sqlx::query_scalar::<_, Uuid>(
        "INSERT INTO companies (slug, display_name) VALUES ($1, $1) RETURNING id",
    )
    .bind(marker)
    .fetch_one(pool)
    .await
    .unwrap();
    let task_id = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO tasks (company_id, title, display_number)
           VALUES ($1, 'Clone provisioning', 1) RETURNING id"#,
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .unwrap();
    let run_id = sqlx::query_scalar::<_, Uuid>(
        "INSERT INTO agent_runs (company_id, task_id) VALUES ($1, $2) RETURNING id",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(pool)
    .await
    .unwrap();
    let repository_id = Uuid::new_v4();
    let parent = crate::company_os::vcs_backend::WorkspaceIdentity::new(
        crate::company_os::vcs_backend::RepositoryIdentity::new(company_id, repository_id),
        task_id,
        run_id,
        "parent-agent",
        3,
    )
    .unwrap();
    let clone = crate::company_os::vcs_backend::WorkspaceIdentity::new(
        crate::company_os::vcs_backend::RepositoryIdentity::new(company_id, repository_id),
        task_id,
        run_id,
        "clone-agent",
        3,
    )
    .unwrap();
    let mut admin = pool.begin().await.unwrap();
    sqlx::query("SET LOCAL ROLE hsm_admin")
        .execute(&mut *admin)
        .await
        .unwrap();
    sqlx::query("SELECT company_vcs_repository_admin_register($1,$2,$3,'git',42,98,7,$4)")
        .bind(company_id)
        .bind(repository_id)
        .bind(format!("/broker/repositories/{repository_id}"))
        .bind("0".repeat(64))
        .execute(&mut *admin)
        .await
        .unwrap();
    admin.commit().await.unwrap();
    CloneLedgerScope {
        company_id,
        repository_id,
        task_id,
        run_id,
        parent_slug: parent.slug().to_string(),
        clone_slug: clone.slug().to_string(),
    }
}

/// Issues the clone's own scoped capability (agent `clone-agent`, generation
/// 3, the clone's slug) — the per-clone capability the broker asserts.
async fn issue_clone_capability(pool: &PgPool, scope: &CloneLedgerScope, capability_hash: &str) {
    let mut admin = pool.begin().await.unwrap();
    sqlx::query("SET LOCAL ROLE hsm_admin")
        .execute(&mut *admin)
        .await
        .unwrap();
    sqlx::query(
        r#"SELECT company_vcs_workspace_admin_issue_capability(
           $1,$2,$3,7,$4,$5,'clone-agent',3,'git',$6, now() + interval '1 hour')"#,
    )
    .bind(capability_hash)
    .bind(scope.company_id)
    .bind(scope.repository_id)
    .bind(scope.task_id)
    .bind(scope.run_id)
    .bind(&scope.clone_slug)
    .execute(&mut *admin)
    .await
    .unwrap();
    admin.commit().await.unwrap();
}

/// Registers the clone through the governed broker path: SET LOCAL ROLE
/// hsm_vcs_broker, then the capability-asserting SECURITY DEFINER function.
async fn register_clone(
    pool: &PgPool,
    scope: &CloneLedgerScope,
    capability_hash: &str,
    clone_backend: &str,
) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await.unwrap();
    sqlx::query("SET LOCAL ROLE hsm_vcs_broker")
        .execute(&mut *tx)
        .await
        .unwrap();
    let result = sqlx::query(
        r#"SELECT company_vcs_broker_register_workspace_clone(
           $1,$2,$3,7,$4,$5,'clone-agent',3,'git',$6,$7,$8,$9,10,20,30,40)"#,
    )
    .bind(capability_hash)
    .bind(scope.company_id)
    .bind(scope.repository_id)
    .bind(scope.task_id)
    .bind(scope.run_id)
    .bind(&scope.parent_slug)
    .bind(&scope.clone_slug)
    .bind(clone_backend)
    .bind("0".repeat(64))
    .execute(&mut *tx)
    .await;
    match result {
        Ok(_) => {
            tx.commit().await.unwrap();
            Ok(())
        }
        Err(error) => {
            let _ = tx.rollback().await;
            Err(error)
        }
    }
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn register_workspace_clone_records_row_and_created_event(pool: PgPool) {
    let scope = clone_ledger_scope(&pool, "clone-ledger-ok").await;
    issue_clone_capability(&pool, &scope, &"c".repeat(64)).await;
    register_clone(&pool, &scope, &"c".repeat(64), "apple_clonefile")
        .await
        .unwrap();

    let (parent, clone_backend, state): (String, String, String) = sqlx::query_as(
        "SELECT parent_workspace_slug, clone_backend, state
           FROM company_vcs_broker_workspace_clones
          WHERE company_id=$1 AND clone_workspace_slug=$2",
    )
    .bind(scope.company_id)
    .bind(&scope.clone_slug)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(parent, scope.parent_slug);
    assert_eq!(clone_backend, "apple_clonefile");
    assert_eq!(state, "created");

    // Exactly one append-only 'created' event carries the backend slug.
    let (kind, event_backend): (String, String) = sqlx::query_as(
        "SELECT kind, evidence->>'clone_backend'
           FROM company_vcs_broker_workspace_clone_events
          WHERE company_id=$1 AND clone_workspace_slug=$2",
    )
    .bind(scope.company_id)
    .bind(&scope.clone_slug)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(kind, "created");
    assert_eq!(event_backend, "apple_clonefile");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn register_workspace_clone_without_capability_is_refused(pool: PgPool) {
    let scope = clone_ledger_scope(&pool, "clone-ledger-nocap").await;
    // No capability issued for the clone scope -> assert_capability refuses.
    let error = register_clone(&pool, &scope, &"c".repeat(64), "recursive_copy")
        .await
        .unwrap_err();
    assert!(
        error.to_string().contains("capability"),
        "unexpected error: {error}"
    );
    let count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM company_vcs_broker_workspace_clones WHERE company_id=$1",
    )
    .bind(scope.company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(count, 0);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn register_workspace_clone_is_idempotent(pool: PgPool) {
    let scope = clone_ledger_scope(&pool, "clone-ledger-idem").await;
    issue_clone_capability(&pool, &scope, &"c".repeat(64)).await;
    register_clone(&pool, &scope, &"c".repeat(64), "apple_clonefile")
        .await
        .unwrap();
    // An identical re-registration collapses to a no-op: still one row, one
    // event, no second receipt.
    register_clone(&pool, &scope, &"c".repeat(64), "apple_clonefile")
        .await
        .unwrap();
    let rows: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM company_vcs_broker_workspace_clones WHERE company_id=$1",
    )
    .bind(scope.company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(rows, 1);
    let events: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM company_vcs_broker_workspace_clone_events WHERE company_id=$1",
    )
    .bind(scope.company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(events, 1);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn register_workspace_clone_direct_dml_is_blocked(pool: PgPool) {
    let scope = clone_ledger_scope(&pool, "clone-ledger-dml").await;
    let mut tx = pool.begin().await.unwrap();
    sqlx::query("SET LOCAL ROLE hsm_vcs_broker")
        .execute(&mut *tx)
        .await
        .unwrap();
    // A direct INSERT (bypassing the SECURITY DEFINER function) must be
    // refused by the ledger DML guard even as the broker role.
    let error = sqlx::query(
        r#"INSERT INTO company_vcs_broker_workspace_clones
           (company_id, clone_workspace_slug, parent_workspace_slug, repository_id,
            repository_generation, task_id, run_id, agent_id, generation, backend,
            clone_backend, content_digest, parent_device, parent_inode,
            clone_device, clone_inode)
           VALUES ($1,$2,$3,$4,7,$5,$6,'clone-agent',3,'git','apple_clonefile',$7,10,20,30,40)"#,
    )
    .bind(scope.company_id)
    .bind(&scope.clone_slug)
    .bind(&scope.parent_slug)
    .bind(scope.repository_id)
    .bind(scope.task_id)
    .bind(scope.run_id)
    .bind("0".repeat(64))
    .execute(&mut *tx)
    .await
    .unwrap_err();
    // The broker role has EXECUTE on the register function but NO table-DML
    // grant, so a direct write is refused at the privilege check; the
    // direct-DML trigger guard is the second layer (for the ledger owner).
    let message = error.to_string();
    assert!(
        message.contains("permission denied")
            || message.contains("direct Company OS VCS ledger DML is not permitted"),
        "unexpected error: {error}"
    );
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn provision_governed_workspace_clone_materializes_and_registers(pool: PgPool) {
    let scope = clone_ledger_scope(&pool, "clone-wire-ok").await;
    issue_clone_capability(&pool, &scope, &"c".repeat(64)).await;

    let root = broker_vault_fixture();
    let identity = std::fs::metadata(root.path()).unwrap();
    let vault = VcsBrokerVault::open(root.path(), identity.uid(), identity.gid()).unwrap();
    let parent =
        published_parent_workspace(&vault, identity.uid(), identity.gid(), &scope.parent_slug);
    let parent_digest = super::digest_broker_content_root(&parent).unwrap();

    let request = super::VcsBrokerCloneRequest {
        capability_hash: "c".repeat(64),
        company_id: scope.company_id,
        repository_id: scope.repository_id,
        repository_generation: 7,
        task_id: scope.task_id,
        run_id: scope.run_id,
        agent_id: "clone-agent".to_string(),
        generation: 3,
        backend: VcsBackendKind::Git,
        parent_slug: scope.parent_slug.clone(),
        clone_slug: scope.clone_slug.clone(),
        // Forced fallback keeps the backend deterministic across filesystems.
        force_fallback: true,
    };
    let receipt = super::provision_governed_workspace_clone(&vault, &pool, &request)
        .await
        .unwrap();
    assert_eq!(receipt.clone_slug(), scope.clone_slug);
    assert_eq!(receipt.content_digest(), parent_digest);

    // Filesystem: the clone is published under its own slug and faithful.
    let clone_root = vault.published_root().join(&scope.clone_slug);
    assert_eq!(
        std::fs::read_to_string(clone_root.join("file.txt")).unwrap(),
        "parent-content\n"
    );

    // Ledger: exactly one clone row + 'created' event carrying the backend.
    let (clone_backend, state): (String, String) = sqlx::query_as(
        "SELECT clone_backend, state FROM company_vcs_broker_workspace_clones
          WHERE company_id=$1 AND clone_workspace_slug=$2",
    )
    .bind(scope.company_id)
    .bind(&scope.clone_slug)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(clone_backend, "recursive_copy");
    assert_eq!(state, "created");
    let events: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM company_vcs_broker_workspace_clone_events WHERE company_id=$1",
    )
    .bind(scope.company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(events, 1);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn provision_governed_workspace_clone_tears_down_on_ledger_refusal(pool: PgPool) {
    let scope = clone_ledger_scope(&pool, "clone-wire-noreg").await;
    // Deliberately DO NOT issue the clone capability: registration is refused
    // AFTER the clone is materialized, so the clone must be torn down.
    let root = broker_vault_fixture();
    let identity = std::fs::metadata(root.path()).unwrap();
    let vault = VcsBrokerVault::open(root.path(), identity.uid(), identity.gid()).unwrap();
    published_parent_workspace(&vault, identity.uid(), identity.gid(), &scope.parent_slug);

    let request = super::VcsBrokerCloneRequest {
        capability_hash: "c".repeat(64),
        company_id: scope.company_id,
        repository_id: scope.repository_id,
        repository_generation: 7,
        task_id: scope.task_id,
        run_id: scope.run_id,
        agent_id: "clone-agent".to_string(),
        generation: 3,
        backend: VcsBackendKind::Git,
        parent_slug: scope.parent_slug.clone(),
        clone_slug: scope.clone_slug.clone(),
        force_fallback: true,
    };
    let error = super::provision_governed_workspace_clone(&vault, &pool, &request)
        .await
        .unwrap_err();
    assert!(error.contains("capability"), "unexpected error: {error}");
    // No ungoverned artifact survives: the published clone is gone and the
    // ledger has no row.
    assert!(!vault.published_root().join(&scope.clone_slug).exists());
    let count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM company_vcs_broker_workspace_clones WHERE company_id=$1",
    )
    .bind(scope.company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(count, 0);
}

/// Provisions a governed clone end-to-end and returns the live vault (with
/// its backing TempDir kept alive), scope, and request so a test can then
/// deprovision it. Uses the forced fallback for a deterministic backend.
async fn provisioned_clone(
    pool: &PgPool,
    marker: &str,
) -> (
    tempfile::TempDir,
    VcsBrokerVault,
    CloneLedgerScope,
    super::VcsBrokerCloneRequest,
) {
    let scope = clone_ledger_scope(pool, marker).await;
    issue_clone_capability(pool, &scope, &"c".repeat(64)).await;
    let root = broker_vault_fixture();
    let identity = std::fs::metadata(root.path()).unwrap();
    let vault = VcsBrokerVault::open(root.path(), identity.uid(), identity.gid()).unwrap();
    published_parent_workspace(&vault, identity.uid(), identity.gid(), &scope.parent_slug);
    let request = super::VcsBrokerCloneRequest {
        capability_hash: "c".repeat(64),
        company_id: scope.company_id,
        repository_id: scope.repository_id,
        repository_generation: 7,
        task_id: scope.task_id,
        run_id: scope.run_id,
        agent_id: "clone-agent".to_string(),
        generation: 3,
        backend: VcsBackendKind::Git,
        parent_slug: scope.parent_slug.clone(),
        clone_slug: scope.clone_slug.clone(),
        force_fallback: true,
    };
    super::provision_governed_workspace_clone(&vault, pool, &request)
        .await
        .unwrap();
    (root, vault, scope, request)
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn deprovision_governed_workspace_clone_transitions_and_removes(pool: PgPool) {
    let (_root, vault, scope, request) = provisioned_clone(&pool, "clone-teardown-ok").await;
    let clone_root = vault.published_root().join(&scope.clone_slug);
    assert!(clone_root.exists());

    super::deprovision_governed_workspace_clone(&vault, &pool, &request)
        .await
        .unwrap();

    // Filesystem: the published clone is gone.
    assert!(!clone_root.exists());
    // Ledger: state torn_down, with a 'created' then 'torn_down' event trail.
    let state: String = sqlx::query_scalar(
        "SELECT state FROM company_vcs_broker_workspace_clones
          WHERE company_id=$1 AND clone_workspace_slug=$2",
    )
    .bind(scope.company_id)
    .bind(&scope.clone_slug)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(state, "torn_down");
    let kinds: Vec<String> = sqlx::query_scalar(
        "SELECT kind FROM company_vcs_broker_workspace_clone_events
          WHERE company_id=$1 ORDER BY sequence",
    )
    .bind(scope.company_id)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(kinds, vec!["created".to_string(), "torn_down".to_string()]);
}

/// y5x acceptance: "concurrent clone/teardown races settled transactionally".
///
/// `deprovision_is_idempotent` proves the SEQUENTIAL case — teardown twice, one after the
/// other. That cannot reach the race, because the interesting window is two teardowns whose
/// transactions overlap. The teardown function appends its receipt with
/// `sequence = COALESCE(MAX(sequence), 0) + 1` over an events table whose primary key is
/// (company_id, clone_workspace_slug, sequence), so two writers that both read the same MAX
/// would collide on a duplicate key — a 500, not a settled transaction.
///
/// What makes it safe is that the state transition is an `UPDATE ... WHERE state IN
/// ('created','reconciliation_required')`, which takes the row lock before either writer
/// reaches the sequence computation. The second transaction blocks there, re-evaluates
/// against the committed state, matches zero rows, and returns the idempotent no-op without
/// ever appending an event. This test pins that ordering property, so a future refactor that
/// moves the receipt append outside the row-locked path fails here rather than in production.
#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn concurrent_teardowns_settle_transactionally(pool: PgPool) {
    let (_root, vault, scope, request) =
        provisioned_clone(&pool, "clone-teardown-concurrent").await;
    let clone_root = vault.published_root().join(&scope.clone_slug);
    assert!(clone_root.exists());

    // Overlapping, not sequential: both futures are in flight across their await points, so
    // their database transactions interleave.
    let (first, second) = tokio::join!(
        super::deprovision_governed_workspace_clone(&vault, &pool, &request),
        super::deprovision_governed_workspace_clone(&vault, &pool, &request),
    );

    // Neither may fail. A duplicate-key error here is the race this test exists to catch.
    for (label, outcome) in [("first", &first), ("second", &second)] {
        assert!(
            outcome.is_ok(),
            "concurrent teardown ({label}) must settle, got: {:?}",
            outcome.as_ref().err(),
        );
    }

    assert!(!clone_root.exists(), "the published clone must be removed");
    let state: String = sqlx::query_scalar(
        "SELECT state FROM company_vcs_broker_workspace_clones
          WHERE company_id=$1 AND clone_workspace_slug=$2",
    )
    .bind(scope.company_id)
    .bind(&scope.clone_slug)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(state, "torn_down");

    // Exactly one torn_down receipt: the loser appended nothing rather than racing the
    // sequence. Duplicate or missing receipts both fail here.
    let kinds: Vec<String> = sqlx::query_scalar(
        "SELECT kind FROM company_vcs_broker_workspace_clone_events
          WHERE company_id=$1 AND clone_workspace_slug=$2 ORDER BY sequence",
    )
    .bind(scope.company_id)
    .bind(&scope.clone_slug)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        kinds,
        vec!["created".to_string(), "torn_down".to_string()],
        "a concurrent teardown must not duplicate the torn_down receipt"
    );
}

/// y5x acceptance: "a clone can be diffed and reconciled through the broker (changed-file
/// proof against the source snapshot)". A freshly provisioned clone is byte-identical to its
/// parent, and the proof must say so from the tree digests rather than from an empty list —
/// an enumeration bug that silently walked nothing would otherwise read as "no changes".
#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn diff_of_a_fresh_clone_reports_no_change(pool: PgPool) {
    let (_root, vault, scope, _request) = provisioned_clone(&pool, "clone-diff-fresh").await;

    let diff = vault
        .diff_published_workspace_clone(&scope.parent_slug, &scope.clone_slug)
        .unwrap();

    assert!(diff.is_unchanged(), "a fresh clone must match its parent");
    assert!(
        diff.changes().is_empty(),
        "unexpected: {:?}",
        diff.changes()
    );
    assert_eq!(diff.parent_digest(), diff.clone_digest());
    assert_eq!(diff.parent_slug(), scope.parent_slug);
    assert_eq!(diff.clone_slug(), scope.clone_slug);
}

/// The changed-file proof itself: one path of each kind, with the digests that make each
/// change auditable rather than merely asserted. `Removed` is produced by advancing the
/// PARENT rather than deleting from the clone, which is the realistic shape — the snapshot
/// moved on while the subagent held its isolated copy.
#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn diff_proves_added_modified_and_removed_paths(pool: PgPool) {
    let (_root, vault, scope, _request) = provisioned_clone(&pool, "clone-diff-changes").await;
    let parent_root = vault.published_root().join(&scope.parent_slug);
    let clone_root = vault.published_root().join(&scope.clone_slug);

    // Modified in the clone: same path, different bytes.
    std::fs::write(clone_root.join("file.txt"), "clone-content\n").unwrap();
    // Added in the clone.
    std::fs::write(clone_root.join("clone-only.txt"), "only-in-clone\n").unwrap();
    // Present in the parent and absent from the clone: the parent advanced.
    std::fs::write(parent_root.join("parent-only.txt"), "only-in-parent\n").unwrap();

    let diff = vault
        .diff_published_workspace_clone(&scope.parent_slug, &scope.clone_slug)
        .unwrap();

    assert!(!diff.is_unchanged());
    assert_ne!(diff.parent_digest(), diff.clone_digest());
    let observed: Vec<(&str, &str)> = diff
        .changes()
        .iter()
        .map(|change| (change.path(), change.kind().slug()))
        .collect();
    assert_eq!(
        observed,
        vec![
            ("clone-only.txt", "added"),
            ("file.txt", "modified"),
            ("parent-only.txt", "removed"),
        ],
        "changed-file proof must name every differing path, ordered by path"
    );

    // Digest presence encodes which side each change exists on.
    for change in diff.changes() {
        match change.kind() {
            WorkspaceCloneChangeKind::Added => {
                assert!(change.parent_digest().is_none(), "{}", change.path());
                assert!(change.clone_digest().is_some(), "{}", change.path());
            }
            WorkspaceCloneChangeKind::Removed => {
                assert!(change.parent_digest().is_some(), "{}", change.path());
                assert!(change.clone_digest().is_none(), "{}", change.path());
            }
            WorkspaceCloneChangeKind::Modified => {
                assert_ne!(
                    change.parent_digest(),
                    change.clone_digest(),
                    "a modified path must differ on both sides: {}",
                    change.path()
                );
            }
        }
    }
}

/// A same-length edit is the case an mtime or size comparison misses. The proof compares
/// content digests, so it must still report the modification.
#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn diff_detects_a_same_length_edit(pool: PgPool) {
    let (_root, vault, scope, _request) = provisioned_clone(&pool, "clone-diff-samelen").await;
    let clone_root = vault.published_root().join(&scope.clone_slug);
    // "parent-content\n" and "PARENT-CONTENT\n" are the same byte length.
    std::fs::write(clone_root.join("file.txt"), "PARENT-CONTENT\n").unwrap();

    let diff = vault
        .diff_published_workspace_clone(&scope.parent_slug, &scope.clone_slug)
        .unwrap();

    assert!(!diff.is_unchanged());
    assert_eq!(diff.changes().len(), 1);
    assert_eq!(diff.changes()[0].path(), "file.txt");
    assert_eq!(diff.changes()[0].kind(), WorkspaceCloneChangeKind::Modified);
}

/// The diff inherits the clone lifecycle's containment rules: an ungoverned slug never
/// reaches the filesystem, so the proof cannot be pointed at an arbitrary `published/` child.
#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn diff_refuses_ungoverned_or_identical_slugs(pool: PgPool) {
    let (_root, vault, scope, _request) = provisioned_clone(&pool, "clone-diff-guard").await;

    for (parent, clone, why) in [
        ("../escape", scope.clone_slug.as_str(), "path separator"),
        ("workspace-not-hex", scope.clone_slug.as_str(), "non-hex"),
        (scope.parent_slug.as_str(), "published", "bare name"),
    ] {
        let error = vault
            .diff_published_workspace_clone(parent, clone)
            .unwrap_err();
        assert!(error.contains("not governed"), "{why}: {error}");
    }
    let error = vault
        .diff_published_workspace_clone(&scope.parent_slug, &scope.parent_slug)
        .unwrap_err();
    assert!(error.contains("distinct"), "unexpected: {error}");
}

/// Reconciliation records a divergence and binds it to the changed-file proof. The ledger
/// has carried the `reconciliation_required` state since 20260724020000 and the transition
/// since 20260724030000, but until now nothing could set it.
#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn reconcile_records_the_divergence_and_its_proof(pool: PgPool) {
    let (_root, vault, scope, request) = provisioned_clone(&pool, "clone-reconcile-ok").await;
    let clone_root = vault.published_root().join(&scope.clone_slug);
    std::fs::write(clone_root.join("file.txt"), "diverged\n").unwrap();
    std::fs::write(clone_root.join("added.txt"), "new\n").unwrap();

    let diff = super::reconcile_governed_workspace_clone(&vault, &pool, &request)
        .await
        .unwrap();
    assert!(!diff.is_unchanged());

    let state: String = sqlx::query_scalar(
        "SELECT state FROM company_vcs_broker_workspace_clones
          WHERE company_id=$1 AND clone_workspace_slug=$2",
    )
    .bind(scope.company_id)
    .bind(&scope.clone_slug)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(state, "reconciliation_required");

    let (kinds, evidence): (Vec<String>, serde_json::Value) = {
        let rows: Vec<(String, serde_json::Value)> = sqlx::query_as(
            "SELECT kind, evidence FROM company_vcs_broker_workspace_clone_events
              WHERE company_id=$1 AND clone_workspace_slug=$2 ORDER BY sequence",
        )
        .bind(scope.company_id)
        .bind(&scope.clone_slug)
        .fetch_all(&pool)
        .await
        .unwrap();
        let last = rows.last().unwrap().1.clone();
        (rows.into_iter().map(|row| row.0).collect(), last)
    };
    assert_eq!(
        kinds,
        vec!["created".to_string(), "reconciliation_required".to_string()]
    );
    // The receipt carries the digests, not just a path list: that is what makes the claim
    // bindable to the snapshot it was taken against.
    assert_eq!(evidence["parent_digest"], diff.parent_digest());
    assert_eq!(evidence["clone_digest"], diff.clone_digest());
    assert_eq!(evidence["changes"]["added"], 1);
    assert_eq!(evidence["changes"]["modified"], 1);
    assert_eq!(evidence["changes"]["removed"], 0);
    assert_eq!(evidence["changes"]["truncated"], false);
}

/// An unchanged clone has nothing to reconcile. Moving the state machine anyway would
/// advance it on no evidence, so this is a no-op rather than an error or a transition.
#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn reconcile_of_an_unchanged_clone_is_a_no_op(pool: PgPool) {
    let (_root, vault, scope, request) = provisioned_clone(&pool, "clone-reconcile-noop").await;

    let diff = super::reconcile_governed_workspace_clone(&vault, &pool, &request)
        .await
        .unwrap();
    assert!(diff.is_unchanged());

    let state: String = sqlx::query_scalar(
        "SELECT state FROM company_vcs_broker_workspace_clones
          WHERE company_id=$1 AND clone_workspace_slug=$2",
    )
    .bind(scope.company_id)
    .bind(&scope.clone_slug)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(state, "created", "an identical clone must not transition");
    let kinds: Vec<String> = sqlx::query_scalar(
        "SELECT kind FROM company_vcs_broker_workspace_clone_events
          WHERE company_id=$1 AND clone_workspace_slug=$2 ORDER BY sequence",
    )
    .bind(scope.company_id)
    .bind(&scope.clone_slug)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(kinds, vec!["created".to_string()]);
}

/// A retried reconciliation of the SAME divergence is idempotent — one receipt, not two.
/// Keyed on the digest pair rather than on the row state, because the row carries only the
/// state and cannot tell one divergence from another.
#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn reconcile_is_idempotent_for_the_same_divergence(pool: PgPool) {
    let (_root, vault, scope, request) = provisioned_clone(&pool, "clone-reconcile-idem").await;
    let clone_root = vault.published_root().join(&scope.clone_slug);
    std::fs::write(clone_root.join("file.txt"), "diverged\n").unwrap();

    super::reconcile_governed_workspace_clone(&vault, &pool, &request)
        .await
        .unwrap();
    super::reconcile_governed_workspace_clone(&vault, &pool, &request)
        .await
        .expect("retrying the same divergence must be a no-op");

    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_vcs_broker_workspace_clone_events
          WHERE company_id=$1 AND clone_workspace_slug=$2
            AND kind='reconciliation_required'",
    )
    .bind(scope.company_id)
    .bind(&scope.clone_slug)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(count, 1, "a retry must not append a second receipt");
}

/// A SECOND, different divergence on an already-reconciling clone fails closed. The state
/// machine has one `reconciliation_required` state, so appending another proof would leave
/// two receipts disagreeing about which divergence the state refers to.
#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn a_second_distinct_divergence_is_refused(pool: PgPool) {
    let (_root, vault, scope, request) = provisioned_clone(&pool, "clone-reconcile-second").await;
    let clone_root = vault.published_root().join(&scope.clone_slug);
    std::fs::write(clone_root.join("file.txt"), "diverged-once\n").unwrap();
    super::reconcile_governed_workspace_clone(&vault, &pool, &request)
        .await
        .unwrap();

    // The clone moves again: a genuinely different divergence.
    std::fs::write(clone_root.join("file.txt"), "diverged-twice\n").unwrap();
    let error = super::reconcile_governed_workspace_clone(&vault, &pool, &request)
        .await
        .unwrap_err();
    assert!(
        error.contains("different recorded divergence"),
        "unexpected: {error}"
    );

    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_vcs_broker_workspace_clone_events
          WHERE company_id=$1 AND clone_workspace_slug=$2
            AND kind='reconciliation_required'",
    )
    .bind(scope.company_id)
    .bind(&scope.clone_slug)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(count, 1, "the first proof must survive intact");
}

/// Reconciliation reasserts the clone's own scoped capability, like every other mutation in
/// this lifecycle. An unissued capability is refused before the ledger moves.
#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn reconcile_without_capability_is_refused(pool: PgPool) {
    let (_root, vault, scope, mut request) =
        provisioned_clone(&pool, "clone-reconcile-nocap").await;
    let clone_root = vault.published_root().join(&scope.clone_slug);
    std::fs::write(clone_root.join("file.txt"), "diverged\n").unwrap();
    request.capability_hash = "e".repeat(64);

    let error = super::reconcile_governed_workspace_clone(&vault, &pool, &request)
        .await
        .unwrap_err();
    assert!(error.contains("capability"), "unexpected: {error}");

    let state: String = sqlx::query_scalar(
        "SELECT state FROM company_vcs_broker_workspace_clones
          WHERE company_id=$1 AND clone_workspace_slug=$2",
    )
    .bind(scope.company_id)
    .bind(&scope.clone_slug)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(state, "created");
}

/// Diverge a clone and record the divergence, returning the proof digests the apply needs.
async fn diverged_and_reconciled(
    pool: &PgPool,
    marker: &str,
) -> (
    tempfile::TempDir,
    VcsBrokerVault,
    CloneLedgerScope,
    super::VcsBrokerCloneRequest,
    String,
    String,
) {
    let (root, vault, scope, request) = provisioned_clone(pool, marker).await;
    let clone_root = vault.published_root().join(&scope.clone_slug);
    std::fs::write(clone_root.join("file.txt"), "clone-wins\n").unwrap();
    std::fs::write(clone_root.join("added.txt"), "from-clone\n").unwrap();
    let diff = super::reconcile_governed_workspace_clone(&vault, pool, &request)
        .await
        .unwrap();
    let parent_digest = diff.parent_digest().to_string();
    let clone_digest = diff.clone_digest().to_string();
    (root, vault, scope, request, parent_digest, clone_digest)
}

/// The apply half: the parent snapshot is fast-forwarded to the clone's content atomically,
/// and the ledger records `reconciled` — distinct from `torn_down`, where the clone was
/// discarded and the parent never moved.
#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn apply_fast_forwards_the_parent_and_records_reconciled(pool: PgPool) {
    let (_root, vault, scope, request, parent_digest, clone_digest) =
        diverged_and_reconciled(&pool, "clone-apply-ok").await;
    let parent_root = vault.published_root().join(&scope.parent_slug);

    let outcome = super::apply_governed_workspace_clone_reconciliation(
        &vault,
        &pool,
        &request,
        &parent_digest,
        &clone_digest,
    )
    .await
    .unwrap();
    assert_eq!(
        outcome,
        super::WorkspaceCloneApplyOutcome::Applied {
            previous_parent_digest: parent_digest.clone(),
            applied_digest: clone_digest.clone(),
        }
    );

    // Filesystem: the parent now holds the clone's content, and the staged tree is gone.
    assert_eq!(
        std::fs::read_to_string(parent_root.join("file.txt")).unwrap(),
        "clone-wins\n"
    );
    assert_eq!(
        std::fs::read_to_string(parent_root.join("added.txt")).unwrap(),
        "from-clone\n"
    );
    assert!(
        !vault
            .published_root()
            .join(format!(".reconcile-{}", scope.parent_slug))
            .exists(),
        "the superseded parent must be cleaned up"
    );
    // The clone is untouched: it is still a live published artifact with its own ledger row.
    assert!(vault.published_root().join(&scope.clone_slug).exists());

    let state: String = sqlx::query_scalar(
        "SELECT state FROM company_vcs_broker_workspace_clones
          WHERE company_id=$1 AND clone_workspace_slug=$2",
    )
    .bind(scope.company_id)
    .bind(&scope.clone_slug)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(state, "reconciled");
    let kinds: Vec<String> = sqlx::query_scalar(
        "SELECT kind FROM company_vcs_broker_workspace_clone_events
          WHERE company_id=$1 AND clone_workspace_slug=$2 ORDER BY sequence",
    )
    .bind(scope.company_id)
    .bind(&scope.clone_slug)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        kinds,
        vec![
            "created".to_string(),
            "reconciliation_required".to_string(),
            "reconciled".to_string()
        ]
    );
}

/// The recorded divergence describes one exact pair of trees. If the parent moved after the
/// proof was taken, applying it would silently discard whatever arrived in between, so the
/// digest precondition refuses and the parent keeps the newer content.
#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn apply_refuses_when_the_parent_moved_since_the_proof(pool: PgPool) {
    let (_root, vault, scope, request, parent_digest, clone_digest) =
        diverged_and_reconciled(&pool, "clone-apply-moved").await;
    let parent_root = vault.published_root().join(&scope.parent_slug);
    // Someone else advanced the parent after the divergence was recorded.
    std::fs::write(parent_root.join("independent.txt"), "arrived-later\n").unwrap();

    let error = super::apply_governed_workspace_clone_reconciliation(
        &vault,
        &pool,
        &request,
        &parent_digest,
        &clone_digest,
    )
    .await
    .unwrap_err();
    assert!(
        error.contains("parent snapshot moved"),
        "unexpected: {error}"
    );

    // The independent write survives and the clone's content was NOT applied.
    assert_eq!(
        std::fs::read_to_string(parent_root.join("independent.txt")).unwrap(),
        "arrived-later\n"
    );
    assert_eq!(
        std::fs::read_to_string(parent_root.join("file.txt")).unwrap(),
        "parent-content\n"
    );
    let state: String = sqlx::query_scalar(
        "SELECT state FROM company_vcs_broker_workspace_clones
          WHERE company_id=$1 AND clone_workspace_slug=$2",
    )
    .bind(scope.company_id)
    .bind(&scope.clone_slug)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(state, "reconciliation_required");
}

/// Crash recovery. The swap lands before the ledger write, so a crash in between leaves the
/// parent already holding the clone's content. A retry must detect that by digest and
/// complete the receipt rather than refusing or swapping twice.
#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn apply_retry_after_the_swap_is_idempotent(pool: PgPool) {
    let (_root, vault, scope, request, parent_digest, clone_digest) =
        diverged_and_reconciled(&pool, "clone-apply-retry").await;

    super::apply_governed_workspace_clone_reconciliation(
        &vault,
        &pool,
        &request,
        &parent_digest,
        &clone_digest,
    )
    .await
    .unwrap();
    let outcome = super::apply_governed_workspace_clone_reconciliation(
        &vault,
        &pool,
        &request,
        &parent_digest,
        &clone_digest,
    )
    .await
    .expect("a retry must complete rather than refuse");
    assert_eq!(outcome, super::WorkspaceCloneApplyOutcome::AlreadyApplied);

    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_vcs_broker_workspace_clone_events
          WHERE company_id=$1 AND clone_workspace_slug=$2 AND kind='reconciled'",
    )
    .bind(scope.company_id)
    .bind(&scope.clone_slug)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(count, 1, "a retry must not append a second receipt");
}

/// The apply is filesystem-first so the ledger can never claim content that did not land.
/// That ordering is only safe because authorization happens BEFORE the swap: without the
/// pre-check, an apply for a divergence nobody recorded would swap the parent and only then
/// be refused, leaving the parent changed with no receipt.
#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn apply_without_a_recorded_divergence_never_touches_the_filesystem(pool: PgPool) {
    let (_root, vault, scope, request) = provisioned_clone(&pool, "clone-apply-unproven").await;
    let parent_root = vault.published_root().join(&scope.parent_slug);
    let clone_root = vault.published_root().join(&scope.clone_slug);
    // Diverge, but deliberately do NOT reconcile: there is no recorded proof.
    std::fs::write(clone_root.join("file.txt"), "never-proven\n").unwrap();
    let diff = vault
        .diff_published_workspace_clone(&scope.parent_slug, &scope.clone_slug)
        .unwrap();

    let error = super::apply_governed_workspace_clone_reconciliation(
        &vault,
        &pool,
        &request,
        diff.parent_digest(),
        diff.clone_digest(),
    )
    .await
    .unwrap_err();
    assert!(
        error.contains("no matching recorded divergence"),
        "unexpected: {error}"
    );

    // The parent is untouched and no staged tree was left behind.
    assert_eq!(
        std::fs::read_to_string(parent_root.join("file.txt")).unwrap(),
        "parent-content\n"
    );
    assert!(!vault
        .published_root()
        .join(format!(".reconcile-{}", scope.parent_slug))
        .exists());
    let state: String = sqlx::query_scalar(
        "SELECT state FROM company_vcs_broker_workspace_clones
          WHERE company_id=$1 AND clone_workspace_slug=$2",
    )
    .bind(scope.company_id)
    .bind(&scope.clone_slug)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(state, "created");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn deprovision_without_capability_is_refused(pool: PgPool) {
    let (_root, vault, scope, mut request) = provisioned_clone(&pool, "clone-teardown-nocap").await;
    // A capability hash that was never issued -> teardown refused, before any
    // mutation.
    request.capability_hash = "d".repeat(64);
    let error = super::deprovision_governed_workspace_clone(&vault, &pool, &request)
        .await
        .unwrap_err();
    assert!(error.contains("capability"), "unexpected error: {error}");
    // Nothing changed: the clone is still published and the ledger 'created'.
    assert!(vault.published_root().join(&scope.clone_slug).exists());
    let state: String = sqlx::query_scalar(
        "SELECT state FROM company_vcs_broker_workspace_clones
          WHERE company_id=$1 AND clone_workspace_slug=$2",
    )
    .bind(scope.company_id)
    .bind(&scope.clone_slug)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(state, "created");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn deprovision_is_idempotent(pool: PgPool) {
    let (_root, vault, scope, request) = provisioned_clone(&pool, "clone-teardown-idem").await;
    super::deprovision_governed_workspace_clone(&vault, &pool, &request)
        .await
        .unwrap();
    // A second teardown is a no-op: no error, still torn_down, one torn_down
    // event (no duplicate receipt).
    super::deprovision_governed_workspace_clone(&vault, &pool, &request)
        .await
        .unwrap();
    let state: String = sqlx::query_scalar(
        "SELECT state FROM company_vcs_broker_workspace_clones
          WHERE company_id=$1 AND clone_workspace_slug=$2",
    )
    .bind(scope.company_id)
    .bind(&scope.clone_slug)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(state, "torn_down");
    let torn: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM company_vcs_broker_workspace_clone_events
          WHERE company_id=$1 AND kind='torn_down'",
    )
    .bind(scope.company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(torn, 1);
}
