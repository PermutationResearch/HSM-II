//! Deterministic, pure three-way tree merge for Company OS server-side landing.
//!
//! Clean-room implementation of the Scion Source Control Specification §8.3 ("Three-Way Merge
//! Rules") with content merge engine `line-diff3-v1`. Vocabulary follows spec §4: a tree is a
//! map of file-level paths to entries whose modes correspond to git 100644 / 100755 / 120000
//! (§4.3.2); directories are implied by paths and never stored (§4.3.2: no empty directories).
//!
//! The engine does no I/O, touches no database, and spawns no processes. Given the same
//! inputs it returns the same output, byte for byte: every map is a [`BTreeMap`] (bytewise
//! path order, §4.4) and the line diff runs without a deadline.
//!
//! Conflict markers are never produced (§8.3): conflicts are returned as data.
//!
//! Not implemented here: the §8.3 `redacted` row. Inputs carry content bytes rather than
//! object ids, so a redacted blob cannot be represented or compared; the caller that resolves
//! trees from storage must report `redacted` before invoking this engine.
//!
//! ```
//! use company_os_vcs_merge::{merge_trees, Entry, MergeOptions, MergeOutcome, Tree};
//!
//! let file = |s: &str| Entry::File { bytes: s.as_bytes().to_vec(), executable: false };
//! let base: Tree = [(b"a.txt".to_vec(), file("1\n2\n3\n"))].into();
//! let ours: Tree = [(b"a.txt".to_vec(), file("one\n2\n3\n"))].into();
//! let theirs: Tree = [(b"a.txt".to_vec(), file("1\n2\nthree\n"))].into();
//!
//! let MergeOutcome::Clean(merged) =
//!     merge_trees(&base, &ours, &theirs, &MergeOptions::default()).unwrap()
//! else {
//!     panic!("disjoint edits merge cleanly");
//! };
//! assert_eq!(merged[&b"a.txt".to_vec()], file("one\n2\nthree\n"));
//! ```
#![forbid(unsafe_code)]
#![deny(missing_docs)]

mod text;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

pub use text::{merge_text, split_lines, ConflictHunk, TextMerge};

/// Version of the merge semantics implemented here (spec §8.3 `merge_engine`). Results are a
/// pure function of `(inputs, ENGINE_VERSION)`; any behaviour change must bump it.
pub const ENGINE_VERSION: &str = "line-diff3-v1";

/// Binary heuristic window (spec §8.3, git's heuristic): content is binary when it contains a
/// `0x00` byte within its first this-many bytes.
pub const BINARY_SNIFF_BYTES: usize = 8000;

/// Default `limits.merge_max_text_bytes` (spec §6.1/§6.5: 10 MiB).
pub const DEFAULT_MERGE_MAX_TEXT_BYTES: u64 = 10 * 1024 * 1024;

/// A file-level tree entry. Absence of a path from a [`Tree`] means "no file there"
/// (deleted, relative to another version).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Entry {
    /// Regular (mode 1) or executable (mode 2) file with its full content.
    File {
        /// Raw file bytes, never normalised.
        bytes: Vec<u8>,
        /// Executable bit (git 100755 when true, 100644 when false).
        executable: bool,
    },
    /// Symbolic link (mode 3) with its raw target bytes.
    Symlink {
        /// Raw link target.
        target: Vec<u8>,
    },
    /// A git submodule pointer. Not part of the Scion object model (Appendix A: submodules are
    /// rejected); present only so importers can hand trees over unchanged and get a typed
    /// rejection ([`InvalidInput::Gitlink`]) instead of silent loss.
    Gitlink {
        /// The referenced commit id, opaque.
        commit: Vec<u8>,
    },
}

impl Entry {
    fn summary(&self) -> EntrySummary {
        match self {
            Entry::File { bytes, executable } => EntrySummary {
                mode: if *executable {
                    Mode::Executable
                } else {
                    Mode::File
                },
                size: bytes.len() as u64,
            },
            Entry::Symlink { target } => EntrySummary {
                mode: Mode::Symlink,
                size: target.len() as u64,
            },
            Entry::Gitlink { commit } => EntrySummary {
                mode: Mode::Gitlink,
                size: commit.len() as u64,
            },
        }
    }
}

/// A tree: file-level path (bytes, `/`-separated, spec §4.4) to entry.
pub type Tree = BTreeMap<Vec<u8>, Entry>;

/// Tree-entry mode (spec §4.3.2 modes 1-3; `Gitlink` exists only to describe rejected input).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Mode {
    /// Mode 1, git 100644.
    File,
    /// Mode 2, git 100755.
    Executable,
    /// Mode 3, git 120000.
    Symlink,
    /// git 160000; never accepted.
    Gitlink,
}

