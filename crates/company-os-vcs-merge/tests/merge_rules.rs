//! Behaviour tests for the public merge API, one per spec §8.3 rule plus the line-merge,
//! line-ending, binary, structural, validation, and determinism cases.

use company_os_vcs_merge::{
    is_binary, merge_text, merge_trees, ConflictHunk, ConflictKind, Entry, EntrySummary,
    InvalidInput, MergeOptions, MergeOutcome, Mode, TextMerge, Tree, TreeSide, BINARY_SNIFF_BYTES,
    ENGINE_VERSION,
};

fn f(s: &str) -> Entry {
    Entry::File {
        bytes: s.as_bytes().to_vec(),
        executable: false,
    }
}

fn fb(bytes: Vec<u8>) -> Entry {
    Entry::File {
        bytes,
        executable: false,
    }
}

fn exe(s: &str) -> Entry {
    Entry::File {
        bytes: s.as_bytes().to_vec(),
        executable: true,
    }
}

fn link(s: &str) -> Entry {
    Entry::Symlink {
        target: s.as_bytes().to_vec(),
    }
}

fn tree(entries: &[(&str, Entry)]) -> Tree {
    entries
        .iter()
        .map(|(p, e)| (p.as_bytes().to_vec(), e.clone()))
        .collect()
}

/// Single-path tree, or empty when `e` is `None`.
fn one(e: Option<Entry>) -> Tree {
    e.map(|e| tree(&[("p", e)])).unwrap_or_default()
}

fn merge_with(b: &Tree, o: &Tree, t: &Tree, opts: &MergeOptions) -> MergeOutcome {
    merge_trees(b, o, t, opts).expect("valid input trees")
}

fn merge(b: &Tree, o: &Tree, t: &Tree) -> MergeOutcome {
    merge_with(b, o, t, &MergeOptions::default())
}

fn clean(b: &Tree, o: &Tree, t: &Tree) -> Tree {
    match merge(b, o, t) {
        MergeOutcome::Clean(tree) => tree,
        other => panic!("expected clean merge, got {other:?}"),
    }
}

fn conflict_kinds(outcome: &MergeOutcome) -> Vec<(String, ConflictKind)> {
    match outcome {
        MergeOutcome::Conflicted { conflicts, .. } => conflicts
            .iter()
            .map(|c| (String::from_utf8_lossy(&c.path).into_owned(), c.kind))
            .collect(),
        MergeOutcome::Clean(tree) => panic!("expected conflict, got clean {tree:?}"),
    }
}

/// Single-path merge resolved through the tree API: `Ok(entry)` or `Err(kind)`.
fn path_merge(
    b: Option<Entry>,
    o: Option<Entry>,
    t: Option<Entry>,
) -> Result<Option<Entry>, ConflictKind> {
    match merge(&one(b), &one(o), &one(t)) {
        MergeOutcome::Clean(tree) => Ok(tree.get(&b"p".to_vec()).cloned()),
        MergeOutcome::Conflicted { conflicts, .. } => {
            assert_eq!(conflicts.len(), 1, "single-path merge: {conflicts:?}");
            Err(conflicts[0].kind)
        }
    }
}

fn text_clean(b: &str, o: &str, t: &str) -> String {
    match merge_text(b.as_bytes(), o.as_bytes(), t.as_bytes()) {
        TextMerge::Clean(bytes) => String::from_utf8(bytes).expect("utf8 test data"),
        TextMerge::Conflict(h) => panic!("expected clean text merge, got conflict {h:?}"),
    }
}

fn text_conflict(b: &str, o: &str, t: &str) -> Vec<ConflictHunk> {
    match merge_text(b.as_bytes(), o.as_bytes(), t.as_bytes()) {
        TextMerge::Conflict(h) => h,
        TextMerge::Clean(bytes) => panic!(
            "expected text conflict, got clean {:?}",
            String::from_utf8_lossy(&bytes)
        ),
    }
}

// ---------------------------------------------------------------------------------------
// §8.3 table, one test per row, evaluated in order.
// ---------------------------------------------------------------------------------------

#[test]
fn row1_ours_unchanged_takes_theirs() {
    let base = Some(f("a\n"));
    assert_eq!(
        path_merge(base.clone(), base.clone(), Some(f("b\n"))),
        Ok(Some(f("b\n"))),
        "theirs modification wins"
    );
    assert_eq!(
        path_merge(base.clone(), base.clone(), None),
        Ok(None),
        "theirs deletion wins"
    );
    assert_eq!(
        path_merge(None, None, Some(f("new\n"))),
        Ok(Some(f("new\n"))),
        "theirs addition wins"
    );
}

