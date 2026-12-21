//! Refuse to apply a migration the rest of the world cannot see.
//!
//! Why this exists (bead hsm-vmuz). Auto-migration is a WRITE to shared state
//! performed from unshared source. Any lane can start a console with
//! `HSM_COMPANY_OS_AUTO_MIGRATE=1` from its own working tree and apply a
//! migration that exists only on that disk. The database is a one-way ratchet:
//! once a migration is applied, `sqlx` refuses to start any binary whose
//! embedded set lacks it, so the blast radius is every other lane plus main.
//!
//! Observed 2026-08-06, fifteen minutes after hsm-q9sc was fixed and verified:
//! one lane applied `20260806150000` (untracked, on disk only) and
//! `20260806160000` (committed but unpushed) to the shared live database, and
//! a binary built from main stopped starting again.
//!
//! What does NOT fix it: telling people to commit before migrating. That is the
//! same discipline assumption that produced hsm-nc6j, hsm-q9sc and hsm-i75c,
//! and it has failed every time.
//!
//! So the binary checks every migration it serves or is about to apply against
//! `origin/main`. A clean binary must be able to reproduce every applied row;
//! otherwise it cannot safely serve the database even when auto-migration is
//! disabled.
//!
//! Release images prove their migration set against a fetched canonical
//! origin/main and release commit during Docker build. The resulting manifest
//! is embedded in the binary and matched against SQLx's embedded checksums at
//! runtime, so production needs neither a checkout nor an unpublished override.
//! Development binaries continue checking the compile-time source tree.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::runtime_policy::is_production_app_env;

/// The migration directory `sqlx::migrate!` embedded, resolved at compile time.
const RELEASE_MANIFEST: &[u8] =
    include_bytes!(concat!(env!("OUT_DIR"), "/migration-release-manifest"));

const SOURCE_MIGRATIONS_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../migrations");

/// Names the specific versions an operator has authorized to apply unpublished.
///
/// Deliberately a version list and not a boolean: a blanket "off" switch is the
/// thing that gets exported once in a shell profile and disables the guard
/// forever. Naming each version keeps the escape hatch auditable and greppable.
const ALLOWLIST_ENV: &str = "HSM_COMPANY_OS_ALLOW_UNPUBLISHED_MIGRATIONS";

/// Why a pending migration is not safe to apply to shared state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnpublishedReason {
    /// No blob for this file exists in `origin/main`.
    NotCommitted,
    /// A blob exists in `origin/main` but the local file differs from it.
    ModifiedLocally,
    /// The repository has an `origin` remote whose `main` is not known here.
    OriginMainUnknown,
    /// The compile-time source directory is unavailable at runtime.
    SourceDirectoryUnavailable,
    /// A pending embedded migration no longer has a readable source file.
    SourceMigrationUnavailable,
    /// The source directory is present but is not inside a Git repository.
    SourceNotInRepository,
    /// The repository has no `origin` remote to prove publication against.
    OriginRemoteMissing,
    /// The image manifest does not match this binary's embedded migration set.
    ReleaseManifestInvalid,
}

impl UnpublishedReason {
    fn explain(self) -> &'static str {
        match self {
            Self::NotCommitted => "is not committed and pushed to origin/main",
            Self::ModifiedLocally => "differs from the copy on origin/main",
            Self::OriginMainUnknown => {
                "cannot be checked because origin/main is unknown here (run `git fetch origin`)"
            }
            Self::SourceDirectoryUnavailable => {
                "cannot be checked because the compile-time migrations directory is unavailable"
            }
            Self::SourceMigrationUnavailable => {
                "cannot be checked because its compile-time source file is unavailable"
            }
            Self::SourceNotInRepository => {
                "cannot be checked because the migrations directory is not in a Git repository"
            }
            Self::ReleaseManifestInvalid => {
                "does not match the verified release manifest embedded in this binary"
            }
            Self::OriginRemoteMissing => {
                "cannot be checked because the source repository has no origin remote"
            }
        }
    }
}

