//! Governed diff review core (runtime program Phase D, Task 21B, bead `hsm-fle`).
//!
//! A reviewer looking at a broker-produced patch may attach a comment to a
//! selected line range. This module makes that annotation *governed*: it is
//! bound to the exact Company OS provenance the patch was produced under
//! (workspace generation, backend, commit/change identity, and full-file
//! content digest) and its selected range is converted to a **collision-safe
//! Hashline anchor backed by the full-file snapshot digest**. Any later drift —
//! stale content digest, generation drift, tenant mismatch, a moved/rewritten
//! line whose anchor no longer resolves uniquely, or a missing file — fails
//! closed with reconciliation evidence (what changed / what to refresh to)
//! rather than silently pointing a comment at the wrong code.
//!
//! Authority boundary (bead requirement): an annotation is inert data. Binding
//! or revalidating one NEVER grants mutation, task, verification, or promotion
//! authority — those flow only through the leased edit and governance surfaces.
//! [`GovernedAnnotation`] carries provenance and an anchor and nothing else.
//!
//! ## Scope (this arc)
//!
//! Pure, deterministic core: provenance binding, collision-safe anchoring, and
//! fail-closed revalidation. No I/O — the caller supplies the live
//! [`hsm_hashline::Snapshot`] (the same snapshot type the io9 edit surface
//! produces).
//!
//! Persistence for bound annotations lives in
//! [`super::review_annotation_store`] (bounded, tenant-scoped, idempotent, and
//! receipted) — this module stays pure so binding and revalidation can be
//! tested without a database.
//!
//! DEFERRED to later arcs of bead `hsm-fle` (documented, not stubbed):
//! idempotent coordination DELIVERY via `agent_channel`; live
//! capability-revocation checks against `agent_file_leases`; and
//! line-shift-tolerant re-anchoring so an annotation survives unrelated edits
//! elsewhere in the file (today any content change to the file fails the
//! annotation closed with refresh evidence, which is the spec's fail-closed
//! default).

use hsm_hashline::{AnchorRef, Snapshot};
use uuid::Uuid;

/// Bounded scope every annotation is tagged with. Comments never cross these.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReviewScope {
    pub company_id: Uuid,
    pub task_id: Option<Uuid>,
    pub run_id: Option<Uuid>,
    pub attempt_id: Option<Uuid>,
    pub agent_id: String,
    pub bead_id: Option<String>,
}

/// Broker-produced provenance a displayed patch is bound to. The `content_digest`
/// is the full-file Hashline digest of the reviewed file at the reviewed
/// revision; anchors are only valid against a snapshot with this exact digest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReviewProvenance {
    pub scope: ReviewScope,
    pub workspace_generation: u64,
    /// VCS backend label (e.g. "git", "jj") the broker produced the patch under.
    pub backend: String,
    pub vcs_commit_id: String,
    pub vcs_change_id: Option<String>,
    /// Full-file content digest (equals [`Snapshot::file_digest`]).
    pub content_digest: String,
}

/// A reviewer's selected inclusive line range (1-based) in one file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AnnotationTarget<'a> {
    pub path: &'a str,
    pub start_line: u32,
    pub end_line: u32,
}

/// Bounds on annotation content.
#[derive(Clone, Copy, Debug)]
pub struct AnnotationBounds {
    pub max_comment_bytes: usize,
}

impl Default for AnnotationBounds {
    fn default() -> Self {
        Self {
            max_comment_bytes: 8 * 1024,
        }
    }
}

/// A governed, collision-safe review annotation. Inert data: it grants no
/// authority. The endpoint anchors plus `file_digest` bind the comment to exact
/// file content; `provenance` binds it to the broker revision and tenant scope.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GovernedAnnotation {
    pub provenance: ReviewProvenance,
    pub path: String,
    /// Full-file snapshot digest the anchors are backed by (== provenance.content_digest).
    pub file_digest: String,
    pub start: AnchorRef,
    pub end: AnchorRef,
    pub comment: String,
}