#[test]
fn row2_theirs_unchanged_takes_ours() {
    let base = Some(f("a\n"));
    assert_eq!(
        path_merge(base.clone(), Some(f("b\n")), base.clone()),
        Ok(Some(f("b\n")))
    );
    assert_eq!(path_merge(base.clone(), None, base.clone()), Ok(None));
}

#[test]
fn row3_identical_changes_apply_once() {
    let base = Some(f("a\n"));
    assert_eq!(
        path_merge(base.clone(), Some(f("b\n")), Some(f("b\n"))),
        Ok(Some(f("b\n"))),
        "identical modification"
    );
    assert_eq!(
        path_merge(base, None, None),
        Ok(None),
        "both deleted (path absent from theirs delta result)"
    );
    assert_eq!(
        path_merge(None, Some(f("same\n")), Some(f("same\n"))),
        Ok(Some(f("same\n"))),
        "identical add/add takes once"
    );
}

#[test]
fn row4_add_add_different_conflicts() {
    assert_eq!(
        path_merge(None, Some(f("ours\n")), Some(f("theirs\n"))),
        Err(ConflictKind::AddAdd)
    );
    // Table order: add_add precedes symlink even when both adds are symlinks.
    assert_eq!(
        path_merge(None, Some(link("x")), Some(link("y"))),
        Err(ConflictKind::AddAdd)
    );
}

#[test]
fn row5_modify_delete_conflicts_both_directions() {
    let base = Some(f("a\n"));
    assert_eq!(
        path_merge(base.clone(), None, Some(f("changed\n"))),
        Err(ConflictKind::ModifyDelete),
        "ours deleted, theirs modified"
    );
    assert_eq!(
        path_merge(base, Some(f("changed\n")), None),
        Err(ConflictKind::ModifyDelete),
        "ours modified, theirs deleted"
    );
}

#[test]
fn row6_symlink_conflicts_when_all_differ() {
    assert_eq!(
        path_merge(Some(link("a")), Some(link("b")), Some(link("c"))),
        Err(ConflictKind::Symlink),
        "both retarget differently"
    );
    assert_eq!(
        path_merge(Some(f("a\n")), Some(link("target")), Some(f("b\n"))),
        Err(ConflictKind::Symlink),
        "type change file->symlink vs content change"
    );
    assert_eq!(
        path_merge(Some(link("a")), Some(link("a")), Some(link("b"))),
        Ok(Some(link("b"))),
        "one-sided retarget is row 1, not a conflict"
    );
    assert_eq!(
        path_merge(Some(f("a\n")), Some(f("a\n")), Some(link("t"))),
        Ok(Some(link("t"))),
        "one-sided type change is row 1"
    );
}

#[test]
fn row7_binary_side_conflicts() {
    let base = Some(f("a\nb\n"));
    assert_eq!(
        path_merge(
            base.clone(),
            Some(fb(b"a\0\nb\n".to_vec())),
            Some(f("a\nB\n"))
        ),
        Err(ConflictKind::Binary),
        "ours binary"
    );
    assert_eq!(
        path_merge(
            base.clone(),
            Some(f("A\nb\n")),
            Some(fb(b"a\nb\0\n".to_vec()))
        ),
        Err(ConflictKind::Binary),
        "theirs binary"
    );
    // One-sided binary change is row 1, never reaching the binary rule.
    assert_eq!(
        path_merge(base.clone(), base, Some(fb(vec![0, 1, 2]))),
        Ok(Some(fb(vec![0, 1, 2])))
    );
}

#[test]
fn row7_max_text_bytes_boundary() {
    let b = one(Some(f("1\n2\n3\n")));
    let o = one(Some(f("X\n2\n3\n"))); // 6 bytes
    let t = one(Some(f("1\n2\nY\n"))); // 6 bytes
    let at_limit = MergeOptions { max_text_bytes: 6 };
    assert!(
        matches!(merge_with(&b, &o, &t, &at_limit), MergeOutcome::Clean(_)),
        "content of exactly max_text_bytes is text"
    );
    let below = MergeOptions { max_text_bytes: 5 };
    assert_eq!(
        conflict_kinds(&merge_with(&b, &o, &t, &below)),
        vec![("p".to_string(), ConflictKind::Binary)],
        "content longer than max_text_bytes is binary"
    );
}