/// A migration that is pending against this database and not published.
#[derive(Debug, Clone)]
pub struct UnpublishedMigration {
    pub version: i64,
    pub file: String,
    pub reason: UnpublishedReason,
}

/// Publication for the selected immutable profile; canonical rules are unchanged.
pub(crate) async fn verify_selected_profile(
    profile: &crate::migration_profile::ResolvedMigrationProfile,
) -> anyhow::Result<()> {
    tokio::time::timeout(std::time::Duration::from_secs(60), async {
        if profile.kind == crate::migration_profile::MigrationProfile::Legacy493 {
            return crate::migration_profile_provenance::verify(profile).await;
        }
        let versions = profile.migrations().map(|m| m.version).collect();
        let blocked = classify_runtime_async(&versions).await;
        anyhow::ensure!(blocked.is_empty(), "{}", refusal_message(&blocked));
        Ok(())
    })
    .await
    .map_err(|_| {
        anyhow::anyhow!("source publication verification exceeded its 60-second startup budget")
    })?
}

/// Classify pending migrations against the compile-time source tree.
///
/// Returns the pending versions that must not be applied. An empty vector means
/// everything pending is published or every pending version was explicitly
/// allowlisted. Uncheckable provenance is a refusal, not a success.
pub fn unpublished_pending(pending: &BTreeSet<i64>) -> Vec<UnpublishedMigration> {
    classify_runtime(pending)
}

/// Classify migrations already present in the database against the exact
/// source tree embedded in this binary. A binary that cannot name and verify
/// every applied migration is not allowed to serve that database: SQLx's
/// one-way migration ledger makes the resulting split-brain effectively
/// irreversible without the original artifact.
pub fn unpublished_applied(applied: &BTreeSet<i64>) -> Vec<UnpublishedMigration> {
    classify_runtime(applied)
}

async fn classify_runtime_async(versions: &BTreeSet<i64>) -> Vec<UnpublishedMigration> {
    if !RELEASE_MANIFEST.is_empty() {
        let migrator = sqlx::migrate!("../../migrations");
        let embedded = migrator.iter().map(|m| (m.version, m.checksum.as_ref()));
        return classify_release_manifest(RELEASE_MANIFEST, versions, embedded);
    }
    let allowed = allowlist_from_env(std::env::var(ALLOWLIST_ENV).ok().as_deref());
    classify_in_async(Path::new(SOURCE_MIGRATIONS_DIR), versions, &allowed).await
}

fn classify_runtime(versions: &BTreeSet<i64>) -> Vec<UnpublishedMigration> {
    if !RELEASE_MANIFEST.is_empty() {
        let migrator = sqlx::migrate!("../../migrations");
        let embedded = migrator.iter().map(|m| (m.version, m.checksum.as_ref()));
        return classify_release_manifest(RELEASE_MANIFEST, versions, embedded);
    }
    let allowed = allowlist_from_env(std::env::var(ALLOWLIST_ENV).ok().as_deref());
    classify_in(Path::new(SOURCE_MIGRATIONS_DIR), versions, &allowed)
}