/// Every way an annotation can fail to bind or revalidate. Each variant is the
/// reconciliation evidence the caller shows the reviewer (refresh target, drift
/// amounts, offending line). All refusals are total — no partial annotation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AnnotationRefusal {
    /// Viewing tenant differs from the annotation's bound tenant.
    TenantMismatch { expected: Uuid, actual: Uuid },
    /// The live content digest differs from the reviewed one — refresh to `actual`.
    StaleProof { expected: String, actual: String },
    /// Workspace generation drifted — the patch is from an older revision.
    GenerationDrift { expected: u64, actual: u64 },
    /// The reviewed file is absent from the live snapshot (path mismatch).
    MissingArtifact { path: String },
    /// The selected range is empty, inverted, or past the end of the file.
    OutOfRange {
        start: u32,
        end: u32,
        line_count: usize,
    },
    /// An endpoint's content anchor does not resolve to exactly one line, so the
    /// comment cannot be pinned collision-safely.
    AmbiguousAnchor { line: u32 },
    /// Empty comment.
    EmptyComment,
    /// Comment exceeds the byte bound.
    CommentTooLong { len: usize, limit: usize },
}

impl std::fmt::Display for AnnotationRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TenantMismatch { expected, actual } => {
                write!(
                    f,
                    "tenant mismatch: bound to {expected}, viewed by {actual}"
                )
            }
            Self::StaleProof { expected, actual } => {
                write!(
                    f,
                    "stale proof: reviewed {expected}, live {actual}; refresh required"
                )
            }
            Self::GenerationDrift { expected, actual } => {
                write!(f, "generation drift: reviewed {expected}, live {actual}")
            }
            Self::MissingArtifact { path } => write!(f, "missing artifact: {path}"),
            Self::OutOfRange {
                start,
                end,
                line_count,
            } => write!(
                f,
                "range {start}..={end} out of bounds for {line_count} lines"
            ),
            Self::AmbiguousAnchor { line } => {
                write!(f, "anchor at line {line} does not resolve uniquely")
            }
            Self::EmptyComment => write!(f, "empty annotation comment"),
            Self::CommentTooLong { len, limit } => {
                write!(f, "comment of {len} bytes exceeds the {limit}-byte limit")
            }
        }
    }
}

impl std::error::Error for AnnotationRefusal {}

/// How many snapshot lines carry `anchor` as their content anchor. A
/// collision-safe endpoint resolves to exactly one.
fn anchor_multiplicity(snapshot: &Snapshot, anchor: &str) -> usize {
    snapshot
        .lines
        .iter()
        .filter(|line| line.anchor == anchor)
        .count()
}

/// Verifies the provenance binds to `snapshot`: same file, same content digest,
/// same generation. This is the shared fail-closed gate for both binding and
/// revalidation.
fn check_provenance_against_snapshot(
    path: &str,
    content_digest: &str,
    workspace_generation: u64,
    snapshot: &Snapshot,
) -> Result<(), AnnotationRefusal> {
    if snapshot.path != path {
        return Err(AnnotationRefusal::MissingArtifact {
            path: path.to_owned(),
        });
    }
    if content_digest != snapshot.file_digest {
        return Err(AnnotationRefusal::StaleProof {
            expected: content_digest.to_owned(),
            actual: snapshot.file_digest.clone(),
        });
    }
    if workspace_generation != snapshot.generation {
        return Err(AnnotationRefusal::GenerationDrift {
            expected: workspace_generation,
            actual: snapshot.generation,
        });
    }
    Ok(())
}