#[test]
fn row9_content_merge_clean_and_conflict() {
    let b = Some(f("1\n2\n3\n"));
    assert_eq!(
        path_merge(b.clone(), Some(f("one\n2\n3\n")), Some(f("1\n2\nthree\n"))),
        Ok(Some(f("one\n2\nthree\n")))
    );
    let out = merge(
        &one(b),
        &one(Some(f("1\nours\n3\n"))),
        &one(Some(f("1\ntheirs\n3\n"))),
    );
    let MergeOutcome::Conflicted { conflicts, .. } = out else {
        panic!("same-line edit must conflict");
    };
    assert_eq!(conflicts.len(), 1);
    let c = &conflicts[0];
    assert_eq!(c.kind, ConflictKind::Content);
    assert_eq!(
        c.hunks,
        vec![ConflictHunk {
            base: 1..2,
            ours: 1..2,
            theirs: 1..2
        }]
    );
    let summary = |size| {
        Some(EntrySummary {
            mode: Mode::File,
            size,
        })
    };
    assert_eq!(
        (c.base, c.ours, c.theirs),
        (summary(6), summary(9), summary(11))
    );
}

#[test]
fn mode_merges_by_first_three_rows_alongside_content() {
    // Ours flips the executable bit, theirs edits content: both apply.
    assert_eq!(
        path_merge(Some(f("a\n")), Some(exe("a\n")), Some(f("b\n"))),
        Ok(Some(exe("b\n")))
    );
    // Theirs flips the bit only, ours edits content: both apply.
    assert_eq!(
        path_merge(Some(f("a\n")), Some(f("b\n")), Some(exe("a\n"))),
        Ok(Some(exe("b\n")))
    );
    // Executable-only change on one side, nothing on the other: row 1/2.
    assert_eq!(
        path_merge(Some(f("a\n")), Some(f("a\n")), Some(exe("a\n"))),
        Ok(Some(exe("a\n")))
    );
}

// ---------------------------------------------------------------------------------------
// Structural (file/directory) rules.
// ---------------------------------------------------------------------------------------

#[test]
fn theirs_file_where_ours_has_directory_conflicts() {
    let b = tree(&[]);
    let o = tree(&[("p/x", f("x\n"))]);
    let t = tree(&[("p", f("file\n"))]);
    assert_eq!(
        conflict_kinds(&merge(&b, &o, &t)),
        vec![("p".to_string(), ConflictKind::FileDirectory)]
    );
}

#[test]
fn theirs_file_below_ours_file_conflicts() {
    let b = tree(&[]);
    let o = tree(&[("a", f("file\n"))]);
    let t = tree(&[("a/b", f("nested\n"))]);
    assert_eq!(
        conflict_kinds(&merge(&b, &o, &t)),
        vec![("a/b".to_string(), ConflictKind::FileDirectory)]
    );
}

#[test]
fn one_sided_file_to_directory_restructure_merges() {
    let b = tree(&[("a", f("file\n")), ("z", f("1\n"))]);
    let o = tree(&[("a", f("file\n")), ("z", f("2\n"))]);
    let t = tree(&[("a/b", f("nested\n")), ("z", f("1\n"))]);
    assert_eq!(
        clean(&b, &o, &t),
        tree(&[("a/b", f("nested\n")), ("z", f("2\n"))])
    );
}

#[test]
fn both_delete_file_ours_adds_directory_merges() {
    // Documented deviation from a literal reading of "t deletes p while O has a directory at
    // p": both sides deleted file p, so row 3 applies and ours' directory survives.
    let b = tree(&[("p", f("file\n"))]);
    let o = tree(&[("p/x", f("x\n"))]);
    let t = tree(&[]);
    assert_eq!(clean(&b, &o, &t), tree(&[("p/x", f("x\n"))]));
}

#[test]
fn modify_vs_restructure_reports_both_conflicts() {
    let b = tree(&[("a", f("file\n"))]);
    let o = tree(&[("a", f("modified\n"))]);
    let t = tree(&[("a/b", f("nested\n"))]);
    assert_eq!(
        conflict_kinds(&merge(&b, &o, &t)),
        vec![
            ("a".to_string(), ConflictKind::ModifyDelete),
            ("a/b".to_string(), ConflictKind::FileDirectory),
        ]
    );
}

