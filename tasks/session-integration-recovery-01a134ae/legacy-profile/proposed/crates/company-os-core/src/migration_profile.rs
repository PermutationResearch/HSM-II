//! Immutable migration profiles. Legacy selection never changes canonical SQL.

use anyhow::{bail, ensure, Context, Result};
use sha2::{Digest, Sha384};
use sqlx::migrate::{Migration, MigrationType, Migrator};
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

const COLLISION: i64 = 20261013010000;
const ERASURE_FORWARD: i64 = 20261013020200;
const BASELINE_PIN: &str = "25335ce06190a595d85822e286059ec61c997c37c524d860502409aa4de15c4b1572a7ab320b26a8f657b569963ea20f";
const BACKFILLS_PIN: &str = "6b331748d0240225944675e27ee7317b39c627a36f163b5b87541213bdedb768b21c6a2620a5514cd6f622fa9692a242";
const ERASURE_CHECKSUM: &str = "a2726e6eba8704634c14932371949250c98707a6fe03643625164ec115544f35d01fbbc3cb2c1f9bda856c699b1a1970";
const BASELINE_PARTS: &[(&str, &str)] = &[
    (
        "migration_profiles/legacy493/baseline-0001-0250.tsv",
        include_str!("../../../migration_profiles/legacy493/baseline-0001-0250.tsv"),
    ),
    (
        "migration_profiles/legacy493/baseline-0251-0493.tsv",
        include_str!("../../../migration_profiles/legacy493/baseline-0251-0493.tsv"),
    ),
];
const BACKFILLS: &str =
    include_str!("../../../migration_profiles/legacy493/canonical-backfills.tsv");
const DESKTOP: &str = include_str!(
    "../../../migration_profiles/legacy493/20261013010000__desktop_agent_assignment_scope.sql"
);
const ERASURE: &str = include_str!(
    "../../../migration_profiles/legacy493/20261013020200__company_erasure_outbox.sql"
);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MigrationProfile {
    Canonical,
    Legacy493,
}

impl MigrationProfile {
    pub fn from_environment() -> Result<Self> {
        match std::env::var("HSM_COMPANY_OS_MIGRATION_PROFILE") {
            Err(std::env::VarError::NotPresent) => Ok(Self::Canonical),
            Ok(value) if value == "canonical" => Ok(Self::Canonical),
            Ok(value) if value == "legacy493-v1" => Ok(Self::Legacy493),
            _ => bail!("unsupported Company OS migration profile"),
        }
    }

