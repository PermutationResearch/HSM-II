//! Separate publication attestation for the explicitly named legacy profile.

use crate::migration_profile::{hex, ResolvedMigrationProfile};
use anyhow::{ensure, Context, Result};
use sha2::{Digest, Sha384};
use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;

const MANIFEST: &[u8] = include_bytes!(concat!(
    env!("OUT_DIR"),
    "/migration-release-legacy493-manifest"
));
const SOURCE_ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");

pub(crate) fn verify(profile: &ResolvedMigrationProfile) -> Result<()> {
    let expected: BTreeMap<_, _> = profile
        .sources
        .iter()
        .map(|input| (input.path.as_str(), hex(&input.checksum)))
        .collect();
    ensure!(
        expected.len() == profile.sources.len(),
        "duplicate profile publication source"
    );
    if !MANIFEST.is_empty() {
        return verify_manifest(MANIFEST, profile.name(), &expected);
    }
    ensure!(
        !crate::runtime_policy::is_production_app_env(),
        "legacy profile requires a verified embedded publication manifest in production"
    );
    // No unpublished allowlist is accepted for this explicit history exception.
    let root = Path::new(SOURCE_ROOT);
    git(root, &["rev-parse", "--verify", "origin/main"])?;
    let remote = git(root, &["remote", "get-url", "origin"])?;
    ensure!(
        matches!(
            std::str::from_utf8(&remote)?.trim(),
            "https://github.com/PermutationResearch/HSM-II.git"
                | "git@github.com:PermutationResearch/HSM-II.git"
                | "ssh://git@github.com/PermutationResearch/HSM-II.git"
        ),
        "legacy profile requires the canonical publication remote"
    );
    for (path, checksum) in &expected {
        let published = git(root, &["show", &format!("origin/main:{path}")])?;
        ensure!(
            hex(&Sha384::digest(published)) == *checksum,
            "profile source {path} differs from published embedded bytes"
        );
    }
    Ok(())
}

fn git(root: &Path, arguments: &[&str]) -> Result<Vec<u8>> {
    let output = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(arguments)
        .output()
        .context("inspect profile publication")?;
    ensure!(
        output.status.success(),
        "profile source is not reproducible from origin/main"
    );
    Ok(output.stdout)
}

pub(crate) fn verify_manifest(
    bytes: &[u8],
    name: &str,
    expected: &BTreeMap<&str, String>,
) -> Result<()> {
    let mut lines = std::str::from_utf8(bytes)?.lines();
    ensure!(
        lines.next() == Some("hsm.company_os.migration_profile_release.v1"),
        "invalid profile publication manifest version"
    );
    ensure!(
        lines.next() == Some(format!("profile\t{name}").as_str()),
        "wrong published migration profile"
    );
    for label in ["release_commit", "published_main"] {
        let line = lines.next().context("missing publication commit")?;
        let (key, commit) = line
            .split_once('\t')
            .context("invalid publication commit")?;
        ensure!(
            key == label
                && commit.len() == 40
                && commit
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
            "invalid profile publication commit"
        );
    }
    let mut actual = BTreeMap::new();
    for line in lines {
        let fields: Vec<_> = line.split('\t').collect();
        ensure!(
            fields.len() == 3 && fields[0] == "source",
            "invalid publication source row"
        );
        ensure!(
            actual.insert(fields[1], fields[2].to_owned()).is_none(),
            "duplicate publication source"
        );
    }
    ensure!(
        actual == *expected,
        "profile release manifest differs from embedded inputs"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::verify_manifest;
    use std::collections::BTreeMap;

    #[test]
    fn publication_is_bound_to_named_profile_and_exact_complete_sources() {
        let expected =
            BTreeMap::from([("migration_profiles/legacy493/example.sql", "c".repeat(96))]);
        let good = format!("hsm.company_os.migration_profile_release.v1\nprofile\tlegacy493-v1\nrelease_commit\t{}\npublished_main\t{}\nsource\tmigration_profiles/legacy493/example.sql\t{}\n", "a".repeat(40), "b".repeat(40), "c".repeat(96));
        assert!(verify_manifest(good.as_bytes(), "legacy493-v1", &expected).is_ok());
        for bad in [
            good.replace("legacy493-v1", "canonical"),
            good.replace(&"c".repeat(96), &"d".repeat(96)),
            good.lines().take(4).collect::<Vec<_>>().join("\n"),
        ] {
            assert!(verify_manifest(bad.as_bytes(), "legacy493-v1", &expected).is_err());
        }
    }
}