/// Binds a reviewer's selected range to a collision-safe governed annotation
/// against the live snapshot the patch was produced from.
///
/// # Errors
///
/// Fails closed with an [`AnnotationRefusal`] carrying reconciliation evidence
/// if provenance, the range, the comment, or the anchors' collision-safety do
/// not hold. No annotation is produced on any failure.
pub fn bind_annotation(
    provenance: &ReviewProvenance,
    snapshot: &Snapshot,
    target: AnnotationTarget<'_>,
    comment: &str,
    bounds: AnnotationBounds,
) -> Result<GovernedAnnotation, AnnotationRefusal> {
    check_provenance_against_snapshot(
        target.path,
        &provenance.content_digest,
        provenance.workspace_generation,
        snapshot,
    )?;

    let line_count = snapshot.lines.len();
    if target.start_line < 1
        || target.end_line < target.start_line
        || target.end_line as usize > line_count
    {
        return Err(AnnotationRefusal::OutOfRange {
            start: target.start_line,
            end: target.end_line,
            line_count,
        });
    }

    if comment.is_empty() {
        return Err(AnnotationRefusal::EmptyComment);
    }
    if comment.len() > bounds.max_comment_bytes {
        return Err(AnnotationRefusal::CommentTooLong {
            len: comment.len(),
            limit: bounds.max_comment_bytes,
        });
    }

    let start = anchor_for_line(snapshot, target.start_line)?;
    let end = anchor_for_line(snapshot, target.end_line)?;

    Ok(GovernedAnnotation {
        provenance: provenance.clone(),
        path: target.path.to_owned(),
        file_digest: snapshot.file_digest.clone(),
        start,
        end,
        comment: comment.to_owned(),
    })
}

/// Builds the collision-safe anchor for `line`, refusing if the line's content
/// anchor is shared by another line (so the endpoint cannot be pinned uniquely).
fn anchor_for_line(snapshot: &Snapshot, line: u32) -> Result<AnchorRef, AnnotationRefusal> {
    let entry = &snapshot.lines[line as usize - 1];
    if anchor_multiplicity(snapshot, &entry.anchor) != 1 {
        return Err(AnnotationRefusal::AmbiguousAnchor { line });
    }
    Ok(AnchorRef {
        line: entry.number,
        anchor: entry.anchor.clone(),
    })
}

/// Revalidates a stored annotation against the live snapshot for a viewing
/// tenant. Returns `Ok(())` if the annotation still points collision-safely at
/// the same content; otherwise fails closed with reconciliation evidence.
///
/// # Errors
///
/// [`AnnotationRefusal::TenantMismatch`] if the viewer is not the bound tenant;
/// otherwise the same drift/anchor refusals as binding.
pub fn revalidate(
    annotation: &GovernedAnnotation,
    viewing_company_id: Uuid,
    current: &Snapshot,
) -> Result<(), AnnotationRefusal> {
    if annotation.provenance.scope.company_id != viewing_company_id {
        return Err(AnnotationRefusal::TenantMismatch {
            expected: annotation.provenance.scope.company_id,
            actual: viewing_company_id,
        });
    }

    check_provenance_against_snapshot(
        &annotation.path,
        &annotation.file_digest,
        annotation.provenance.workspace_generation,
        current,
    )?;

    // Defense-in-depth: with the digest proven equal the endpoints must still
    // resolve to exactly their recorded line and content. This also catches a
    // corrupted stored annotation.
    for endpoint in [&annotation.start, &annotation.end] {
        resolve_endpoint(current, endpoint)?;
    }
    Ok(())
}