/// A release manifest is trusted only because the image build verified it and
/// embedded it into this executable. Never load an operator-supplied runtime
/// manifest: that would turn a publication claim into its own authorization.
fn classify_release_manifest<'a>(
    manifest: &[u8],
    versions: &BTreeSet<i64>,
    embedded: impl Iterator<Item = (i64, &'a [u8])>,
) -> Vec<UnpublishedMigration> {
    use std::collections::BTreeMap;
    let valid = (|| -> Option<()> {
        let mut lines = std::str::from_utf8(manifest).ok()?.lines();
        if lines.next()? != "hsm.company_os.migration_release.v1" {
            return None;
        }
        for label in ["release_commit", "published_main"] {
            let (key, commit) = lines.next()?.split_once('\t')?;
            if key != label
                || commit.len() != 40
                || !commit
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            {
                return None;
            }
        }
        let mut declared = BTreeMap::new();
        for line in lines {
            let fields: Vec<_> = line.split('\t').collect();
            if fields.len() != 4 || fields[0] != "migration" {
                return None;
            }
            let version: i64 = fields[1].parse().ok()?;
            if version_of(fields[2]) != Some(version)
                || !fields[2].ends_with(".sql")
                || fields[2].contains('/')
            {
                return None;
            }
            if declared.insert(version, fields[3]).is_some() {
                return None;
            }
        }
        let actual: BTreeMap<_, _> = embedded
            .map(|(version, checksum)| {
                (
                    version,
                    checksum
                        .iter()
                        .map(|b| format!("{b:02x}"))
                        .collect::<String>(),
                )
            })
            .collect();
        if declared.is_empty()
            || declared.len() != actual.len()
            || !versions.iter().all(|v| actual.contains_key(v))
        {
            return None;
        }
        for (version, checksum) in actual {
            if declared.get(&version).copied() != Some(checksum.as_str()) {
                return None;
            }
        }
        Some(())
    })();
    if valid.is_some() {
        Vec::new()
    } else {
        unavailable_versions(versions, UnpublishedReason::ReleaseManifestInvalid)
    }
}

/// Render the refusal an operator sees, naming each migration and the way out.
pub fn refusal_message(blocked: &[UnpublishedMigration]) -> String {
    let mut out = String::from(
        "refusing to start the Company OS database lane: an applied or pending migration is not \
         reproducible from origin/main, and the database only ratchets forward.\n",
    );
    for m in blocked {
        out.push_str(&format!("  - {} ({})\n", m.file, m.reason.explain()));
    }
    let versions = blocked
        .iter()
        .map(|m| m.version.to_string())
        .collect::<Vec<_>>()
        .join(",");
    out.push_str(&format!(
        "\nPublish them (commit and push to origin/main). HSM_COMPANY_OS_AUTO_MIGRATE=0 only skips \
         applying pending migrations; it does not bypass this provenance check. If this database \
         is genuinely private to you, authorize these exact versions:\n  {ALLOWLIST_ENV}={versions}\n"
    ));
    if is_production_app_env() {
        out.push_str(&format!(
            "note: {ALLOWLIST_ENV} is ignored in production posture \
             (APP_ENV/RUST_ENV/HSM_ENV is production/prod); publish the migrations instead.\n"
        ));
    }
    out
}

fn allowlist_from_env(raw: Option<&str>) -> BTreeSet<i64> {
    // Production posture never honors the escape hatch: an unpublished-migration
    // allowlist is a private-database affordance, and APP_ENV/RUST_ENV/HSM_ENV
    // naming production means the database is shared. Fail closed.
    if is_production_app_env() {
        return BTreeSet::new();
    }
    raw.unwrap_or_default()
        .split(',')
        .filter_map(|piece| piece.trim().parse::<i64>().ok())
        .collect()
}

/// Version prefix of a migration filename: `20260806150000__name.sql` -> version.
fn version_of(file_name: &str) -> Option<i64> {
    file_name.split("__").next()?.parse::<i64>().ok()
}

fn local_inventory(
    migrations_dir: &Path,
    pending: &BTreeSet<i64>,
    allowed: &BTreeSet<i64>,
) -> (Vec<(i64, PathBuf)>, Vec<UnpublishedMigration>) {
    let to_check: BTreeSet<i64> = pending.difference(allowed).copied().collect();
    if to_check.is_empty() {
        return (Vec::new(), Vec::new());
    }
    if !migrations_dir.is_dir() {
        return (
            Vec::new(),
            unavailable_versions(&to_check, UnpublishedReason::SourceDirectoryUnavailable),
        );
    }

    // Files on disk for the versions we care about.
    let mut local: Vec<(i64, PathBuf)> = Vec::new();
    let Ok(entries) = std::fs::read_dir(migrations_dir) else {
        return (
            Vec::new(),
            unavailable_versions(&to_check, UnpublishedReason::SourceDirectoryUnavailable),
        );
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if !name.ends_with(".sql") {
            continue;
        }
        if let Some(version) = version_of(&name) {
            if to_check.contains(&version) {
                local.push((version, entry.path()));
            }
        }
    }
    local.sort();

    let found: BTreeSet<i64> = local.iter().map(|(version, _)| *version).collect();
    let missing: BTreeSet<i64> = to_check.difference(&found).copied().collect();
    let blocked = unavailable_versions(&missing, UnpublishedReason::SourceMigrationUnavailable);
    (local, blocked)
}

