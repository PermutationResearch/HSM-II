//! Line-level three-way content merge (`line-diff3-v1`, spec §8.3 "Content merge").
//!
//! # Line model
//!
//! Content is split into lines on `\n` (byte `0x0A`), each line *retaining* its terminator.
//! A final unterminated line is a line. Nothing is normalised:
//!
//! - `\r\n` content is a line whose bytes end in `\r\n`; the `\r` is ordinary line content.
//!   Changing a line's ending from `\n` to `\r\n` is therefore an edit of that line.
//! - `"a\n"` and `"a"` are different lines, so adding or removing a final newline is an edit
//!   of the last line and merges (or conflicts) like any other one-line edit.
//! - Empty content has zero lines.
//!
//! Because lines keep their terminators, the merged output is the exact concatenation of
//! base/ours/theirs line bytes: merges are byte-exact (spec §19.4).
//!
//! # Hunk rule
//!
//! Diffs `base -> ours` and `base -> theirs` are computed independently with the Myers
//! algorithm from the `similar` crate (`similar::algorithms::myers`, no deadline and no
//! post-pass compaction, so the output is a pure function of the input). Each gap between
//! consecutive matched runs forms one hunk covering a half-open base line range (an
//! insertion has an empty range).
//!
//! Hunks from the two sides whose base ranges overlap, or touch with zero unchanged lines
//! between them, are grouped (transitively) into one cluster. A cluster containing hunks
//! from only one side applies that side. A cluster containing hunks from both sides is clean
//! only when both sides rewrite the cluster's base range to byte-identical lines (the
//! replacement is then applied once); otherwise it is a conflict.

use std::ops::Range;

use std::convert::Infallible;

use similar::algorithms::{myers, DiffHook};

/// One conflicting region of a content merge, as zero-based, half-open **line** ranges into
/// each version (lines as defined in the module docs). Never rendered as conflict markers.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ConflictHunk {
    /// Lines of the base version covered by the conflicting cluster.
    pub base: Range<usize>,
    /// Lines of the ours version that replace `base` on the ours side.
    pub ours: Range<usize>,
    /// Lines of the theirs version that replace `base` on the theirs side.
    pub theirs: Range<usize>,
}

/// Result of [`merge_text`].
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum TextMerge {
    /// Every cluster resolved; the merged bytes.
    Clean(Vec<u8>),
    /// At least one cluster conflicted; every conflicting cluster, in base order.
    Conflict(Vec<ConflictHunk>),
}

/// Split `content` into lines on `\n`, retaining terminators (see module docs).
pub fn split_lines(content: &[u8]) -> Vec<&[u8]> {
    content.split_inclusive(|&b| b == b'\n').collect()
}

/// A contiguous change of one side relative to base.
#[derive(Clone, Debug)]
struct Hunk {
    base: Range<usize>,
    side: Range<usize>,
}

/// Records the matched (equal) runs reported by Myers, in order.
struct Matches(Vec<(usize, usize, usize)>);

impl DiffHook for Matches {
    type Error = Infallible;

    fn equal(&mut self, old_index: usize, new_index: usize, len: usize) -> Result<(), Infallible> {
        if len > 0 {
            self.0.push((old_index, new_index, len));
        }
        Ok(())
    }
}

/// Hunks of `side` against `base`: the gaps between consecutive matched runs of a raw Myers
/// diff. Deriving hunks only from equal runs (which are monotone in both sequences) keeps them
/// sorted and separated by at least one unchanged line. `similar`'s `Compact` post-pass is
/// deliberately not used: it shifts edit ops after the fact, and coalescing its output
/// produced overlapping hunks on repetitive input.
fn hunks(base: &[&[u8]], side: &[&[u8]]) -> Vec<Hunk> {
    let mut matches = Matches(Vec::new());
    let Ok(()) = myers::diff(&mut matches, base, 0..base.len(), side, 0..side.len());
    let mut out = Vec::new();
    let (mut b_at, mut s_at) = (0usize, 0usize);
    let tail = (base.len(), side.len(), 0usize);
    for (b, s, len) in matches.0.into_iter().chain(std::iter::once(tail)) {
        debug_assert!(b >= b_at && s >= s_at, "Myers equal runs are monotone");
        if b > b_at || s > s_at {
            out.push(Hunk {
                base: b_at..b,
                side: s_at..s,
            });
        }
        (b_at, s_at) = (b + len, s + len);
    }
    out
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Ours,
    Theirs,
}

/// Render `base[range]` with `side_hunks` (all inside `range`) applied.
fn render<'a>(
    base: &[&'a [u8]],
    side_lines: &[&'a [u8]],
    range: &Range<usize>,
    side_hunks: &[&Hunk],
) -> Vec<&'a [u8]> {
    let mut out = Vec::new();
    let mut at = range.start;
    for h in side_hunks {
        out.extend_from_slice(&base[at..h.base.start]);
        out.extend_from_slice(&side_lines[h.side.clone()]);
        at = h.base.end;
    }
    out.extend_from_slice(&base[at..range.end]);
    out
}