/// Confirms an endpoint anchor still resolves to exactly its recorded line.
fn resolve_endpoint(snapshot: &Snapshot, anchor: &AnchorRef) -> Result<(), AnnotationRefusal> {
    let index = anchor.line as usize;
    if index < 1 || index > snapshot.lines.len() {
        return Err(AnnotationRefusal::OutOfRange {
            start: anchor.line,
            end: anchor.line,
            line_count: snapshot.lines.len(),
        });
    }
    let entry = &snapshot.lines[index - 1];
    if entry.anchor != anchor.anchor || anchor_multiplicity(snapshot, &anchor.anchor) != 1 {
        return Err(AnnotationRefusal::AmbiguousAnchor { line: anchor.line });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use hsm_hashline::{take_snapshot, SnapshotPolicy};

    use super::*;

    fn snapshot_of(path: &str, bytes: &str, generation: u64) -> Snapshot {
        take_snapshot(
            path,
            bytes.as_bytes(),
            generation,
            "fence-abc",
            &SnapshotPolicy::default(),
        )
        .expect("snapshot")
    }

    fn scope(company: Uuid) -> ReviewScope {
        ReviewScope {
            company_id: company,
            task_id: Some(Uuid::from_u128(2)),
            run_id: Some(Uuid::from_u128(3)),
            attempt_id: Some(Uuid::from_u128(4)),
            agent_id: "reviewer-1".to_owned(),
            bead_id: Some("hsm-fle".to_owned()),
        }
    }

    fn provenance_for(snapshot: &Snapshot, company: Uuid) -> ReviewProvenance {
        ReviewProvenance {
            scope: scope(company),
            workspace_generation: snapshot.generation,
            backend: "git".to_owned(),
            vcs_commit_id: "commit-1".to_owned(),
            vcs_change_id: None,
            content_digest: snapshot.file_digest.clone(),
        }
    }

    #[test]
    fn binds_a_collision_safe_annotation() {
        let company = Uuid::from_u128(1);
        let snap = snapshot_of("src/f.rs", "fn a() {}\nfn b() {}\nfn c() {}\n", 7);
        let prov = provenance_for(&snap, company);
        let ann = bind_annotation(
            &prov,
            &snap,
            AnnotationTarget {
                path: "src/f.rs",
                start_line: 2,
                end_line: 2,
            },
            "this needs a doc comment",
            AnnotationBounds::default(),
        )
        .expect("bind");
        assert_eq!(ann.start.line, 2);
        assert_eq!(ann.end.line, 2);
        assert_eq!(ann.file_digest, snap.file_digest);
        // Round-trips against the same snapshot.
        assert!(revalidate(&ann, company, &snap).is_ok());
    }

    #[test]
    fn a_digest_mismatch_is_stale_proof() {
        let company = Uuid::from_u128(1);
        let snap = snapshot_of("src/f.rs", "fn a() {}\n", 1);
        let mut prov = provenance_for(&snap, company);
        prov.content_digest = "0000deadbeef".to_owned();
        let err = bind_annotation(
            &prov,
            &snap,
            AnnotationTarget {
                path: "src/f.rs",
                start_line: 1,
                end_line: 1,
            },
            "comment",
            AnnotationBounds::default(),
        )
        .unwrap_err();
        assert!(matches!(err, AnnotationRefusal::StaleProof { .. }));
    }

    #[test]
    fn a_generation_mismatch_is_drift() {
        let company = Uuid::from_u128(1);
        let snap = snapshot_of("src/f.rs", "fn a() {}\n", 5);
        let mut prov = provenance_for(&snap, company);
        prov.workspace_generation = 4;
        let err = bind_annotation(
            &prov,
            &snap,
            AnnotationTarget {
                path: "src/f.rs",
                start_line: 1,
                end_line: 1,
            },
            "comment",
            AnnotationBounds::default(),
        )
        .unwrap_err();
        assert_eq!(
            err,
            AnnotationRefusal::GenerationDrift {
                expected: 4,
                actual: 5
            }
        );
    }

    #[test]
    fn a_path_mismatch_is_a_missing_artifact() {
        let company = Uuid::from_u128(1);
        let snap = snapshot_of("src/f.rs", "fn a() {}\n", 1);
        let prov = provenance_for(&snap, company);
        let err = bind_annotation(
            &prov,
            &snap,
            AnnotationTarget {
                path: "src/other.rs",
                start_line: 1,
                end_line: 1,
            },
            "comment",
            AnnotationBounds::default(),
        )
        .unwrap_err();
        assert!(matches!(err, AnnotationRefusal::MissingArtifact { .. }));
    }

    #[test]
    fn an_inverted_or_overrun_range_is_out_of_range() {
        let company = Uuid::from_u128(1);
        let snap = snapshot_of("src/f.rs", "fn a() {}\nfn b() {}\n", 1);
        let prov = provenance_for(&snap, company);
        for (start, end) in [(2, 1), (1, 9), (0, 1)] {
            let err = bind_annotation(
                &prov,
                &snap,
                AnnotationTarget {
                    path: "src/f.rs",
                    start_line: start,
                    end_line: end,
                },
                "comment",
                AnnotationBounds::default(),
            )
            .unwrap_err();
            assert!(matches!(err, AnnotationRefusal::OutOfRange { .. }));
        }
    }

    #[test]
    fn annotating_a_duplicated_line_is_refused_as_ambiguous() {
        let company = Uuid::from_u128(1);
        // Lines 1 and 3 have identical content, so they share an anchor.
        let snap = snapshot_of(
            "src/f.rs",
            "    let x = 1;\nfn mid() {}\n    let x = 1;\n",
            1,
        );
        let prov = provenance_for(&snap, company);
        let err = bind_annotation(
            &prov,
            &snap,
            AnnotationTarget {
                path: "src/f.rs",
                start_line: 1,
                end_line: 1,
            },
            "which one?",
            AnnotationBounds::default(),
        )
        .unwrap_err();
        assert_eq!(err, AnnotationRefusal::AmbiguousAnchor { line: 1 });
        // A uniquely-anchored line in the same file binds fine.
        assert!(bind_annotation(
            &prov,
            &snap,
            AnnotationTarget {
                path: "src/f.rs",
                start_line: 2,
                end_line: 2,
            },
            "ok",
            AnnotationBounds::default(),
        )
        .is_ok());
    }

    #[test]
    fn empty_and_oversized_comments_are_refused() {
        let company = Uuid::from_u128(1);
        let snap = snapshot_of("src/f.rs", "fn a() {}\n", 1);
        let prov = provenance_for(&snap, company);
        let target = AnnotationTarget {
            path: "src/f.rs",
            start_line: 1,
            end_line: 1,
        };
        assert_eq!(
            bind_annotation(&prov, &snap, target, "", AnnotationBounds::default()).unwrap_err(),
            AnnotationRefusal::EmptyComment
        );
        let bounds = AnnotationBounds {
            max_comment_bytes: 4,
        };
        assert!(matches!(
            bind_annotation(&prov, &snap, target, "toolong", bounds).unwrap_err(),
            AnnotationRefusal::CommentTooLong { .. }
        ));
    }

    #[test]
    fn revalidation_fails_closed_when_the_file_content_changes() {
        let company = Uuid::from_u128(1);
        let snap = snapshot_of("src/f.rs", "fn a() {}\nfn b() {}\n", 1);
        let prov = provenance_for(&snap, company);
        let ann = bind_annotation(
            &prov,
            &snap,
            AnnotationTarget {
                path: "src/f.rs",
                start_line: 2,
                end_line: 2,
            },
            "comment",
            AnnotationBounds::default(),
        )
        .unwrap();
        // The file changed (new content => new digest, bumped generation).
        let changed = snapshot_of("src/f.rs", "fn a() {}\nfn b_renamed() {}\n", 2);
        let err = revalidate(&ann, company, &changed).unwrap_err();
        assert!(matches!(err, AnnotationRefusal::StaleProof { .. }));
    }

    #[test]
    fn revalidation_rejects_a_foreign_tenant() {
        let company = Uuid::from_u128(1);
        let snap = snapshot_of("src/f.rs", "fn a() {}\n", 1);
        let prov = provenance_for(&snap, company);
        let ann = bind_annotation(
            &prov,
            &snap,
            AnnotationTarget {
                path: "src/f.rs",
                start_line: 1,
                end_line: 1,
            },
            "comment",
            AnnotationBounds::default(),
        )
        .unwrap();
        let other = Uuid::from_u128(999);
        assert_eq!(
            revalidate(&ann, other, &snap).unwrap_err(),
            AnnotationRefusal::TenantMismatch {
                expected: company,
                actual: other
            }
        );
    }

    #[test]
    fn binding_is_pure_and_deterministic() {
        // Binding grants no authority and has no side effects: same inputs =>
        // identical annotations, and the snapshot generation is untouched.
        let company = Uuid::from_u128(1);
        let snap = snapshot_of("src/f.rs", "fn a() {}\nfn b() {}\n", 3);
        let prov = provenance_for(&snap, company);
        let target = AnnotationTarget {
            path: "src/f.rs",
            start_line: 1,
            end_line: 2,
        };
        let a = bind_annotation(&prov, &snap, target, "c", AnnotationBounds::default()).unwrap();
        let b = bind_annotation(&prov, &snap, target, "c", AnnotationBounds::default()).unwrap();
        assert_eq!(a, b);
        assert_eq!(snap.generation, 3);
    }
}