    pub fn resolve(self) -> Result<ResolvedMigrationProfile> {
        let canonical = sqlx::migrate!("../../migrations");
        if self == Self::Canonical {
            return Ok(ResolvedMigrationProfile {
                kind: self,
                migrator: canonical,
                baseline: BTreeMap::new(),
                sources: Vec::new(),
            });
        }
        let baseline = parse_rows(BASELINE_PARTS.iter().map(|(_, text)| *text))?;
        ensure!(
            baseline.len() == 493,
            "legacy baseline must contain 493 versions"
        );
        let normalized = format!(
            "[{}]\n",
            baseline
                .values()
                .map(|row| {
                    format!(
                        "{{\"checksum\":\"{}\",\"version\":\"{}\"}}",
                        hex(&row.checksum),
                        row.version
                    )
                })
                .collect::<Vec<_>>()
                .join(",")
        );
        ensure!(
            hex(&Sha384::digest(normalized.as_bytes())) == BASELINE_PIN,
            "legacy baseline differs from its reviewed full checksum pin"
        );
        let backfills = parse_rows([BACKFILLS])?;
        ensure!(
            hex(&Sha384::digest(BACKFILLS.as_bytes())) == BACKFILLS_PIN,
            "reviewed legacy backfill manifest changed"
        );
        ensure!(
            backfills.keys().all(|v| !baseline.contains_key(v)),
            "backfills overlap applied history"
        );
        let mut expected = baseline.clone();
        let collision = expected
            .get_mut(&COLLISION)
            .context("legacy collision is missing")?;
        collision.filename = "20261013010000__company_erasure_outbox.sql".into();
        collision.checksum = decode_checksum(ERASURE_CHECKSUM)?;
        expected.extend(backfills.clone());
        let mut reviewed_seen = 0;
        let mut versions_seen = BTreeSet::new();
        let mut additions = BTreeMap::new();
        for migration in canonical.iter() {
            ensure!(
                versions_seen.insert(migration.version),
                "duplicate canonical version"
            );
            if let Some(row) = expected.get(&migration.version) {
                ensure!(
                    row.checksum.as_slice() == migration.checksum.as_ref(),
                    "canonical SQL differs from reviewed profile at {}",
                    migration.version
                );
                reviewed_seen += 1;
            } else {
                // Existing history is immutable. Later, published append-only
                // canonical additions join this profile after its reserved forward.
                ensure!(
                    migration.version > ERASURE_FORWARD
                        && migration.migration_type == MigrationType::Simple,
                    "new canonical migration requires a separately reviewed profile"
                );
                // SQLx 0.8 parses the first underscore, then maps underscores
                // to spaces. Reconstruct only the repository's simple filenames.
                let filename = format!(
                    "{}_{}.sql",
                    migration.version,
                    migration.description.replace(' ', "_")
                );
                ensure!(
                    filename.starts_with(&format!("{}__", migration.version))
                        && filename
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'.'),
                    "unsupported appended migration filename"
                );
                ensure!(
                    additions
                        .insert(
                            migration.version,
                            KnownMigration {
                                version: migration.version,
                                filename,
                                checksum: migration.checksum.to_vec(),
                            }
                        )
                        .is_none(),
                    "duplicate appended canonical version"
                );
            }
        }
        ensure!(
            reviewed_seen == expected.len(),
            "reviewed canonical migration is missing or duplicated"
        );
        ensure!(
            hex(&Sha384::digest(ERASURE.as_bytes())) == ERASURE_CHECKSUM,
            "legacy forward erasure differs from canonical erasure bytes"
        );
        let mut migrations: Vec<_> = canonical.iter().cloned().collect();
        let at = migrations
            .iter()
            .position(|m| m.version == COLLISION)
            .context("collision missing")?;
        migrations[at] = Migration::new(
            COLLISION,
            Cow::Borrowed("desktop agent assignment scope"),
            MigrationType::Simple,
            Cow::Borrowed(DESKTOP),
            false,
        );
        ensure!(
            migrations[at].checksum.as_ref() == baseline[&COLLISION].checksum.as_slice(),
            "preserved desktop SQL differs from applied history"
        );
        ensure!(
            expected.keys().all(|version| *version < ERASURE_FORWARD),
            "reserved legacy forward must follow the reviewed history"
        );
        migrations.push(Migration::new(
            ERASURE_FORWARD,
            Cow::Borrowed("company erasure outbox"),
            MigrationType::Simple,
            Cow::Borrowed(ERASURE),
            false,
        ));
        migrations.sort_by_key(|m| m.version);
        let mut sources = Vec::new();
        for row in baseline
            .values()
            .chain(backfills.values())
            .chain(additions.values())
        {
            let path = if row.version == COLLISION {
                format!("migration_profiles/legacy493/{}", row.filename)
            } else {
                format!("migrations/{}", row.filename)
            };
            sources.push(PublicationInput {
                path,
                checksum: row.checksum.clone(),
            });
        }
        sources.push(PublicationInput {
            path: "migration_profiles/legacy493/20261013020200__company_erasure_outbox.sql".into(),
            checksum: decode_checksum(ERASURE_CHECKSUM)?,
        });
        for (path, bytes) in BASELINE_PARTS.iter().copied().chain(std::iter::once((
            "migration_profiles/legacy493/canonical-backfills.tsv",
            BACKFILLS,
        ))) {
            sources.push(PublicationInput {
                path: path.into(),
                checksum: Sha384::digest(bytes.as_bytes()).to_vec(),
            });
        }
        Ok(ResolvedMigrationProfile {
            kind: self,
            migrator: Migrator {
                migrations: Cow::Owned(migrations),
                ..Migrator::DEFAULT
            },
            baseline: baseline
                .into_iter()
                .map(|(v, row)| (v, row.checksum))
                .collect(),
            sources,
        })
    }
}

pub struct ResolvedMigrationProfile {
    pub(crate) kind: MigrationProfile,
    pub(crate) migrator: Migrator,
    pub(crate) baseline: BTreeMap<i64, Vec<u8>>,
    pub(crate) sources: Vec<PublicationInput>,
}

impl ResolvedMigrationProfile {
    pub fn name(&self) -> &'static str {
        match self.kind {
            MigrationProfile::Canonical => "canonical",
            MigrationProfile::Legacy493 => "legacy493-v1",
        }
    }

    pub fn migrations(&self) -> impl Iterator<Item = &Migration> {
        self.migrator.iter()
    }

    /// The exact baseline is useful for isolated fixture replay, never an upgrade bypass.
    pub fn baseline_versions(&self) -> impl Iterator<Item = i64> + '_ {
        self.baseline.keys().copied()
    }
}

pub(crate) struct PublicationInput {
    pub path: String,
    pub checksum: Vec<u8>,
}

#[derive(Clone)]
struct KnownMigration {
    version: i64,
    filename: String,
    checksum: Vec<u8>,
}

fn parse_rows<'a>(
    parts: impl IntoIterator<Item = &'a str>,
) -> Result<BTreeMap<i64, KnownMigration>> {
    let mut rows = BTreeMap::new();
    for line in parts.into_iter().flat_map(str::lines) {
        let fields: Vec<_> = line.split('\t').collect();
        ensure!(fields.len() == 3, "invalid profile manifest row");
        let version: i64 = fields[0].parse()?;
        ensure!(
            version > 0
                && fields[1].starts_with(&format!("{version}__"))
                && fields[1].ends_with(".sql")
                && !fields[1].contains('/')
                && !fields[1].contains('\\'),
            "invalid profile filename"
        );
        let row = KnownMigration {
            version,
            filename: fields[1].into(),
            checksum: decode_checksum(fields[2])?,
        };
        ensure!(
            rows.insert(version, row).is_none(),
            "duplicate profile version"
        );
    }
    Ok(rows)
}

pub(crate) fn decode_checksum(value: &str) -> Result<Vec<u8>> {
    ensure!(
        value.len() == 96
            && value
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
        "invalid SHA-384 checksum"
    );
    (0..value.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&value[i..i + 2], 16).map_err(Into::into))
        .collect()
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}