/// Three-way merge of byte content by lines (spec §8.3 `line-diff3-v1`).
///
/// Pure and deterministic. Does not apply the binary heuristic or size limit; callers that
/// follow §8.3 check those first (as [`crate::merge_trees`] does).
pub fn merge_text(base: &[u8], ours: &[u8], theirs: &[u8]) -> TextMerge {
    let base_l = split_lines(base);
    let ours_l = split_lines(ours);
    let theirs_l = split_lines(theirs);

    let ours_h = hunks(&base_l, &ours_l);
    let theirs_h = hunks(&base_l, &theirs_l);

    // Merge both hunk lists by base start (ties: ours first). Each list is already sorted and
    // internally non-touching (Myers separates same-side hunks by >= 1 equal line).
    let mut all: Vec<(Side, &Hunk)> = Vec::with_capacity(ours_h.len() + theirs_h.len());
    let (mut i, mut j) = (0, 0);
    while i < ours_h.len() || j < theirs_h.len() {
        let take_ours = match (ours_h.get(i), theirs_h.get(j)) {
            (Some(o), Some(t)) => o.base.start <= t.base.start,
            (Some(_), None) => true,
            _ => false,
        };
        if take_ours {
            all.push((Side::Ours, &ours_h[i]));
            i += 1;
        } else {
            all.push((Side::Theirs, &theirs_h[j]));
            j += 1;
        }
    }

    let mut merged: Vec<&[u8]> = Vec::with_capacity(base_l.len());
    let mut conflicts = Vec::new();
    let mut base_at = 0usize;
    // Line offset of each side relative to base, from hunks before the current cluster.
    let (mut ours_shift, mut theirs_shift) = (0isize, 0isize);

    let mut k = 0;
    while k < all.len() {
        // Grow a cluster: a hunk joins when its base start is <= the cluster end, i.e. it
        // overlaps or is adjacent with zero unchanged lines between.
        let mut range = all[k].1.base.clone();
        let mut members = vec![all[k]];
        k += 1;
        while k < all.len() && all[k].1.base.start <= range.end {
            range.end = range.end.max(all[k].1.base.end);
            members.push(all[k]);
            k += 1;
        }
        let ours_in: Vec<&Hunk> = members
            .iter()
            .filter(|(s, _)| *s == Side::Ours)
            .map(|(_, h)| *h)
            .collect();
        let theirs_in: Vec<&Hunk> = members
            .iter()
            .filter(|(s, _)| *s == Side::Theirs)
            .map(|(_, h)| *h)
            .collect();

        merged.extend_from_slice(&base_l[base_at..range.start]);
        let ours_r = render(&base_l, &ours_l, &range, &ours_in);
        let theirs_r = render(&base_l, &theirs_l, &range, &theirs_in);

        if theirs_in.is_empty() {
            merged.extend_from_slice(&ours_r);
        } else if ours_in.is_empty() || ours_r == theirs_r {
            merged.extend_from_slice(&theirs_r);
        } else {
            let ours_start = shifted(range.start, ours_shift);
            let theirs_start = shifted(range.start, theirs_shift);
            conflicts.push(ConflictHunk {
                base: range.clone(),
                ours: ours_start..ours_start + ours_r.len(),
                theirs: theirs_start..theirs_start + theirs_r.len(),
            });
        }
        ours_shift += ours_r.len() as isize - range.len() as isize;
        theirs_shift += theirs_r.len() as isize - range.len() as isize;
        base_at = range.end;
    }
    merged.extend_from_slice(&base_l[base_at..]);

    if conflicts.is_empty() {
        TextMerge::Clean(merged.concat())
    } else {
        TextMerge::Conflict(conflicts)
    }
}

fn shifted(base_index: usize, shift: isize) -> usize {
    // A side's line index never goes negative: shift sums (side_len - base_len) over earlier
    // clusters, each of which starts at or after the previous cluster's base end.
    base_index.checked_add_signed(shift).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_lines_retains_terminators_and_final_unterminated_line() {
        assert_eq!(split_lines(b""), Vec::<&[u8]>::new());
        assert_eq!(split_lines(b"a"), vec![&b"a"[..]]);
        assert_eq!(split_lines(b"a\n"), vec![&b"a\n"[..]]);
        assert_eq!(split_lines(b"a\r\nb"), vec![&b"a\r\n"[..], &b"b"[..]]);
        assert_eq!(split_lines(b"\n\n"), vec![&b"\n"[..], &b"\n"[..]]);
    }
}
