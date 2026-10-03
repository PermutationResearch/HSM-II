//! Governed diff review core (runtime program Phase D, Task 21B, bead `hsm-fle`).
//!
//! A reviewer looking at a broker-produced patch may attach a comment to a
//! selected line range. This module makes that annotation *governed*: it is
//! bound to the exact Company OS provenance the patch was produced under
//! (broker workspace generation, file-lease generation and fence fingerprint,
//! backend, commit/change identity, and full-file content digest) and its
//! selected range is converted to a **collision-safe Hashline anchor backed by
//! the full-file snapshot digest**. Any later drift —
//! stale content digest, lease generation or fence (ABA) drift, tenant
//! mismatch, a moved/rewritten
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
use sha2::{Digest, Sha256};
use uuid::Uuid;

/// Domain separator for [`file_lease_fence_digest`], so the fingerprint cannot
/// be confused with any other SHA-256 use of the same bytes.
const FENCE_DIGEST_DOMAIN: &str = "hsm-file-lease-fence-v1:";

/// Non-authoritative SHA-256 fingerprint of a file-lease fence.
///
/// The raw fence is a capability: `agent_file_leases` accepts it as authority
/// for renew and release. Review provenance must therefore never carry, persist,
/// or receipt the raw fence — only this one-way fingerprint, which is enough to
/// prove the reviewed snapshot was taken under the same lease incarnation and
/// to fail closed on successor-fence ABA drift.
#[must_use]
pub fn file_lease_fence_digest(fence: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(FENCE_DIGEST_DOMAIN.as_bytes());
    hasher.update(fence.as_bytes());
    format!("{:x}", hasher.finalize())
}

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
    /// Broker VCS workspace generation the patch was produced under. This is
    /// independent of the path-scoped file-lease generation below and is NOT
    /// validated against the Hashline snapshot — its authority lives in the
    /// broker workspace ledger and is checked by the live-authority boundary.
    pub workspace_generation: u64,
    /// Path-scoped file-lease generation the reviewed snapshot was taken under
    /// (equals [`Snapshot::generation`]).
    pub file_lease_generation: u64,
    /// Non-authoritative fingerprint of the lease fence the snapshot was taken
    /// under — see [`file_lease_fence_digest`]. Never the raw fence.
    pub file_lease_fence_digest: String,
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
    pub(super) provenance: ReviewProvenance,
    pub(super) path: String,
    /// Full-file snapshot digest the anchors are backed by (== provenance.content_digest).
    pub(super) file_digest: String,
    pub(super) start: AnchorRef,
    pub(super) end: AnchorRef,
    pub(super) comment: String,
}

impl GovernedAnnotation {
    /// Exact review provenance accepted by the binding gate.
    pub fn provenance(&self) -> &ReviewProvenance {
        &self.provenance
    }

    /// Repository-relative path whose snapshot was bound.
    pub fn path(&self) -> &str {
        &self.path
    }

    /// Full-file digest backing both endpoint anchors.
    pub fn file_digest(&self) -> &str {
        &self.file_digest
    }

    /// Inclusive start endpoint.
    pub fn start(&self) -> &AnchorRef {
        &self.start
    }

    /// Inclusive end endpoint.
    pub fn end(&self) -> &AnchorRef {
        &self.end
    }