fn compare_local(
    version: i64,
    file: String,
    published_sha: Option<&str>,
    local_sha: Option<&str>,
) -> Option<UnpublishedMigration> {
    let reason = match published_sha {
        None => UnpublishedReason::NotCommitted,
        Some(sha) if Some(sha) != local_sha => UnpublishedReason::ModifiedLocally,
        Some(_) => return None,
    };
    Some(UnpublishedMigration {
        version,
        file,
        reason,
    })
}

fn classify_in(
    migrations_dir: &Path,
    pending: &BTreeSet<i64>,
    allowed: &BTreeSet<i64>,
) -> Vec<UnpublishedMigration> {
    let (local, mut blocked) = local_inventory(migrations_dir, pending, allowed);
    if local.is_empty() {
        return blocked;
    }

    let Some(root) = repo_root(migrations_dir) else {
        blocked.extend(unavailable_local(
            local,
            UnpublishedReason::SourceNotInRepository,
        ));
        return blocked;
    };
    if !has_origin_remote(&root) {
        blocked.extend(unavailable_local(
            local,
            UnpublishedReason::OriginRemoteMissing,
        ));
        return blocked;
    }

    let published = match published_blobs(&root, migrations_dir) {
        Some(blobs) => blobs,
        None => {
            // origin exists but origin/main is unknown: refuse rather than
            // silently treat an unfetched tree as fully published.
            blocked.extend(unavailable_local(
                local,
                UnpublishedReason::OriginMainUnknown,
            ));
            return blocked;
        }
    };

    for (version, path) in local {
        let name = file_name_of(&path);
        let published_sha = published
            .iter()
            .find(|(n, _)| n == &name)
            .map(|(_, sha)| sha.as_str());
        let local_sha = if published_sha.is_some() {
            hash_object(&root, &path)
        } else {
            None
        };
        if let Some(refusal) = compare_local(version, name, published_sha, local_sha.as_deref()) {
            blocked.push(refusal);
        }
    }
    blocked
}

async fn classify_in_async(
    migrations_dir: &Path,
    pending: &BTreeSet<i64>,
    allowed: &BTreeSet<i64>,
) -> Vec<UnpublishedMigration> {
    let (local, mut blocked) = local_inventory(migrations_dir, pending, allowed);
    if local.is_empty() {
        return blocked;
    }

    let Some(root) = repo_root_async(migrations_dir).await else {
        blocked.extend(unavailable_local(
            local,
            UnpublishedReason::SourceNotInRepository,
        ));
        return blocked;
    };
    if !has_origin_remote_async(&root).await {
        blocked.extend(unavailable_local(
            local,
            UnpublishedReason::OriginRemoteMissing,
        ));
        return blocked;
    }

    let published = match published_blobs_async(&root, migrations_dir).await {
        Some(blobs) => blobs,
        None => {
            // origin exists but origin/main is unknown: refuse rather than
            // silently treat an unfetched tree as fully published.
            blocked.extend(unavailable_local(
                local,
                UnpublishedReason::OriginMainUnknown,
            ));
            return blocked;
        }
    };

    for (version, path) in local {
        let name = file_name_of(&path);
        let published_sha = published
            .iter()
            .find(|(n, _)| n == &name)
            .map(|(_, sha)| sha.as_str());
        let local_sha = if published_sha.is_some() {
            git_async(&root, &["hash-object", &path.to_string_lossy()]).await
        } else {
            None
        };
        if let Some(refusal) = compare_local(version, name, published_sha, local_sha.as_deref()) {
            blocked.push(refusal);
        }
    }
    blocked
}

