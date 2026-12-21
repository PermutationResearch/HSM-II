use super::*;

pub(super) fn run_fixture_command(root: &Path, program: &str, args: &[&str]) {
    // Pin every lookup root at the fixture's own tree. Inheriting the
    // ambient environment pointed `jj` and `git` at the developer's real
    // `$HOME` -- so the suite both read and wrote the machine's actual jj
    // configuration, and concurrent fixtures serialised on jj's shared
    // state instead of on their own temporary repositories. That surfaced
    // as `EAGAIN` on the repository-store lease under `--test-threads=4`
    // while the very same tests passed one at a time.
    let home = root.join(".hsm-fixture-home");
    std::fs::create_dir_all(&home).expect("fixture home");
    let output = std::process::Command::new(program)
        .args(args)
        .current_dir(root)
        .env("HOME", &home)
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("XDG_DATA_HOME", home.join("data"))
        .env("XDG_CACHE_HOME", home.join("cache"))
        .env("XDG_STATE_HOME", home.join("state"))
        .env("JJ_CONFIG", home.join("jj-config.toml"))
        .env("GIT_CONFIG_GLOBAL", home.join("gitconfig"))
        .env("GIT_CONFIG_SYSTEM", home.join("gitconfig-system"))
        .env("JJ_USER", "VCS Test")
        .env("JJ_EMAIL", "vcs-test@example.invalid")
        .output()
        .unwrap_or_else(|error| panic!("{program} failed to start: {error}"));
    assert!(
        output.status.success(),
        "{program} {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

pub(super) fn test_mutation_capability(
) -> crate::company_os::vcs_workspace_ledger::VcsWorkspaceMutationCapability {
    crate::company_os::vcs_workspace_ledger::VcsWorkspaceMutationCapability::from_bearer_hash(
        &"b".repeat(64),
    )
    .unwrap()
}

pub(super) async fn register_test_jj_repository(
    pool: &sqlx::PgPool,
    repository: &RepositoryIdentity,
    workspace: &WorkspaceIdentity,
    source: &Path,
) {
    use std::os::unix::fs::MetadataExt;

    let canonical_root = source.canonicalize().unwrap();
    let metadata = std::fs::symlink_metadata(&canonical_root).unwrap();
    let mut transaction = pool.begin().await.unwrap();
    sqlx::query("SET LOCAL ROLE hsm_admin")
        .execute(&mut *transaction)
        .await
        .unwrap();
    sqlx::query("SELECT company_vcs_repository_admin_register($1,$2,$3,'jujutsu',$4,$5,1)")
        .bind(repository.company_id)
        .bind(repository.repository_id)
        .bind(canonical_root.to_string_lossy().into_owned())
        .bind(i64::try_from(metadata.dev()).unwrap())
        .bind(i64::try_from(metadata.ino()).unwrap())
        .execute(&mut *transaction)
        .await
        .unwrap();
    sqlx::query(
        r#"SELECT company_vcs_workspace_admin_issue_capability(
           $1,$2,$3,1,$4,$5,$6,$7,'jujutsu',$8,now() + interval '1 hour')"#,
    )
    .bind(test_mutation_capability().as_str())
    .bind(repository.company_id)
    .bind(repository.repository_id)
    .bind(workspace.task_id)
    .bind(workspace.run_id)
    .bind(&workspace.agent_id)
    .bind(i64::try_from(workspace.generation).unwrap())
    .bind(workspace.slug())
    .execute(&mut *transaction)
    .await
    .unwrap();
    transaction.commit().await.unwrap();
}

pub(super) async fn register_test_git_repository(
    pool: &sqlx::PgPool,
    repository: &RepositoryIdentity,
    workspace: &WorkspaceIdentity,
    source: &Path,
) {
    use std::os::unix::fs::MetadataExt;

    let canonical_root = source.canonicalize().unwrap();
    let metadata = std::fs::symlink_metadata(&canonical_root).unwrap();
    let mut transaction = pool.begin().await.unwrap();
    sqlx::query("SET LOCAL ROLE hsm_admin")
        .execute(&mut *transaction)
        .await
        .unwrap();
    sqlx::query("SELECT company_vcs_repository_admin_register($1,$2,$3,'git',$4,$5,1)")
        .bind(repository.company_id)
        .bind(repository.repository_id)
        .bind(canonical_root.to_string_lossy().into_owned())
        .bind(i64::try_from(metadata.dev()).unwrap())
        .bind(i64::try_from(metadata.ino()).unwrap())
        .execute(&mut *transaction)
        .await
        .unwrap();
    sqlx::query(
        r#"SELECT company_vcs_workspace_admin_issue_capability(
           $1,$2,$3,1,$4,$5,$6,$7,'git',$8,now() + interval '1 hour')"#,
    )
    .bind(test_mutation_capability().as_str())
    .bind(repository.company_id)
    .bind(repository.repository_id)
    .bind(workspace.task_id)
    .bind(workspace.run_id)
    .bind(&workspace.agent_id)
    .bind(i64::try_from(workspace.generation).unwrap())
    .bind(workspace.slug())
    .execute(&mut *transaction)
    .await
    .unwrap();
    transaction.commit().await.unwrap();
}
