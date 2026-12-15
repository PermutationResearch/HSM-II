//! Fail-closed edit application against a versioned snapshot.
//!
//! The model emits only changed content addressed by `(line number, anchor)`
//! pairs; it never echoes unchanged code. Application revalidates EVERYTHING
//! before producing new bytes: path, full file digest, workspace generation,
//! lease fence, and every referenced anchor. Any failure rejects the whole
//! request — there is no partial mutation, by construction: the function is
//! pure and returns either complete new bytes or an error.

use serde::{Deserialize, Serialize};

use crate::{
    snapshot::{
        file_digest, line_hash, snapshot_from_lines, split_lines, NewlineKind, RawLine, Snapshot,
        SnapshotPolicy, Terminator,
    },
    HashlineError,
};

/// Bounds for one edit request.
#[derive(Clone, Copy, Debug)]
pub struct EditPolicy {
    pub max_ops: usize,
    pub max_inserted_lines: usize,
    pub snapshot: SnapshotPolicy,
}

impl Default for EditPolicy {
    fn default() -> Self {
        Self {
            max_ops: 256,
            max_inserted_lines: 10_000,
            snapshot: SnapshotPolicy::default(),
        }
    }
}

/// Reference to one snapshot line: number plus the anchor prefix the caller
/// saw. Both must match the current file or the edit is rejected.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnchorRef {
    pub line: u32,
    pub anchor: String,
}

/// One edit operation. Ranges are inclusive and anchored at both ends.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum EditOp {
    /// Replace lines `start..=end` with `lines`.
    ReplaceRange {
        start: AnchorRef,
        end: AnchorRef,
        lines: Vec<String>,
    },
    /// Insert `lines` before the anchored line.
    InsertBefore { at: AnchorRef, lines: Vec<String> },
    /// Insert `lines` after the anchored line.
    InsertAfter { at: AnchorRef, lines: Vec<String> },
    /// Delete lines `start..=end`.
    DeleteRange { start: AnchorRef, end: AnchorRef },
    /// Append `lines` at end of file. The only anchor-free operation; it is
    /// what makes empty files editable at all.
    Append { lines: Vec<String> },
}

/// One edit request against a specific snapshot.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EditRequest {
    pub path: String,
    /// Full file digest of the snapshot the ops were computed against.
    pub expected_file_digest: String,
    /// Workspace generation the caller holds.
    pub expected_generation: u64,
    /// Lease fence token the caller holds.
    pub fence: String,
    pub ops: Vec<EditOp>,
}

/// Proof of what changed, for the governance receipt the integration layer
/// will author.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangedFileProof {
    pub path: String,
    pub old_file_digest: String,
    pub new_file_digest: String,
    pub old_line_count: usize,
    pub new_line_count: usize,
    pub ops_applied: usize,
}

/// Successful application: complete new bytes plus proof and a fresh
/// snapshot taken under the same generation/fence (the integration layer
/// bumps generation when it publishes).
#[derive(Clone, Debug)]
pub struct ApplyOutcome {
    pub new_bytes: Vec<u8>,
    pub proof: ChangedFileProof,
    pub new_snapshot: Snapshot,
}

/// Validated bytes and receipt data for a caller that handles publication.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PublishOutcome {
    pub new_bytes: Vec<u8>,
    pub proof: ChangedFileProof,
}

/// Applies `request` to `current_bytes`, revalidating all authority inputs.
///
/// `current_generation` and `current_fence` are what the governed workspace
/// boundary says is true NOW (not what the caller claims); comparing them to
/// the request's expectations is the fence check.
///
/// # Errors
///
/// Every rejection is total: stale digest, generation drift, fence mismatch,
/// invalid path, missing/mismatched anchors, overlapping or empty ops, bound
/// violations, invalid UTF-8, newline-bearing inserted lines.
pub fn apply_edit(
    current_bytes: &[u8],
    current_generation: u64,
    current_fence: &str,
    request: &EditRequest,
    policy: &EditPolicy,
) -> Result<ApplyOutcome, HashlineError> {
    let (outcome, lines) = prepare_edit(
        current_bytes,
        current_generation,
        current_fence,
        request,
        policy,
        None,
    )?;
    let new_snapshot = snapshot_from_lines(
        &request.path,
        outcome.proof.new_file_digest.clone(),
        &lines,
        current_generation,
        current_fence,
    );
    Ok(ApplyOutcome {
        new_bytes: outcome.new_bytes,
        proof: outcome.proof,
        new_snapshot,
    })
}

/// Apply an edit without generating anchors for the resulting file.
/// This performs no I/O. The caller publishes the bytes and records the proof.
///
/// # Errors
///
/// Returns the same validation errors, in the same order, as [`apply_edit`].
pub fn apply_edit_for_publish(
    current_bytes: &[u8],
    current_generation: u64,
    current_fence: &str,
    request: &EditRequest,
    policy: &EditPolicy,
) -> Result<PublishOutcome, HashlineError> {
    prepare_edit(
        current_bytes,
        current_generation,
        current_fence,
        request,
        policy,
        None,
    )
    .map(|(outcome, _)| outcome)
}