#[test]
fn conflicted_outcome_carries_clean_entries_for_theirs_delta_only() {
    let b = tree(&[("c", f("1\n")), ("k", f("k\n")), ("o", f("o\n"))]);
    let o = tree(&[("c", f("ours\n")), ("k", f("k\n")), ("o", f("O\n"))]);
    let t = tree(&[("c", f("theirs\n")), ("k", f("K\n")), ("o", f("o\n"))]);
    let MergeOutcome::Conflicted {
        clean_entries,
        conflicts,
    } = merge(&b, &o, &t)
    else {
        panic!("c conflicts");
    };
    assert_eq!(conflicts.len(), 1);
    assert_eq!(conflicts[0].path, b"c".to_vec());
    assert_eq!(
        clean_entries,
        [(b"k".to_vec(), Some(f("K\n")))].into(),
        "only theirs-changed, non-conflicting paths; ours-only path o is implicit"
    );
}

// ---------------------------------------------------------------------------------------
// Input validation.
// ---------------------------------------------------------------------------------------

#[test]
fn invalid_paths_are_rejected() {
    let long_name = "n".repeat(256);
    for bad in [
        "",
        "/a",
        "a/",
        "a//b",
        ".",
        "a/..",
        ".scion",
        "x/.SCION",
        "a\0b",
        long_name.as_str(),
    ] {
        let t = tree(&[(bad, f("x"))]);
        assert_eq!(
            merge_trees(&Tree::new(), &Tree::new(), &t, &MergeOptions::default()),
            Err(InvalidInput::InvalidPath {
                tree: TreeSide::Theirs,
                path: bad.as_bytes().to_vec()
            }),
            "path {bad:?}"
        );
    }
    let ok_name = "n".repeat(255);
    let t = tree(&[(ok_name.as_str(), f("x")), (".scionx", f("y"))]);
    assert!(merge_trees(&Tree::new(), &Tree::new(), &t, &MergeOptions::default()).is_ok());
}

#[test]
fn gitlinks_are_rejected() {
    let o = tree(&[(
        "sub",
        Entry::Gitlink {
            commit: b"abc".to_vec(),
        },
    )]);
    assert_eq!(
        merge_trees(&Tree::new(), &o, &Tree::new(), &MergeOptions::default()),
        Err(InvalidInput::Gitlink {
            tree: TreeSide::Ours,
            path: b"sub".to_vec()
        })
    );
}

#[test]
fn input_tree_with_file_and_directory_at_same_path_is_rejected() {
    let b = tree(&[("a", f("x")), ("a/b", f("y"))]);
    assert_eq!(
        merge_trees(&b, &Tree::new(), &Tree::new(), &MergeOptions::default()),
        Err(InvalidInput::FileDirectoryCollision {
            tree: TreeSide::Base,
            path: b"a".to_vec()
        })
    );
}

// ---------------------------------------------------------------------------------------
// Line-level merge.
// ---------------------------------------------------------------------------------------

#[test]
fn disjoint_edits_merge() {
    assert_eq!(
        text_clean("a\nb\nc\nd\ne\n", "A\nb\nc\nd\ne\n", "a\nb\nc\nd\nE\n"),
        "A\nb\nc\nd\nE\n"
    );
}

#[test]
fn edits_separated_by_one_unchanged_line_merge() {
    assert_eq!(
        text_clean("a\nb\nc\n", "A\nb\nc\n", "a\nb\nC\n"),
        "A\nb\nC\n"
    );
}

#[test]
fn same_line_edits_conflict() {
    assert_eq!(
        text_conflict("a\nb\nc\n", "a\nX\nc\n", "a\nY\nc\n"),
        vec![ConflictHunk {
            base: 1..2,
            ours: 1..2,
            theirs: 1..2
        }]
    );
}

#[test]
fn adjacent_hunks_conflict() {
    // Lines 0 and 1 changed by different sides: zero unchanged lines between.
    assert_eq!(
        text_conflict("a\nb\nc\n", "A\nb\nc\n", "a\nB\nc\n"),
        vec![ConflictHunk {
            base: 0..2,
            ours: 0..2,
            theirs: 0..2
        }]
    );
}

#[test]
fn transitively_touching_hunks_form_one_conflict() {
    // ours edits lines 0 and 2, theirs edits line 1: one cluster over base 0..3.
    let hunks = text_conflict("a\nb\nc\nd\n", "A\nb\nC\nd\n", "a\nB\nc\nd\n");
    assert_eq!(
        hunks,
        vec![ConflictHunk {
            base: 0..3,
            ours: 0..3,
            theirs: 0..3
        }]
    );
}