    /// Reviewer comment as accepted by binding (the store redacts before persistence).
    pub fn comment(&self) -> &str {
        &self.comment
    }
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
    /// File-lease generation drifted — the snapshot is from another lease
    /// incarnation of this path.
    LeaseGenerationDrift { expected: u64, actual: u64 },
    /// The snapshot's lease fence fingerprint differs from the reviewed one —
    /// a successor lease replaced the reviewed one (ABA drift), even if the
    /// generation counter matches.
    LeaseFenceDrift {
        expected_digest: String,
        actual_digest: String,
    },
    /// No live file lease backs the reviewed content any longer: the reviewed
    /// worker's exclusive lease was released, expired, or revoked with no
    /// successor. The capability the annotation was bound under is gone, so the
    /// review is reconciliation-required — distinct from an ABA fence swap,
    /// which still has a (different) live lease.
    RevokedCapability { agent_id: String, path: String },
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

impl AnnotationRefusal {
    /// Stable machine-readable discriminant for durable receipts and Console
    /// routing. Kept in the pure layer so a persisted reconciliation receipt and
    /// the reviewer UI read the same canonical slug for a refusal kind, rather
    /// than parsing the human `Display` string.
    pub fn kind_slug(&self) -> &'static str {
        match self {
            Self::TenantMismatch { .. } => "tenant_mismatch",
            Self::StaleProof { .. } => "stale_proof",
            Self::LeaseGenerationDrift { .. } => "lease_generation_drift",
            Self::LeaseFenceDrift { .. } => "lease_fence_drift",
            Self::RevokedCapability { .. } => "revoked_capability",
            Self::MissingArtifact { .. } => "missing_artifact",
            Self::OutOfRange { .. } => "out_of_range",
            Self::AmbiguousAnchor { .. } => "ambiguous_anchor",
            Self::EmptyComment => "empty_comment",
            Self::CommentTooLong { .. } => "comment_too_long",
        }
    }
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
            Self::LeaseGenerationDrift { expected, actual } => {
                write!(
                    f,
                    "file-lease generation drift: reviewed {expected}, live {actual}"
                )
            }
            Self::LeaseFenceDrift {
                expected_digest,
                actual_digest,
            } => {
                write!(
                    f,
                    "file-lease fence drift: reviewed fingerprint {expected_digest}, live {actual_digest}; a successor lease replaced the reviewed one"
                )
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
            Self::RevokedCapability { agent_id, path } => write!(
                f,
                "revoked capability: no active file lease for agent {agent_id} on {path} \
                 (released, expired, or revoked)"
            ),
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
/// same file-lease generation, and same lease-fence fingerprint. This is the
/// shared fail-closed gate for both binding and revalidation. Broker workspace
/// generation is deliberately absent — the snapshot carries no evidence about
/// it, so it is validated only by the live-authority boundary.
fn check_provenance_against_snapshot(
    path: &str,
    content_digest: &str,
    file_lease_generation: u64,
    lease_fence_digest: &str,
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
    if file_lease_generation != snapshot.generation {
        return Err(AnnotationRefusal::LeaseGenerationDrift {
            expected: file_lease_generation,
            actual: snapshot.generation,
        });
    }
    let live_fence_digest = file_lease_fence_digest(&snapshot.fence);
    if lease_fence_digest != live_fence_digest {
        return Err(AnnotationRefusal::LeaseFenceDrift {
            expected_digest: lease_fence_digest.to_owned(),
            actual_digest: live_fence_digest,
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
        provenance.file_lease_generation,
        &provenance.file_lease_fence_digest,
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
        annotation.provenance.file_lease_generation,
        &annotation.provenance.file_lease_fence_digest,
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
    use hsm_hashline::{SnapshotPolicy, take_snapshot};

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
            // Broker workspace generation is independent of the path lease
            // generation carried by the Hashline snapshot.
            workspace_generation: 41,
            file_lease_generation: snapshot.generation,
            file_lease_fence_digest: file_lease_fence_digest(&snapshot.fence),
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
    fn broker_workspace_generation_is_distinct_from_file_lease_generation() {
        let company = Uuid::from_u128(1);
        let snap = snapshot_of("src/f.rs", "fn a() {}\n", 7);
        let prov = provenance_for(&snap, company);

        assert_eq!(prov.workspace_generation, 41);
        assert_eq!(prov.file_lease_generation, 7);
        assert_eq!(prov.file_lease_fence_digest.len(), 64);
        assert_ne!(prov.file_lease_fence_digest, snap.fence);
        bind_annotation(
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
        .expect("independent broker and file-lease generations must bind");
    }

    #[test]
    fn successor_file_lease_fence_is_aba_drift() {
        let company = Uuid::from_u128(1);
        let snap = snapshot_of("src/f.rs", "fn a() {}\n", 7);
        let mut prov = provenance_for(&snap, company);
        prov.file_lease_fence_digest = file_lease_fence_digest("replaced-fence");

        let error = bind_annotation(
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
            error,
            AnnotationRefusal::LeaseFenceDrift {
                expected_digest: file_lease_fence_digest("replaced-fence"),
                actual_digest: file_lease_fence_digest("fence-abc"),
            }
        );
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
        prov.file_lease_generation = 4;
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
            AnnotationRefusal::LeaseGenerationDrift {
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
        assert!(
            bind_annotation(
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
            .is_ok()
        );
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
