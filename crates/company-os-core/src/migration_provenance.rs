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
//! So the binary checks, for every migration it is about to APPLY, that the file
//! is reachable from `origin/main`. Applying is the irreversible half; resolving
//! an already-applied migration is not, so already-applied versions are never
//! flagged — this guard only ever blocks the ratchet from advancing.
//!
//! ## Where the check does and does not run
//!
//! The migration set is embedded by `sqlx::migrate!` from the source tree at
//! compile time, so provenance is judged against that same directory, resolved
//! from `CARGO_MANIFEST_DIR`. That gives the right answer in every case:
//!
//! | build                          | source dir at runtime | verdict          |
//! |--------------------------------|-----------------------|------------------|
//! | dev tree (the hazard)          | present, in a repo    | **enforced**     |
//! | released image (Dockerfile     | absent — `COPY` takes | skipped          |
//! | copies source without `.git`)  | no `.git`             |                  |
//! | vendored tarball, no repo      | present, not a repo   | skipped          |
//! | repo with no `origin` remote   | present, local-only   | skipped          |
//! | repo with `origin`, unfetched  | present, no ref       | **enforced**     |
//!
//! The check is done at runtime rather than stamped in at build time on purpose:
//! a build-time stamp goes stale the moment you push, and would refuse a
//! migration that is by then perfectly published until someone rebuilt.
//!
//! `sqlx::test` runs its own migrator against a throwaway database and never
//! reaches this path, so the test suite is unaffected.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The migration directory `sqlx::migrate!` embedded, resolved at compile time.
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
}