#[test]
fn conflict_hunk_ranges_track_earlier_size_changes() {
    // Ours inserts two lines at the top (clean) and edits d; theirs edits d differently.
    let hunks = text_conflict("a\nb\nc\nd\n", "x\ny\na\nb\nc\nD1\n", "a\nb\nc\nD2\n");
    assert_eq!(
        hunks,
        vec![ConflictHunk {
            base: 3..4,
            ours: 5..6,
            theirs: 3..4
        }]
    );
}

#[test]
fn identical_hunks_apply_once() {
    assert_eq!(
        text_clean("a\nb\nc\n", "a\nX\nc\n", "a\nX\nc\nd\n"),
        "a\nX\nc\nd\n"
    );
}

#[test]
fn insert_at_start_and_end() {
    assert_eq!(
        text_clean("a\nb\nc\n", "top\na\nb\nc\n", "a\nb\nc\nbottom\n"),
        "top\na\nb\nc\nbottom\n",
        "one side inserts at start, other at end"
    );
    assert_eq!(
        text_clean("a\nb\n", "top\na\nb\n", "top\na\nb\n"),
        "top\na\nb\n",
        "identical start insertions apply once"
    );
    assert_eq!(
        text_conflict("a\nb\n", "x\na\nb\n", "y\na\nb\n"),
        vec![ConflictHunk {
            base: 0..0,
            ours: 0..1,
            theirs: 0..1
        }],
        "different insertions at the same point conflict"
    );
    assert_eq!(
        text_conflict("a\nb\n", "a\nb\nx\n", "a\nb\ny\n"),
        vec![ConflictHunk {
            base: 2..2,
            ours: 2..3,
            theirs: 2..3
        }],
        "different appends conflict"
    );
}

#[test]
fn insertion_adjacent_to_edit_conflicts() {
    // Theirs inserts right after the line ours edits: adjacent, zero unchanged lines between.
    text_conflict("a\nb\nc\n", "a\nB\nc\n", "a\nb\nnew\nc\n");
}

#[test]
fn delete_vs_modify() {
    text_conflict("a\nb\nc\n", "a\nc\n", "a\nB\nc\n");
    assert_eq!(
        text_clean("a\nb\nc\nd\ne\n", "a\nc\nd\ne\n", "a\nb\nc\nd\nE\n"),
        "a\nc\nd\nE\n",
        "delete and a distant modify merge"
    );
}

#[test]
fn empty_files() {
    assert_eq!(
        text_clean("", "a\n", ""),
        "a\n",
        "one side fills empty base"
    );
    assert_eq!(
        text_conflict("", "a\n", "b\n"),
        vec![ConflictHunk {
            base: 0..0,
            ours: 0..1,
            theirs: 0..1
        }]
    );
    assert_eq!(
        text_clean("a\n", "", "a\n"),
        "",
        "one side empties the file"
    );
    text_conflict("a\n", "", "b\n");
    // Through the tree API: an empty base file is still a present entry (not add/add).
    assert_eq!(
        path_merge(Some(f("")), Some(f("a\n")), Some(f("b\n"))),
        Err(ConflictKind::Content)
    );
}

#[test]
fn crlf_lines_merge_byte_exactly() {
    assert_eq!(
        text_clean(
            "a\r\nb\r\nc\r\nd\r\n",
            "A\r\nb\r\nc\r\nd\r\n",
            "a\r\nb\r\nc\r\nD\r\n"
        ),
        "A\r\nb\r\nc\r\nD\r\n"
    );
    // A line-ending change is a line edit; it merges with a distant edit verbatim (mixed
    // endings are preserved, never normalised).
    assert_eq!(
        text_clean("a\r\nb\r\nc\r\n", "a\nb\r\nc\r\n", "a\r\nb\r\nC\r\n"),
        "a\nb\r\nC\r\n"
    );
    // Same line: CRLF->LF on one side vs a content edit on the other conflicts.
    text_conflict("a\r\nb\r\n", "a\nb\r\n", "A\r\nb\r\n");
}

#[test]
fn final_newline_differences() {
    assert_eq!(
        text_clean("a\nm\nb", "A\nm\nb", "a\nm\nb\n"),
        "A\nm\nb\n",
        "adding a final newline merges with a distant edit"
    );
    assert_eq!(
        text_clean("a\nb", "a\nb\n", "a\nb\n"),
        "a\nb\n",
        "both add the final newline: applied once"
    );
    text_conflict("a\nb", "a\nb\n", "a\nB");
    assert_eq!(
        text_clean("a\nm\nb\n", "A\nm\nb\n", "a\nm\nb"),
        "A\nm\nb",
        "removing the final newline merges with a distant edit"
    );
    assert_eq!(
        text_clean("x\ny\nz", "X\ny\nz", "x\ny\nz\nw"),
        "X\ny\nz\nw",
        "append after an unterminated line"
    );
}

