//! Immutable, retained edit history. Blocks retain text, terminators and full
//! line digests. Position, prefix width and newline metadata belong to a version.

use std::sync::Arc;

use crate::edit::prepare_edit;
use crate::snapshot::{
    anchor_bytes, checked_lines, hex, line_digest, newline_kind, LineDigest, RawLine, Terminator,
};
use crate::{
    file_digest, AnchorRef, EditPolicy, EditRequest, HashlineError, LineAnchor, NewlineKind,
    PublishOutcome, Snapshot, SnapshotPolicy,
};

const BLOCK_LINES: usize = 64;

#[derive(Debug)]
struct StoredLine {
    text: Box<str>,
    digest: LineDigest,
    terminator: Terminator,
}

type Block = Arc<[StoredLine]>;

#[derive(Debug)]
struct Version {
    path: String,
    generation: u64,
    fence: String,
    digest: String,
    newline: NewlineKind,
    trailing_newline: bool,
    prefix_bytes: usize,
    line_count: usize,
    blocks: Vec<Block>,
}

/// Immutable snapshot for callers that keep several versions alive.
///
/// Cloning shares the whole version in constant time. Use [`apply_edit_shared`]
/// to share unchanged blocks between versions. Use [`Self::to_snapshot`] only
/// when a complete, owned wire representation is needed.
#[derive(Clone, Debug)]
pub struct SharedSnapshot(Arc<Version>);

impl SharedSnapshot {
    /// Capture the initial version under the same limits as [`crate::take_snapshot`].
    ///
    /// # Errors
    /// Rejects invalid paths, invalid UTF-8 and files over the policy limits.
    pub fn new(
        path: &str,
        bytes: &[u8],
        generation: u64,
        fence: &str,
        policy: &SnapshotPolicy,
    ) -> Result<Self, HashlineError> {
        let lines = checked_lines(path, bytes, policy)?;
        Ok(Self::build(
            path,
            file_digest(bytes),
            generation,
            fence,
            &lines,
            &[],
        ))
    }

    fn build(
        path: &str,
        digest: String,
        generation: u64,
        fence: &str,
        lines: &[RawLine<'_>],
        previous: &[Block],
    ) -> Self {
        let blocks = share_blocks(previous, lines);
        let mut hashes = Vec::with_capacity(lines.len());
        for block in &blocks {
            hashes.extend(block.iter().map(|line| line.digest));
        }
        Self(Arc::new(Version {
            path: path.to_owned(),
            generation,
            fence: fence.to_owned(),
            digest,
            newline: newline_kind(lines),
            trailing_newline: lines
                .last()
                .is_none_or(|l| l.terminator != Terminator::None),
            prefix_bytes: anchor_bytes(hashes),
            line_count: lines.len(),
            blocks,
        }))
    }

    pub(crate) fn raw_lines(&self) -> Vec<RawLine<'_>> {
        let mut lines = Vec::with_capacity(self.line_count());
        for block in &self.0.blocks {
            lines.extend(block.iter().map(|line| RawLine {
                content: &line.text,
                terminator: line.terminator,
            }));
        }
        lines
    }

    /// Digest to bind the next edit request to this version.
    #[must_use]
    pub fn file_digest(&self) -> &str {
        &self.0.digest
    }

    /// Number of addressable lines in this version.
    #[must_use]
    pub fn line_count(&self) -> usize {
        self.0.line_count
    }

    /// Read a 1-based line and its current anchor without copying its text.
    #[must_use]
    pub fn line(&self, number: u32) -> Option<(&str, AnchorRef)> {
        let mut index = number.checked_sub(1)? as usize;
        for block in &self.0.blocks {
            if let Some(line) = block.get(index) {
                return Some((
                    &line.text,
                    AnchorRef {
                        line: number,
                        anchor: hex(&line.digest[..self.0.prefix_bytes]),
                    },
                ));
            }
            index -= block.len();
        }
        None
    }

    /// Materialize all owned strings for serialization or legacy callers.
    #[must_use]
    pub fn to_snapshot(&self) -> Snapshot {
        let v = &self.0;
        let mut lines = Vec::with_capacity(v.line_count);
        for line in v.blocks.iter().flat_map(|block| block.iter()) {
            lines.push(LineAnchor {
                number: u32::try_from(lines.len() + 1).unwrap_or(u32::MAX),
                anchor: hex(&line.digest[..v.prefix_bytes]),
                content: line.text.to_string(),
            });
        }
        Snapshot {
            path: v.path.clone(),
            generation: v.generation,
            fence: v.fence.clone(),
            file_digest: v.digest.clone(),
            newline: v.newline,
            trailing_newline: v.trailing_newline,
            anchor_len: (v.prefix_bytes * 2) as u8,
            lines,
        }
    }
}

/// Apply an edit and retain a shared successor under the current generation
/// and fence. The previous version is only a source of reusable storage.
/// Current bytes and authority tokens must still come from the workspace.
///
/// # Errors
/// Returns the same validation errors as [`crate::apply_edit`].
pub fn apply_edit_shared(
    previous: &SharedSnapshot,
    current_bytes: &[u8],
    current_generation: u64,
    current_fence: &str,
    request: &EditRequest,
    policy: &EditPolicy,
) -> Result<(PublishOutcome, SharedSnapshot), HashlineError> {
    let (result, lines) = prepare_edit(
        current_bytes,
        current_generation,
        current_fence,
        request,
        policy,
        Some(previous),
    )?;
    let next = SharedSnapshot::build(
        &request.path,
        result.proof.new_file_digest.clone(),
        current_generation,
        current_fence,
        &lines,
        &previous.0.blocks,
    );
    Ok((result, next))
}

fn matches_block(block: &Block, lines: &[RawLine<'_>]) -> bool {
    block
        .iter()
        .zip(lines)
        .all(|(old, new)| old.terminator == new.terminator && old.text.as_ref() == new.content)
}

// Match from both ends so inserts and deletions can shift the entire suffix.
// Rebuild the interval between the first and last changed blocks in one pass.
fn share_blocks(previous: &[Block], lines: &[RawLine<'_>]) -> Vec<Block> {
    let mut blocks = Vec::with_capacity(lines.len().div_ceil(BLOCK_LINES));
    let mut start = 0;
    let mut end = lines.len();
    for block in previous {
        if block.len() > end - start || !matches_block(block, &lines[start..]) {
            break;
        }
        blocks.push(Arc::clone(block));
        start += block.len();
    }
    let mut suffix = previous.len();
    while suffix > blocks.len() {
        let block = &previous[suffix - 1];
        if block.len() > end - start || !matches_block(block, &lines[end - block.len()..end]) {
            break;
        }
        suffix -= 1;
        end -= block.len();
    }
    // Fold small neighbors into a nonempty edit. Otherwise repeated appends
    // leave one block pointer per line in every retained version.
    if start < end {
        if let Some(last) = blocks.last().filter(|b| b.len() < BLOCK_LINES / 2) {
            start -= last.len();
            blocks.pop();
        }
        if let Some(first) = previous.get(suffix).filter(|b| b.len() < BLOCK_LINES / 2) {
            end += first.len();
            suffix += 1;
        }
    }
    for chunk in lines[start..end].chunks(BLOCK_LINES) {
        blocks.push(
            chunk
                .iter()
                .map(|line| StoredLine {
                    text: line.content.into(),
                    digest: line_digest(line.content),
                    terminator: line.terminator,
                })
                .collect(),
        );
    }
    blocks.extend_from_slice(&previous[suffix..]);
    blocks
}