/// What a conflict payload says about one side's entry (spec §8.3 `base?/ours?/theirs?`).
/// The full entry is available to the caller from its own input tree at the conflict path.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct EntrySummary {
    /// Entry mode.
    pub mode: Mode,
    /// Content length in bytes (link target length for symlinks).
    pub size: u64,
}

/// Conflict kinds, named as in spec §8.3 (see [`ConflictKind::as_str`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ConflictKind {
    /// `add_add`: absent in base, added on both sides with different entries.
    AddAdd,
    /// `modify_delete`: one side deleted, the other changed the entry.
    ModifyDelete,
    /// `symlink`: any version is a symlink and all three differ (covers file<->symlink type
    /// changes).
    Symlink,
    /// `binary`: ours or theirs is binary or larger than `max_text_bytes`.
    Binary,
    /// `content`: the line-level merge produced at least one conflicting hunk.
    Content,
    /// `file_directory`: the merged result would hold a file at a path that is also a
    /// directory, or below a path that is also a file.
    FileDirectory,
}

impl ConflictKind {
    /// The spec's wire name for this kind.
    pub fn as_str(self) -> &'static str {
        match self {
            ConflictKind::AddAdd => "add_add",
            ConflictKind::ModifyDelete => "modify_delete",
            ConflictKind::Symlink => "symlink",
            ConflictKind::Binary => "binary",
            ConflictKind::Content => "content",
            ConflictKind::FileDirectory => "file_directory",
        }
    }
}

/// One conflicting path (spec §8.3 `{path, kind, base?, ours?, theirs?, hunks?}`).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Conflict {
    /// The conflicting path.
    pub path: Vec<u8>,
    /// Why it conflicts.
    pub kind: ConflictKind,
    /// Base entry at `path`, if any.
    pub base: Option<EntrySummary>,
    /// Ours entry at `path`, if any.
    pub ours: Option<EntrySummary>,
    /// Theirs entry at `path`, if any.
    pub theirs: Option<EntrySummary>,
    /// Line-level conflicting hunks; non-empty only for [`ConflictKind::Content`].
    pub hunks: Vec<ConflictHunk>,
}

/// Result of [`merge_trees`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MergeOutcome {
    /// Every path merged; the complete merged tree.
    Clean(Tree),
    /// At least one path conflicted.
    Conflicted {
        /// Resolutions for every path theirs changed that did *not* conflict
        /// (spec `clean_entries`): `Some` = this entry, `None` = absent. Paths not listed here
        /// and not conflicting keep ours' state.
        clean_entries: BTreeMap<Vec<u8>, Option<Entry>>,
        /// Conflicts, one per path, sorted by path (bytewise).
        conflicts: Vec<Conflict>,
    },
}

/// Which input tree a validation error refers to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TreeSide {
    /// The merge base.
    Base,
    /// Ours (the target the change is rebased onto).
    Ours,
    /// Theirs (the change being rebased).
    Theirs,
}

/// An input tree is not a valid Scion tree; nothing was merged.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum InvalidInput {
    /// A path violates spec §4.4 path rules.
    InvalidPath {
        /// Offending tree.
        tree: TreeSide,
        /// Offending path.
        path: Vec<u8>,
    },
    /// The tree holds an entry at `path` and also at a path below it (a file at a path that is
    /// a directory), which no tree object can encode (§4.3.2).
    FileDirectoryCollision {
        /// Offending tree.
        tree: TreeSide,
        /// The ancestor path that holds an entry.
        path: Vec<u8>,
    },
    /// A gitlink entry; submodules are rejected (spec Appendix A).
    Gitlink {
        /// Offending tree.
        tree: TreeSide,
        /// Offending path.
        path: Vec<u8>,
    },
}

impl fmt::Display for InvalidInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (what, tree, path) = match self {
            InvalidInput::InvalidPath { tree, path } => ("invalid path", tree, path),
            InvalidInput::FileDirectoryCollision { tree, path } => {
                ("entry is also a directory", tree, path)
            }
            InvalidInput::Gitlink { tree, path } => ("gitlink entries are rejected", tree, path),
        };
        write!(
            f,
            "{what} in {tree:?} tree: {}",
            String::from_utf8_lossy(path)
        )
    }
}

impl std::error::Error for InvalidInput {}

/// Merge limits (spec §6.1 `limits`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct MergeOptions {
    /// `limits.merge_max_text_bytes`: a side whose content is longer than this is treated as
    /// binary (conflict `binary`). Content of exactly this length is still text.
    pub max_text_bytes: u64,
}

impl Default for MergeOptions {
    fn default() -> Self {
        MergeOptions {
            max_text_bytes: DEFAULT_MERGE_MAX_TEXT_BYTES,
        }
    }
}