// ---------------------------------------------------------------------------------------
// Binary heuristic.
// ---------------------------------------------------------------------------------------

#[test]
fn binary_heuristic_boundary() {
    assert_eq!(BINARY_SNIFF_BYTES, 8000);
    let mut at_7999 = vec![b'a'; 9000];
    at_7999[7999] = 0;
    let mut at_8000 = vec![b'a'; 9000];
    at_8000[8000] = 0;
    assert!(is_binary(&at_7999), "NUL at byte 7999 is binary");
    assert!(!is_binary(&at_8000), "NUL at byte 8000 is text");
    assert!(!is_binary("caf\u{e9} \u{1F600}".as_bytes()));
    assert!(
        !is_binary(&[0xff, 0xfe, b'\n']),
        "invalid UTF-8 alone is not binary"
    );
    assert!(!is_binary(b""));
}

#[test]
fn nul_past_sniff_window_merges_as_text() {
    let mut base = b"a\nb\nc\n".to_vec();
    base.extend(vec![b'x'; 8000]);
    base.extend(b"\0tail\n");
    let mut ours = base.clone();
    ours[0] = b'A';
    let mut theirs = base.clone();
    theirs[4] = b'C';
    let mut expected = base.clone();
    expected[0] = b'A';
    expected[4] = b'C';
    assert_eq!(
        path_merge(Some(fb(base)), Some(fb(ours)), Some(fb(theirs))),
        Ok(Some(fb(expected)))
    );
}

// ---------------------------------------------------------------------------------------
// Determinism.
// ---------------------------------------------------------------------------------------

/// Deterministic pseudo-random line content (LCG; no external RNG).
fn synth(seed: u64, lines: usize) -> Vec<u8> {
    let mut s = seed;
    let mut out = Vec::new();
    for _ in 0..lines {
        s = s
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        out.extend(format!("line {}\n", (s >> 33) % 7).into_bytes());
    }
    out
}

#[test]
fn one_sided_and_identical_changes_reproduce_the_changed_side() {
    // Repetitive content (7 distinct lines) stresses Myers tie-breaking and hunk extraction;
    // these inputs once made the hunk builder emit overlapping hunks and panic.
    for seed in 0..300u64 {
        let b = synth(seed, 40);
        let x = synth(seed * 7 + 3, 45);
        let clean = TextMerge::Clean(x.clone());
        assert_eq!(
            merge_text(&b, &x, &b),
            clean,
            "seed {seed}: ours-only change"
        );
        assert_eq!(
            merge_text(&b, &b, &x),
            clean,
            "seed {seed}: theirs-only change"
        );
        assert_eq!(
            merge_text(&b, &x, &x),
            clean,
            "seed {seed}: identical change"
        );
    }
}

#[test]
fn merges_are_deterministic() {
    assert_eq!(ENGINE_VERSION, "line-diff3-v1");
    let mut b = Tree::new();
    let mut o = Tree::new();
    let mut t = Tree::new();
    for i in 0..40u64 {
        let path = format!("dir{}/file{i}.txt", i % 5).into_bytes();
        b.insert(path.clone(), fb(synth(i, 60)));
        o.insert(path.clone(), fb(synth(i * 31 + 1, 60)));
        t.insert(path, fb(synth(i * 17 + 2, 60)));
    }
    let first = merge(&b, &o, &t);
    let second = merge(&b, &o, &t);
    assert_eq!(first, second);
    assert_eq!(format!("{first:?}"), format!("{second:?}"));

    // A clean merge with real content rewrites is byte-identical across runs too.
    let base = synth(7, 200);
    let mut ours = b"header\n".to_vec();
    ours.extend_from_slice(&base);
    let mut theirs = base.clone();
    theirs.extend_from_slice(b"footer\n");
    let run = || merge_text(&base, &ours, &theirs);
    let (r1, r2) = (run(), run());
    assert_eq!(r1, r2);
    let TextMerge::Clean(bytes) = r1 else {
        panic!("header/footer merge is clean");
    };
    let mut expected = b"header\n".to_vec();
    expected.extend_from_slice(&base);
    expected.extend_from_slice(b"footer\n");
    assert_eq!(bytes, expected);
}
