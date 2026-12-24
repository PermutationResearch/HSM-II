mod common;

use common::Fixture;
use company_os_code_index::merkle::{Changes, Tree};
use std::fs;

fn scan(fixture: &Fixture, previous: &Tree) -> Tree {
    Tree::scan(&fixture.root, previous).unwrap()
}

#[test]
fn reports_exactly_the_files_that_changed() {
    let f = Fixture::new(&[("a.rs", "a"), ("src/b.rs", "b"), ("src/deep/c.rs", "c")]);
    let first = scan(&f, &Tree::default());
    assert!(
        first.changes_to(&scan(&f, &first)).is_empty(),
        "unchanged tree"
    );

    f.write("a.rs", "edited");
    f.write("src/new.rs", "n");
    fs::remove_file(f.root.join("src/b.rs")).unwrap();
    fs::rename(f.root.join("src/deep/c.rs"), f.root.join("src/deep/d.rs")).unwrap();
    assert_eq!(
        first.changes_to(&scan(&f, &first)),
        Changes {
            upserted: vec!["a.rs".into(), "src/deep/d.rs".into(), "src/new.rs".into()],
            removed: vec!["src/b.rs".into(), "src/deep/c.rs".into()],
        }
    );
}

#[test]
fn a_change_moves_only_the_hashes_above_it() {
    let f = Fixture::new(&[("left/a.rs", "a"), ("right/deep/b.rs", "b")]);
    let before = scan(&f, &Tree::default());
    f.write("right/deep/b.rs", "changed");
    let (old, new) = (
        before.directory_hashes(),
        scan(&f, &before).directory_hashes(),
    );
    let moved: Vec<&str> = old
        .iter()
        .filter(|(dir, hash)| new[*dir] != **hash)
        .map(|(dir, _)| dir.as_str())
        .collect();
    assert_eq!(moved, ["", "right", "right/deep"]);
}

#[test]
fn same_content_gives_the_same_root_hash_anywhere() {
    let files = [("a.rs", "a"), ("src/b.rs", "b")];
    let (one, two) = (Fixture::new(&files), Fixture::new(&files));
    let root = |f: &Fixture| scan(f, &Tree::default()).root_hash();
    assert_eq!(root(&one), root(&two));
}

#[test]
fn never_reads_ignored_secret_binary_or_linked_files() {
    let f = Fixture::new(&[
        ("keep.rs", "k"),
        (".env.example", "NAME=value"),
        (".gitignore", "build/\n"),
        ("build/out.rs", "generated"),
        (".env", "TOKEN=x"),
        (".env.local", "TOKEN=x"),
        ("certs/server.key", "private"),
        ("image.dat", "a\0b"),
        (".git/config", "[core]"),
    ]);
    let outside = f.dir.path().join("outside.rs");
    fs::write(&outside, "outside").unwrap();
    std::os::unix::fs::symlink(&outside, f.root.join("link.rs")).unwrap();
    let tree = scan(&f, &Tree::default());
    let paths: Vec<&str> = tree.files.keys().map(String::as_str).collect();
    assert_eq!(paths, [".env.example", ".gitignore", "keep.rs"]);
}