/// Spec §8.3 binary detection: a `0x00` byte within the first [`BINARY_SNIFF_BYTES`] bytes.
/// Invalid UTF-8 alone does not make content binary (the spec defines only the NUL rule).
pub fn is_binary(content: &[u8]) -> bool {
    content.iter().take(BINARY_SNIFF_BYTES).any(|&b| b == 0)
}

/// Validate one path against spec §4.4.
fn valid_path(path: &[u8]) -> bool {
    if path.is_empty() || path.len() > 4096 {
        return false;
    }
    path.split(|&b| b == b'/').all(|name| {
        !name.is_empty()
            && name.len() <= 255
            && !name.contains(&0)
            && name != b"."
            && name != b".."
            && !name.eq_ignore_ascii_case(b".scion")
    })
}

/// Proper ancestors of `path` ("a/b/c" -> "a", "a/b"), shallowest first.
fn ancestors(path: &[u8]) -> impl Iterator<Item = &[u8]> {
    path.iter()
        .enumerate()
        .filter(|(_, &b)| b == b'/')
        .map(move |(i, _)| &path[..i])
}

/// `path/` prefix used to scan a directory's descendants in bytewise order.
fn dir_prefix(path: &[u8]) -> Vec<u8> {
    let mut p = path.to_vec();
    p.push(b'/');
    p
}

fn validate(tree: &Tree, side: TreeSide) -> Result<(), InvalidInput> {
    for (path, entry) in tree {
        if !valid_path(path) {
            return Err(InvalidInput::InvalidPath {
                tree: side,
                path: path.clone(),
            });
        }
        if matches!(entry, Entry::Gitlink { .. }) {
            return Err(InvalidInput::Gitlink {
                tree: side,
                path: path.clone(),
            });
        }
        if let Some(a) = ancestors(path).find(|a| tree.contains_key(*a)) {
            return Err(InvalidInput::FileDirectoryCollision {
                tree: side,
                path: a.to_vec(),
            });
        }
    }
    Ok(())
}

/// Per-path decision before the structural check.
enum PathResult {
    Take(Option<Entry>),
    Conflict(ConflictKind, Vec<ConflictHunk>),
}

/// Spec §8.3 table for one path, rows evaluated in order. `b`, `o`, `t` are the base, ours,
/// and theirs entries (`None` = absent). Gitlinks were rejected by validation.
fn merge_entry(
    b: Option<&Entry>,
    o: Option<&Entry>,
    t: Option<&Entry>,
    opts: &MergeOptions,
) -> PathResult {
    // Row 1: `o == b` -> take `t`.
    if o == b {
        return PathResult::Take(t.cloned());
    }
    // Row 2: `t == b` -> take `o`.
    if t == b {
        return PathResult::Take(o.cloned());
    }
    // Row 3: `o == t` -> take `o` (identical changes apply once; includes identical add/add).
    if o == t {
        return PathResult::Take(o.cloned());
    }
    let (b, o, t) = match (b, o, t) {
        // Row 4: `b` absent, `o` and `t` present and differ -> `add_add`.
        (None, Some(_), Some(_)) => return PathResult::Conflict(ConflictKind::AddAdd, vec![]),
        // Row 5: one of `o`, `t` absent, the other differs from `b` -> `modify_delete`.
        (_, None, _) | (_, _, None) => {
            return PathResult::Conflict(ConflictKind::ModifyDelete, vec![])
        }
        (Some(b), Some(o), Some(t)) => (b, o, t),
    };
    // Row 6: any side is a symlink and sides differ -> `symlink`. Rows 1-3 failed, so all
    // three differ pairwise here; this also covers file <-> symlink type changes.
    let (
        Entry::File {
            bytes: bb,
            executable: bx,
        },
        Entry::File {
            bytes: ob,
            executable: ox,
        },
        Entry::File {
            bytes: tb,
            executable: tx,
        },
    ) = (b, o, t)
    else {
        return PathResult::Conflict(ConflictKind::Symlink, vec![]);
    };
    // Row 7: either side binary or larger than `merge_max_text_bytes` -> `binary`.
    let too_big = |c: &[u8]| c.len() as u64 > opts.max_text_bytes;
    if is_binary(ob) || is_binary(tb) || too_big(ob) || too_big(tb) {
        return PathResult::Conflict(ConflictKind::Binary, vec![]);
    }
    // Row 8 (`redacted`) is not representable here (see crate docs).
    // Row 9: content merge of b, o, t; mode merged by rows 1-3.
    let executable = if ox == bx {
        *tx
    } else {
        // `tx == bx` takes ours; otherwise both flipped the same bool, so `ox == tx`.
        *ox
    };
    match merge_text(bb, ob, tb) {
        TextMerge::Clean(bytes) => PathResult::Take(Some(Entry::File { bytes, executable })),
        TextMerge::Conflict(hunks) => PathResult::Conflict(ConflictKind::Content, hunks),
    }
}