pub(crate) fn prepare_edit<'a>(
    current_bytes: &'a [u8],
    current_generation: u64,
    current_fence: &str,
    request: &'a EditRequest,
    policy: &EditPolicy,
    previous: Option<&'a crate::SharedSnapshot>,
) -> Result<(PublishOutcome, Vec<RawLine<'a>>), HashlineError> {
    crate::snapshot::validate_path(&request.path)?;
    if request.ops.is_empty() {
        return Err(HashlineError::EmptyRequest);
    }
    if request.ops.len() > policy.max_ops {
        return Err(HashlineError::TooLarge {
            what: "edit ops",
            actual: request.ops.len(),
            limit: policy.max_ops,
        });
    }
    // Authority checks first: a caller with a stale view learns that before
    // any anchor detail leaks about the current content.
    if request.expected_generation != current_generation {
        return Err(HashlineError::GenerationDrift {
            expected: request.expected_generation,
            actual: current_generation,
        });
    }
    if request.fence != current_fence {
        return Err(HashlineError::FenceMismatch);
    }
    let actual_digest = file_digest(current_bytes);
    if request.expected_file_digest != actual_digest {
        return Err(HashlineError::StaleSnapshot {
            expected: request.expected_file_digest.clone(),
            actual: actual_digest,
        });
    }

    // Only an immutable version of the authenticated bytes can supply the
    // parsed lines. A different version is still safe as a storage hint.
    let lines = match previous {
        Some(version) if version.file_digest() == actual_digest => version.raw_lines(),
        _ => split_lines(current_bytes)?,
    };
    let old_line_count = lines.len();
    let inserted: usize = request.ops.iter().map(inserted_line_count).sum();
    if inserted > policy.max_inserted_lines {
        return Err(HashlineError::TooLarge {
            what: "inserted lines",
            actual: inserted,
            limit: policy.max_inserted_lines,
        });
    }
    for op in &request.ops {
        validate_inserted_lines(op)?;
    }

    // Resolve every anchor against the CURRENT content. With the digest
    // already proven equal this catches caller-side corruption: fabricated
    // anchors, transposed line numbers, prefix/content drift.
    let mut spans: Vec<Span<'_>> = request
        .ops
        .iter()
        .map(|op| resolve_span(op, &lines))
        .collect::<Result<_, _>>()?;
    spans.sort_by_key(|span| (span.start, span.end));
    for pair in spans.windows(2) {
        if pair[1].overlaps(&pair[0]) {
            return Err(HashlineError::OverlappingOps {
                first: pair[0].describe(),
                second: pair[1].describe(),
            });
        }
    }

    // Apply back-to-front so earlier spans keep their indices.
    let newline = crate::snapshot::newline_kind(&lines);
    let mut out = lines;
    for span in spans.iter().rev() {
        splice(&mut out, span, newline);
    }

    // Invariant: only the true last line may be unterminated. An edit that
    // moves a formerly-final unterminated line into the interior (append,
    // insert-after-last) must terminate it or two lines silently merge.
    let last_index = out.len().saturating_sub(1);
    for (index, line) in out.iter_mut().enumerate() {
        if index != last_index && line.terminator == Terminator::None {
            line.terminator = default_terminator(newline);
            // Adding LF after a bare CR turns the two bytes into one CRLF.
            if let (Terminator::Lf, Some(content)) =
                (line.terminator, line.content.strip_suffix('\r'))
            {
                line.content = content;
                line.terminator = Terminator::Crlf;
            }
        }
    }
    // Preserve the EOF-newline property of the original file.
    let had_trailing = current_bytes.is_empty() || current_bytes.ends_with(b"\n");
    if let Some(last) = out.last_mut() {
        if had_trailing && last.terminator == Terminator::None {
            last.terminator = default_terminator(newline);
        } else if !had_trailing {
            last.terminator = Terminator::None;
            // An empty unterminated line contributes no bytes to the file.
            if last.content.is_empty() {
                out.pop();
            }
        }
    }

    let byte_count = out
        .iter()
        .map(|line| line.content.len() + line.terminator.as_str().len())
        .sum();
    if byte_count > policy.snapshot.max_bytes {
        return Err(HashlineError::TooLarge {
            what: "resulting file bytes",
            actual: byte_count,
            limit: policy.snapshot.max_bytes,
        });
    }
    policy.snapshot.check_line_count(out.len())?;
    let mut new_bytes = Vec::with_capacity(byte_count);
    for line in &out {
        new_bytes.extend_from_slice(line.content.as_bytes());
        new_bytes.extend_from_slice(line.terminator.as_str().as_bytes());
    }

    let proof = ChangedFileProof {
        path: request.path.clone(),
        old_file_digest: actual_digest,
        new_file_digest: file_digest(&new_bytes),
        old_line_count,
        new_line_count: out.len(),
        ops_applied: request.ops.len(),
    };
    Ok((PublishOutcome { new_bytes, proof }, out))
}

/// Resolved operation: 0-based inclusive-exclusive replacement span plus the
/// lines that replace it. Inserts are zero-width spans.
struct Span<'a> {
    start: usize,
    end: usize,
    replacement: &'a [String],
    kind: &'static str,
}