impl UnpublishedReason {
    fn explain(self) -> &'static str {
        match self {
            Self::NotCommitted => "is not committed and pushed to origin/main",
            Self::ModifiedLocally => "differs from the copy on origin/main",
            Self::OriginMainUnknown => {
                "cannot be checked because origin/main is unknown here (run `git fetch origin`)"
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

/// Classify pending migrations against the compile-time source tree.
///
/// Returns the pending versions that must not be applied. An empty vector means
/// either everything pending is published or provenance is not checkable here
/// (see the table in the module docs).
pub fn unpublished_pending(pending: &BTreeSet<i64>) -> Vec<UnpublishedMigration> {
    let allowed = allowlist_from_env(std::env::var(ALLOWLIST_ENV).ok().as_deref());
    classify_in(Path::new(SOURCE_MIGRATIONS_DIR), pending, &allowed)
}

/// Render the refusal an operator sees, naming each migration and the way out.
pub fn refusal_message(blocked: &[UnpublishedMigration]) -> String {
    let mut out = String::from(
        "refusing to auto-migrate the Company OS database: applying a migration that is not on \
         origin/main leaves every other binary — including main — unable to start, because the \
         database only ratchets forward.\n",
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
        "\nPublish them (commit and push to origin/main), or start with \
         HSM_COMPANY_OS_AUTO_MIGRATE=0 to run without migrating.\nIf this database is genuinely \
         private to you, authorize these exact versions:\n  {ALLOWLIST_ENV}={versions}\n"
    ));
    out
}

fn allowlist_from_env(raw: Option<&str>) -> BTreeSet<i64> {
    raw.unwrap_or_default()
        .split(',')
        .filter_map(|piece| piece.trim().parse::<i64>().ok())
        .collect()
}

/// Version prefix of a migration filename: `20260806150000__name.sql` -> version.
fn version_of(file_name: &str) -> Option<i64> {
    file_name.split("__").next()?.parse::<i64>().ok()
}

fn classify_in(
    migrations_dir: &Path,
    pending: &BTreeSet<i64>,
    allowed: &BTreeSet<i64>,
) -> Vec<UnpublishedMigration> {
    let to_check: BTreeSet<i64> = pending.difference(allowed).copied().collect();
    if to_check.is_empty() || !migrations_dir.is_dir() {
        return Vec::new();
    }
    let Some(root) = repo_root(migrations_dir) else {
        // Source present but not a working repository: nothing to be
        // unpublished relative to.
        return Vec::new();
    };
    if !has_origin_remote(&root) {
        return Vec::new();
    }

    // Files on disk for the versions we care about.
    let mut local: Vec<(i64, PathBuf)> = Vec::new();
    let Ok(entries) = std::fs::read_dir(migrations_dir) else {
        return Vec::new();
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

    let published = match published_blobs(&root, migrations_dir) {
        Some(blobs) => blobs,
        None => {
            // origin exists but origin/main is unknown: refuse rather than
            // silently treat an unfetched tree as fully published.
            return local
                .into_iter()
                .map(|(version, path)| UnpublishedMigration {
                    version,
                    file: file_name_of(&path),
                    reason: UnpublishedReason::OriginMainUnknown,
                })
                .collect();
        }
    };

    let mut blocked = Vec::new();
    for (version, path) in local {
        let name = file_name_of(&path);
        match published.iter().find(|(n, _)| n == &name) {
            None => blocked.push(UnpublishedMigration {
                version,
                file: name,
                reason: UnpublishedReason::NotCommitted,
            }),
            Some((_, published_sha)) => {
                if hash_object(&root, &path).as_deref() != Some(published_sha.as_str()) {
                    blocked.push(UnpublishedMigration {
                        version,
                        file: name,
                        reason: UnpublishedReason::ModifiedLocally,
                    });
                }
            }
        }
    }
    blocked
}

fn file_name_of(path: &Path) -> String {
    path.file_name().unwrap_or_default().to_string_lossy().into()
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
fn published_blobs(root: &Path, migrations_dir: &Path) -> Option<Vec<(String, String)>> {
    git(root, &["rev-parse", "--verify", "--quiet", "origin/main"])?;
    let rel = migrations_dir
        .strip_prefix(root)
        .ok()
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_else(|| "migrations".to_string());
    let listing = git(root, &["ls-tree", "origin/main", "--", &format!("{rel}/")])?;
    Some(
        listing
            .lines()
            .filter_map(|line| {
                // "100644 blob <sha>\t<path>"
                let (meta, path) = line.split_once('\t')?;
                let sha = meta.split_whitespace().nth(2)?;
                let name = Path::new(path).file_name()?.to_string_lossy().to_string();
                Some((name, sha.to_string()))
            })
            .collect(),
    )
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

        let blocked = classify_in(&repo.migrations(), &versions(&[20260101000000]), &versions(&[]));
        assert!(blocked.is_empty(), "published migration must apply: {blocked:?}");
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
        assert_eq!(blocked.len(), 1, "only the untracked one is blocked: {blocked:?}");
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

        let blocked = classify_in(&repo.migrations(), &versions(&[20260806160000]), &versions(&[]));
        assert_eq!(blocked.len(), 1);
        assert_eq!(blocked[0].reason, UnpublishedReason::NotCommitted);
    }

    #[test]
    fn migration_edited_after_publishing_is_refused() {
        let repo = Repo::new("edited");
        repo.write("20260101000000__a.sql", "select 1;");
        repo.publish();
        repo.write("20260101000000__a.sql", "select 1; -- local edit");

        let blocked = classify_in(&repo.migrations(), &versions(&[20260101000000]), &versions(&[]));
        assert_eq!(blocked.len(), 1);
        assert_eq!(blocked[0].reason, UnpublishedReason::ModifiedLocally);
    }

    #[test]
    fn already_applied_migrations_are_never_flagged() {
        // Only pending versions are passed in; an unpublished migration that is
        // already applied must not block startup, or fixing one lane's mistake
        // would wedge every other lane permanently.
        let repo = Repo::new("applied");
        repo.write("20260101000000__a.sql", "select 1;");
        repo.publish();
        repo.write("20260806150000__untracked.sql", "select 2;");

        let blocked = classify_in(&repo.migrations(), &versions(&[]), &versions(&[]));
        assert!(blocked.is_empty(), "nothing pending means nothing to refuse");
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
        assert_eq!(blocked.len(), 1, "only the un-allowlisted one is blocked: {blocked:?}");
        assert_eq!(blocked[0].version, 20260806160000);
    }

    #[test]
    fn unfetched_origin_main_refuses_rather_than_assuming_published() {
        let repo = Repo::new("unfetched");
        repo.write("20260101000000__a.sql", "select 1;");
        repo.commit_only(); // origin remote exists, origin/main never created

        let blocked = classify_in(&repo.migrations(), &versions(&[20260101000000]), &versions(&[]));
        assert_eq!(blocked.len(), 1);
        assert_eq!(blocked[0].reason, UnpublishedReason::OriginMainUnknown);
    }

    #[test]
    fn repository_without_an_origin_remote_is_not_checked() {
        // A local-only clone has nothing to be unpublished relative to.
        let repo = Repo::new("no-origin");
        repo.git(&["remote", "remove", "origin"]);
        repo.write("20260806150000__local.sql", "select 1;");

        let blocked = classify_in(&repo.migrations(), &versions(&[20260806150000]), &versions(&[]));
        assert!(blocked.is_empty(), "local-only repo must not be blocked: {blocked:?}");
    }

    #[test]
    fn released_artifact_without_source_is_not_checked() {
        // The Dockerfile COPYs source without .git, so the directory is absent
        // at runtime; a released image must still be able to migrate.
        let missing = std::env::temp_dir().join("hsm-vmuz-does-not-exist");
        let _ = std::fs::remove_dir_all(&missing);

        let blocked = classify_in(&missing, &versions(&[20260806150000]), &versions(&[]));
        assert!(blocked.is_empty());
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

    #[test]
    fn version_prefix_parsing_matches_sqlx() {
        assert_eq!(version_of("20260806150000__a_b.sql"), Some(20260806150000));
        assert_eq!(version_of("not-a-migration.sql"), None);
    }
}