fn unavailable_versions(
    versions: &BTreeSet<i64>,
    reason: UnpublishedReason,
) -> Vec<UnpublishedMigration> {
    versions
        .iter()
        .map(|version| UnpublishedMigration {
            version: *version,
            file: format!("migration version {version}"),
            reason,
        })
        .collect()
}

fn unavailable_local(
    local: Vec<(i64, PathBuf)>,
    reason: UnpublishedReason,
) -> Vec<UnpublishedMigration> {
    local
        .into_iter()
        .map(|(version, path)| UnpublishedMigration {
            version,
            file: file_name_of(&path),
            reason,
        })
        .collect()
}

fn file_name_of(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into()
}

fn git(root: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn repo_root(dir: &Path) -> Option<PathBuf> {
    // `-C` needs an existing directory; migrations_dir is checked by the caller.
    git(dir, &["rev-parse", "--show-toplevel"]).map(PathBuf::from)
}

fn has_origin_remote(root: &Path) -> bool {
    git(root, &["remote"])
        .map(|remotes| remotes.lines().any(|r| r.trim() == "origin"))
        .unwrap_or(false)
}

/// `(file name, blob sha)` for every migration on `origin/main`, or `None` when
/// that ref is unknown.
fn published_directory(root: &Path, migrations_dir: &Path) -> String {
    migrations_dir
        .strip_prefix(root)
        .ok()
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_else(|| "migrations".to_string())
}

fn parse_published_blobs(listing: &str) -> Vec<(String, String)> {
    listing
        .lines()
        .filter_map(|line| {
            let (meta, path) = line.split_once('\t')?;
            let sha = meta.split_whitespace().nth(2)?;
            let name = Path::new(path).file_name()?.to_string_lossy().to_string();
            Some((name, sha.to_string()))
        })
        .collect()
}

fn published_blobs(root: &Path, migrations_dir: &Path) -> Option<Vec<(String, String)>> {
    git(root, &["rev-parse", "--verify", "--quiet", "origin/main"])?;
    let rel = published_directory(root, migrations_dir);
    let listing = git(root, &["ls-tree", "origin/main", "--", &format!("{rel}/")])?;
    Some(parse_published_blobs(&listing))
}

async fn git_async(root: &Path, args: &[&str]) -> Option<String> {
    let out = crate::provenance_git::output(root, args).await.ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

async fn repo_root_async(dir: &Path) -> Option<PathBuf> {
    // `-C` needs an existing directory; migrations_dir is checked by the caller.
    git_async(dir, &["rev-parse", "--show-toplevel"])
        .await
        .map(PathBuf::from)
}

async fn has_origin_remote_async(root: &Path) -> bool {
    git_async(root, &["remote"])
        .await
        .map(|remotes| remotes.lines().any(|r| r.trim() == "origin"))
        .unwrap_or(false)
}

/// `(file name, blob sha)` for every migration on `origin/main`, or `None` when
/// that ref is unknown.
async fn published_blobs_async(
    root: &Path,
    migrations_dir: &Path,
) -> Option<Vec<(String, String)>> {
    git_async(root, &["rev-parse", "--verify", "--quiet", "origin/main"]).await?;
    let rel = published_directory(root, migrations_dir);
    let listing = git_async(root, &["ls-tree", "origin/main", "--", &format!("{rel}/")]).await?;
    Some(parse_published_blobs(&listing))
}

fn hash_object(root: &Path, path: &Path) -> Option<String> {
    git(root, &["hash-object", &path.to_string_lossy()])
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Repo {
        dir: PathBuf,
    }

    impl Repo {
        /// A repository with an `origin` remote and a real `origin/main` ref,
        /// built without a network by writing the remote-tracking ref directly.
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("hsm-vmuz-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(dir.join("migrations")).unwrap();
            let repo = Repo { dir };
            repo.git(&["init", "--quiet", "--initial-branch=main"]);
            repo.git(&["config", "user.email", "t@example.com"]);
            repo.git(&["config", "user.name", "t"]);
            repo.git(&["remote", "add", "origin", "https://example.invalid/r.git"]);
            repo
        }

        fn git(&self, args: &[&str]) -> String {
            let out = Command::new("git")
                .arg("-C")
                .arg(&self.dir)
                .args(args)
                .output()
                .unwrap();
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        }

        fn write(&self, name: &str, body: &str) {
            std::fs::write(self.dir.join("migrations").join(name), body).unwrap();
        }

        /// Commit everything and point `origin/main` at the result.
        fn publish(&self) {
            self.git(&["add", "-A"]);
            self.git(&["commit", "--quiet", "-m", "m"]);
            let head = self.git(&["rev-parse", "HEAD"]);
            self.git(&["update-ref", "refs/remotes/origin/main", &head]);
        }

        /// Commit without advancing `origin/main` — the "unpushed" case.
        fn commit_only(&self) {
            self.git(&["add", "-A"]);
            self.git(&["commit", "--quiet", "-m", "local"]);
        }

        fn migrations(&self) -> PathBuf {
            self.dir.join("migrations")
        }
    }

    impl Drop for Repo {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn versions(v: &[i64]) -> BTreeSet<i64> {
        v.iter().copied().collect()
    }

    #[test]
    fn published_migration_is_allowed() {
        let repo = Repo::new("published");
        repo.write("20260101000000__a.sql", "select 1;");
        repo.publish();

        let blocked = classify_in(
            &repo.migrations(),
            &versions(&[20260101000000]),
            &versions(&[]),
        );
        assert!(
            blocked.is_empty(),
            "published migration must apply: {blocked:?}"
        );
    }

    #[test]
    fn untracked_migration_is_refused() {
        // The exact 20260806150000 case: applied to the shared database while
        // existing only on one disk.
        let repo = Repo::new("untracked");
        repo.write("20260101000000__a.sql", "select 1;");
        repo.publish();
        repo.write("20260806150000__quality_ratchet.sql", "select 2;");

        let blocked = classify_in(
            &repo.migrations(),
            &versions(&[20260101000000, 20260806150000]),
            &versions(&[]),
        );
        assert_eq!(
            blocked.len(),
            1,
            "only the untracked one is blocked: {blocked:?}"
        );
        assert_eq!(blocked[0].version, 20260806150000);
        assert_eq!(blocked[0].reason, UnpublishedReason::NotCommitted);
    }

    #[test]
    fn committed_but_unpushed_migration_is_refused() {
        // The 20260806160000 case: committed on a feature branch, never pushed.
        let repo = Repo::new("unpushed");
        repo.write("20260101000000__a.sql", "select 1;");
        repo.publish();
        repo.write("20260806160000__agent_channel.sql", "select 2;");
        repo.commit_only();

        let blocked = classify_in(
            &repo.migrations(),
            &versions(&[20260806160000]),
            &versions(&[]),
        );
        assert_eq!(blocked.len(), 1);
        assert_eq!(blocked[0].reason, UnpublishedReason::NotCommitted);
    }

    #[test]
    fn migration_edited_after_publishing_is_refused() {
        let repo = Repo::new("edited");
        repo.write("20260101000000__a.sql", "select 1;");
        repo.publish();
        repo.write("20260101000000__a.sql", "select 1; -- local edit");

        let blocked = classify_in(
            &repo.migrations(),
            &versions(&[20260101000000]),
            &versions(&[]),
        );
        assert_eq!(blocked.len(), 1);
        assert_eq!(blocked[0].reason, UnpublishedReason::ModifiedLocally);
    }

    #[test]
    fn an_empty_version_set_has_nothing_to_classify() {
        let repo = Repo::new("applied");
        repo.write("20260101000000__a.sql", "select 1;");
        repo.publish();
        repo.write("20260806150000__untracked.sql", "select 2;");

        let blocked = classify_in(&repo.migrations(), &versions(&[]), &versions(&[]));
        assert!(
            blocked.is_empty(),
            "nothing pending means nothing to refuse"
        );
    }

    #[test]
    fn named_allowlist_entry_permits_exactly_that_version() {
        let repo = Repo::new("allowlist");
        repo.write("20260101000000__a.sql", "select 1;");
        repo.publish();
        repo.write("20260806150000__one.sql", "select 2;");
        repo.write("20260806160000__two.sql", "select 3;");

        let blocked = classify_in(
            &repo.migrations(),
            &versions(&[20260806150000, 20260806160000]),
            &versions(&[20260806150000]),
        );
        assert_eq!(
            blocked.len(),
            1,
            "only the un-allowlisted one is blocked: {blocked:?}"
        );
        assert_eq!(blocked[0].version, 20260806160000);
    }

    #[test]
    fn unfetched_origin_main_refuses_rather_than_assuming_published() {
        let repo = Repo::new("unfetched");
        repo.write("20260101000000__a.sql", "select 1;");
        repo.commit_only(); // origin remote exists, origin/main never created

        let blocked = classify_in(
            &repo.migrations(),
            &versions(&[20260101000000]),
            &versions(&[]),
        );
        assert_eq!(blocked.len(), 1);
        assert_eq!(blocked[0].reason, UnpublishedReason::OriginMainUnknown);
    }

    #[test]
    fn repository_without_an_origin_remote_is_refused() {
        let repo = Repo::new("no-origin");
        repo.git(&["remote", "remove", "origin"]);
        repo.write("20260806150000__local.sql", "select 1;");

        let blocked = classify_in(
            &repo.migrations(),
            &versions(&[20260806150000]),
            &versions(&[]),
        );
        assert_eq!(blocked.len(), 1);
        assert_eq!(blocked[0].reason, UnpublishedReason::OriginRemoteMissing);
    }

    #[test]
    fn released_artifact_without_source_is_refused() {
        let missing = std::env::temp_dir().join("hsm-vmuz-does-not-exist");
        let _ = std::fs::remove_dir_all(&missing);

        let blocked = classify_in(&missing, &versions(&[20260806150000]), &versions(&[]));
        assert_eq!(blocked.len(), 1);
        assert_eq!(
            blocked[0].reason,
            UnpublishedReason::SourceDirectoryUnavailable
        );
    }

    #[test]
    fn vendored_source_without_git_repository_is_refused() {
        let dir =
            std::env::temp_dir().join(format!("hsm-vmuz-vendored-source-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("20260806150000__vendored.sql"), "select 1;").unwrap();

        let blocked = classify_in(&dir, &versions(&[20260806150000]), &versions(&[]));
        assert_eq!(blocked.len(), 1);
        assert_eq!(blocked[0].reason, UnpublishedReason::SourceNotInRepository);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn exact_allowlist_permits_source_less_private_artifact() {
        let missing = std::env::temp_dir().join("hsm-vmuz-private-source-less");
        let _ = std::fs::remove_dir_all(&missing);

        let blocked = classify_in(
            &missing,
            &versions(&[20260806150000, 20260806160000]),
            &versions(&[20260806150000]),
        );
        assert_eq!(blocked.len(), 1);
        assert_eq!(blocked[0].version, 20260806160000);
        assert_eq!(
            blocked[0].reason,
            UnpublishedReason::SourceDirectoryUnavailable
        );
    }

    #[test]
    fn allowlist_parses_versions_and_ignores_noise() {
        assert_eq!(
            allowlist_from_env(Some("20260806150000, 20260806160000 ,junk,")),
            versions(&[20260806150000, 20260806160000])
        );
        assert!(allowlist_from_env(None).is_empty());
    }

    #[test]
    fn refusal_names_every_migration_and_the_way_out() {
        let msg = refusal_message(&[UnpublishedMigration {
            version: 20260806150000,
            file: "20260806150000__company_quality_ratchet.sql".to_string(),
            reason: UnpublishedReason::NotCommitted,
        }]);
        assert!(msg.contains("20260806150000__company_quality_ratchet.sql"));
        assert!(msg.contains("is not committed and pushed to origin/main"));
        assert!(msg.contains("HSM_COMPANY_OS_AUTO_MIGRATE=0"));
        assert!(msg.contains("HSM_COMPANY_OS_ALLOW_UNPUBLISHED_MIGRATIONS=20260806150000"));
    }

    fn release_manifest(checksum: &str) -> Vec<u8> {
        format!("hsm.company_os.migration_release.v1\nrelease_commit\t{}\npublished_main\t{}\nmigration\t20260101000000\t20260101000000__a.sql\t{checksum}\n", "a".repeat(40), "b".repeat(40)).into_bytes()
    }

    #[test]
    fn verified_release_runs_without_a_checkout_and_rejects_changed_sql() {
        let checksum = [7u8; 48];
        let manifest = release_manifest(&"07".repeat(48));
        let requested = versions(&[20260101000000]);
        assert!(classify_release_manifest(
            &manifest,
            &requested,
            [(20260101000000, checksum.as_slice())].into_iter()
        )
        .is_empty());
        let changed = [8u8; 48];
        let blocked = classify_release_manifest(
            &manifest,
            &requested,
            [(20260101000000, changed.as_slice())].into_iter(),
        );
        assert_eq!(blocked.len(), 1, "changed embedded SQL must fail closed");
        assert_eq!(blocked[0].reason, UnpublishedReason::ReleaseManifestInvalid);
    }

    #[test]
    fn release_manifest_cannot_hide_missing_or_extra_migrations() {
        let checksum = [7u8; 48];
        let manifest = release_manifest(&"07".repeat(48));
        let requested = versions(&[20260101000000]);
        assert_eq!(
            classify_release_manifest(&manifest, &requested, std::iter::empty()).len(),
            1
        );
        assert_eq!(
            classify_release_manifest(
                &manifest,
                &requested,
                [
                    (20260101000000, checksum.as_slice()),
                    (20260102000000, checksum.as_slice())
                ]
                .into_iter()
            )
            .len(),
            1
        );
        assert_eq!(
            classify_release_manifest(
                &manifest,
                &versions(&[20260102000000]),
                [(20260101000000, checksum.as_slice())].into_iter()
            )
            .len(),
            1
        );
        let duplicate = [
            manifest.as_slice(),
            b"migration\t20260101000000\t20260101000000__a.sql\t07\n",
        ]
        .concat();
        assert_eq!(
            classify_release_manifest(
                &duplicate,
                &requested,
                [(20260101000000, checksum.as_slice())].into_iter()
            )
            .len(),
            1
        );
    }

    #[test]
    fn version_prefix_parsing_matches_sqlx() {
        assert_eq!(version_of("20260806150000__a_b.sql"), Some(20260806150000));
        assert_eq!(version_of("not-a-migration.sql"), None);
    }

    #[tokio::test]
    async fn async_startup_source_classification_preserves_diagnostic_refusals() {
        let repo = Repo::new("async-source-parity");
        repo.write("1__published.sql", "SELECT 1;\n");
        repo.publish();
        let versions = BTreeSet::from([1]);
        let allowed = BTreeSet::new();
        assert!(classify_in_async(&repo.migrations(), &versions, &allowed)
            .await
            .is_empty());
        repo.write("1__published.sql", "SELECT 2;\n");
        repo.write("2__unpublished.sql", "SELECT 3;\n");
        let versions = BTreeSet::from([1, 2, 3]);
        let summarize = |rows: Vec<UnpublishedMigration>| {
            rows.into_iter()
                .map(|row| (row.version, row.reason))
                .collect::<Vec<_>>()
        };
        let asynchronous =
            summarize(classify_in_async(&repo.migrations(), &versions, &allowed).await);
        assert_eq!(
            asynchronous,
            summarize(classify_in(&repo.migrations(), &versions, &allowed))
        );
        assert_eq!(
            asynchronous,
            vec![
                (3, UnpublishedReason::SourceMigrationUnavailable),
                (1, UnpublishedReason::ModifiedLocally),
                (2, UnpublishedReason::NotCommitted),
            ]
        );
        assert!(classify_in_async(&repo.migrations(), &versions, &versions)
            .await
            .is_empty());
    }
}