/// Three-way merge of whole trees (spec §8.2 rebase semantics, §8.3 rules).
///
/// `base` is the common ancestor, `ours` the tree being merged onto (`O`, e.g. the ref
/// target), `theirs` the change (`T`). Only paths where `theirs` differs from `base` are
/// examined (spec §8.2); every other path keeps ours' state.
///
/// # Structural (file/directory) conflicts
///
/// Spec §8.3 lists two structural rules ("`t` puts a file at `p` where `O` has a directory at
/// `p`, or a file at an ancestor of `p`"; "`t` deletes `p` while `O` has a directory at `p`").
/// Read literally against the unmodified `O`, they would make a one-sided file->directory
/// restructure in `theirs` conflict with an unrelated change in `ours`, contradicting table
/// rows 1-3 and the §19.4 properties (`o == b` => `t`; `o == t` => `o`). This engine applies
/// them as the tree-validity check of §8.1 rule 6 / §18.2 `apply_delta`: after the per-path
/// table, a resolved file of `theirs`' delta conflicts (`file_directory`) when the merged
/// result would also hold a file below it or at one of its ancestors. Conflicted paths keep
/// ours' state for this check, which is iterated to a fixed point.
///
/// # Errors
///
/// [`InvalidInput`] when any input tree has an invalid path (§4.4), a gitlink, or an entry
/// that is also a directory.
pub fn merge_trees(
    base: &Tree,
    ours: &Tree,
    theirs: &Tree,
    options: &MergeOptions,
) -> Result<MergeOutcome, InvalidInput> {
    validate(base, TreeSide::Base)?;
    validate(ours, TreeSide::Ours)?;
    validate(theirs, TreeSide::Theirs)?;

    // FileDiff(base, theirs): every path whose entry differs (§4.3.4 delta).
    let delta: BTreeSet<&Vec<u8>> = base
        .keys()
        .chain(theirs.keys())
        .filter(|p| base.get(*p) != theirs.get(*p))
        .collect();

    let mut resolved: BTreeMap<Vec<u8>, Option<Entry>> = BTreeMap::new();
    let mut conflicts: BTreeMap<Vec<u8>, (ConflictKind, Vec<ConflictHunk>)> = BTreeMap::new();
    for path in &delta {
        let (b, o, t) = (base.get(*path), ours.get(*path), theirs.get(*path));
        match merge_entry(b, o, t, options) {
            PathResult::Take(e) => {
                resolved.insert((*path).clone(), e);
            }
            PathResult::Conflict(kind, hunks) => {
                conflicts.insert((*path).clone(), (kind, hunks));
            }
        }
    }

    // Structural pass (see doc comment): flag resolved files that collide in the result.
    loop {
        let present = |p: &[u8]| match resolved.get(p) {
            Some(e) => e.is_some(),
            None => ours.contains_key(p),
        };
        let has_descendant = |p: &[u8]| {
            let prefix = dir_prefix(p);
            let in_ours = ours
                .range(prefix.clone()..)
                .take_while(|(k, _)| k.starts_with(&prefix))
                .any(|(k, _)| present(k));
            in_ours
                || resolved
                    .range(prefix.clone()..)
                    .take_while(|(k, _)| k.starts_with(&prefix))
                    .any(|(_, e)| e.is_some())
        };
        let colliding: Vec<Vec<u8>> = resolved
            .iter()
            .filter(|(p, e)| e.is_some() && (ancestors(p).any(|a| present(a)) || has_descendant(p)))
            .map(|(p, _)| p.clone())
            .collect();
        if colliding.is_empty() {
            break;
        }
        for p in colliding {
            resolved.remove(&p);
            conflicts.insert(p, (ConflictKind::FileDirectory, vec![]));
        }
    }

    if conflicts.is_empty() {
        let mut merged = ours.clone();
        for (path, entry) in resolved {
            match entry {
                Some(e) => merged.insert(path, e),
                None => merged.remove(&path),
            };
        }
        return Ok(MergeOutcome::Clean(merged));
    }

    let conflicts = conflicts
        .into_iter()
        .map(|(path, (kind, hunks))| Conflict {
            base: base.get(&path).map(Entry::summary),
            ours: ours.get(&path).map(Entry::summary),
            theirs: theirs.get(&path).map(Entry::summary),
            path,
            kind,
            hunks,
        })
        .collect();
    Ok(MergeOutcome::Conflicted {
        clean_entries: resolved,
        conflicts,
    })
}