impl Span<'_> {
    fn overlaps(&self, earlier: &Self) -> bool {
        // Sorted by (start, end): overlap when this op starts before the
        // earlier one ends. Two zero-width inserts at the same point are
        // ambiguous (order unspecified) and also rejected.
        self.start < earlier.end || (self.start == earlier.start && earlier.start == earlier.end)
    }

    fn describe(&self) -> String {
        format!(
            "{} at lines {}..{}",
            self.kind,
            self.start + 1,
            self.end + 1
        )
    }
}

fn inserted_line_count(op: &EditOp) -> usize {
    match op {
        EditOp::ReplaceRange { lines, .. }
        | EditOp::InsertBefore { lines, .. }
        | EditOp::InsertAfter { lines, .. }
        | EditOp::Append { lines } => lines.len(),
        EditOp::DeleteRange { .. } => 0,
    }
}

fn validate_inserted_lines(op: &EditOp) -> Result<(), HashlineError> {
    let lines = match op {
        EditOp::ReplaceRange { lines, .. }
        | EditOp::InsertBefore { lines, .. }
        | EditOp::InsertAfter { lines, .. }
        | EditOp::Append { lines } => lines,
        EditOp::DeleteRange { .. } => return Ok(()),
    };
    for line in lines {
        if line.contains('\n') || line.contains('\r') {
            return Err(HashlineError::NewlineInInsertedLine);
        }
    }
    if matches!(op, EditOp::InsertBefore { lines, .. } | EditOp::InsertAfter { lines, .. } | EditOp::Append { lines } if lines.is_empty())
    {
        return Err(HashlineError::EmptyInsert);
    }
    Ok(())
}

/// Verifies one anchor against current content and returns its 0-based index.
fn resolve_anchor(anchor: &AnchorRef, lines: &[RawLine<'_>]) -> Result<usize, HashlineError> {
    if anchor.line == 0 {
        return Err(HashlineError::MissingAnchor {
            line: anchor.line,
            reason: "line numbers are 1-based".to_owned(),
        });
    }
    let index = anchor.line as usize - 1;
    let Some(line) = lines.get(index) else {
        return Err(HashlineError::MissingAnchor {
            line: anchor.line,
            reason: format!("file has {} lines", lines.len()),
        });
    };
    if anchor.anchor.is_empty() {
        return Err(HashlineError::AnchorMismatch {
            line: anchor.line,
            reason: "empty anchor".to_owned(),
        });
    }
    let full = line_hash(line.content);
    if !full.starts_with(&anchor.anchor) {
        return Err(HashlineError::AnchorMismatch {
            line: anchor.line,
            reason: "anchor does not match current line content".to_owned(),
        });
    }
    Ok(index)
}

fn resolve_span<'a>(op: &'a EditOp, lines: &[RawLine<'_>]) -> Result<Span<'a>, HashlineError> {
    match op {
        EditOp::ReplaceRange {
            start,
            end,
            lines: replacement,
        } => {
            let start_index = resolve_anchor(start, lines)?;
            let end_index = resolve_anchor(end, lines)?;
            if end_index < start_index {
                return Err(HashlineError::InvertedRange {
                    start: start.line,
                    end: end.line,
                });
            }
            Ok(Span {
                start: start_index,
                end: end_index + 1,
                replacement,
                kind: "replace_range",
            })
        }
        EditOp::DeleteRange { start, end } => {
            let start_index = resolve_anchor(start, lines)?;
            let end_index = resolve_anchor(end, lines)?;
            if end_index < start_index {
                return Err(HashlineError::InvertedRange {
                    start: start.line,
                    end: end.line,
                });
            }
            Ok(Span {
                start: start_index,
                end: end_index + 1,
                replacement: &[],
                kind: "delete_range",
            })
        }
        EditOp::InsertBefore { at, lines: insert } => {
            let index = resolve_anchor(at, lines)?;
            Ok(Span {
                start: index,
                end: index,
                replacement: insert,
                kind: "insert_before",
            })
        }
        EditOp::InsertAfter { at, lines: insert } => {
            let index = resolve_anchor(at, lines)?;
            Ok(Span {
                start: index + 1,
                end: index + 1,
                replacement: insert,
                kind: "insert_after",
            })
        }
        EditOp::Append { lines: insert } => Ok(Span {
            start: lines.len(),
            end: lines.len(),
            replacement: insert,
            kind: "append",
        }),
    }
}

fn default_terminator(newline: NewlineKind) -> Terminator {
    match newline {
        NewlineKind::Crlf => Terminator::Crlf,
        NewlineKind::Lf | NewlineKind::Mixed | NewlineKind::None => Terminator::Lf,
    }
}

/// Replaces `span` in `lines` with its replacement, giving inserted lines
/// the file's terminator convention.
fn splice<'a>(lines: &mut Vec<RawLine<'a>>, span: &Span<'a>, newline: NewlineKind) {
    let terminator = default_terminator(newline);
    let replacement = span.replacement.iter().map(|content| RawLine {
        content,
        terminator,
    });
    lines.splice(span.start..span.end, replacement);
}
