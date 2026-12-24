mod common;

use common::{FakeEmbedder, Fixture};
use company_os_code_index::embed::Embedder;
use company_os_code_index::grep::{grep, Match};
use company_os_code_index::search::{search, Mode, Query, Results};
use company_os_code_index::store::Store;
use company_os_code_index::sync::{embed_missing, sync, SyncReport};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

const HELLO: &str = "fn say_hello() {\n    println!(\"hello\");\n}\n";
const INVOICE: &str = "fn total_invoice(lines: &[u64]) -> u64 {\n    lines.iter().sum()\n}\n";

fn embed(store: &mut Store, root: &Path, model: &FakeEmbedder) -> anyhow::Result<usize> {
    let (namespace, _) = sync(store, root)?;
    embed_missing(store, namespace, root, model, usize::MAX, |_, _| {})
}

fn find(store: &Store, root: &Path, text: &str, mode: Mode, model: &dyn Embedder) -> Results {
    find_within(store, root, text, mode, model, None)
}

fn find_within(
    store: &Store,
    root: &Path,
    text: &str,
    mode: Mode,
    model: &dyn Embedder,
    within: Option<&str>,
) -> Results {
    let namespace = store.namespace(root).unwrap().unwrap();
    let query = Query {
        text,
        mode,
        within,
        limit: 10,
    };
    search(store, namespace, root, model, query).unwrap()
}

fn paths(results: &Results) -> Vec<&str> {
    results.hits.iter().map(|hit| hit.path.as_str()).collect()
}

#[test]
fn sync_updates_only_what_changed() {
    let f = Fixture::new(&[("a.rs", HELLO), ("b.rs", INVOICE)]);
    let mut store = f.store();
    let report = |files, updated, removed| SyncReport {
        files,
        updated,
        removed,
    };
    assert_eq!(sync(&mut store, &f.root).unwrap().1, report(2, 2, 0));
    assert_eq!(sync(&mut store, &f.root).unwrap().1, report(2, 0, 0));
    f.write("a.rs", "fn renamed_thing() {}\n");
    fs::remove_file(f.root.join("b.rs")).unwrap();
    assert_eq!(sync(&mut store, &f.root).unwrap().1, report(1, 1, 1));
    let model = FakeEmbedder::default();
    assert!(find(&store, &f.root, "invoice", Mode::Keyword, &model)
        .hits
        .is_empty());
    assert_eq!(
        paths(&find(&store, &f.root, "renamed", Mode::Keyword, &model)),
        ["a.rs"]
    );
}

#[test]
fn a_second_checkout_reuses_every_vector() {
    let files = [("a.rs", HELLO), ("b.rs", INVOICE)];
    let (one, two) = (Fixture::new(&files), Fixture::new(&files));
    let mut store = one.store();
    let model = FakeEmbedder::default();
    assert_eq!(embed(&mut store, &one.root, &model).unwrap(), 2);
    assert_eq!(embed(&mut store, &two.root, &model).unwrap(), 0);
    assert_eq!(model.texts.get(), 2);
    let hits = find(&store, &two.root, "greeting", Mode::Vector, &model);
    assert_eq!(hits.hits[0].path, "a.rs");
}

#[test]
fn forgetting_one_checkout_keeps_the_other_searchable() {
    let files = [("a.rs", HELLO)];
    let (one, two) = (Fixture::new(&files), Fixture::new(&files));
    let mut store = one.store();
    let model = FakeEmbedder::default();
    embed(&mut store, &one.root, &model).unwrap();
    embed(&mut store, &two.root, &model).unwrap();
    let first = store.namespace(&one.root).unwrap().unwrap();
    store.remove(first).unwrap();
    assert!(store.namespace(&one.root).unwrap().is_none());
    assert_eq!(
        paths(&find(&store, &two.root, "hello", Mode::Vector, &model)),
        ["a.rs"]
    );
}

#[test]
fn interrupted_embedding_keeps_finished_batches() {
    let f = Fixture::new(&[]);
    for i in 0..70 {
        f.write(&format!("f{i:02}.rs"), &format!("fn unique_{i}() {{}}\n"));
    }
    let mut store = f.store();
    let failing = FakeEmbedder {
        fail_after: Some(64),
        ..FakeEmbedder::default()
    };
    assert!(embed(&mut store, &f.root, &failing).is_err());
    let model = FakeEmbedder::default();
    assert_eq!(embed(&mut store, &f.root, &model).unwrap(), 6);
}

#[test]
fn the_index_file_is_private_and_holds_no_source_line() {
    let line = "let extraordinary_marker = compute_something_unusual(41, 42);";
    let f = Fixture::new(&[("a.rs", &format!("fn a() {{\n    {line}\n}}\n"))]);
    let mut store = f.store();
    embed(&mut store, &f.root, &FakeEmbedder::default()).unwrap();
    drop(store);
    for entry in fs::read_dir(f.dir.path()).unwrap() {
        let path = entry.unwrap().path();
        if path.is_file() {
            let bytes = fs::read(&path).unwrap();
            assert!(
                !bytes.windows(line.len()).any(|w| w == line.as_bytes()),
                "source line found in {}",
                path.display()
            );
            assert_eq!(
                fs::metadata(&path).unwrap().permissions().mode() & 0o077,
                0,
                "{} is readable by others",
                path.display()
            );
        }
    }
}

#[test]
fn hybrid_combines_both_signals_and_names_them() {
    let f = Fixture::new(&[("a.rs", HELLO), ("b.rs", INVOICE)]);
    let mut store = f.store();
    let model = FakeEmbedder::default();
    embed(&mut store, &f.root, &model).unwrap();
    let results = find(&store, &f.root, "hello", Mode::Hybrid, &model);
    assert_eq!(results.hits[0].path, "a.rs");
    assert_eq!(results.hits[0].signals, ["keyword", "vector"]);
    assert_eq!(results.hits[0].text, HELLO.trim_end());
    assert!(find(&store, &f.root, "billing", Mode::Keyword, &model)
        .hits
        .is_empty());
    assert_eq!(
        find(&store, &f.root, "billing", Mode::Hybrid, &model).hits[0].path,
        "b.rs"
    );
}

#[test]
fn a_folder_scope_applies_to_both_signals() {
    let f = Fixture::new(&[("src/a.rs", HELLO), ("src2/a.rs", HELLO), ("b.rs", INVOICE)]);
    let mut store = f.store();
    let model = FakeEmbedder::default();
    embed(&mut store, &f.root, &model).unwrap();
    for mode in [Mode::Keyword, Mode::Vector] {
        for within in ["src", "src/", "src/a.rs"] {
            let found = find_within(&store, &f.root, "hello", mode, &model, Some(within));
            assert_eq!(paths(&found), ["src/a.rs"], "{mode:?} {within}");
        }
    }
}

#[test]
fn search_works_without_vectors_or_a_model() {
    let f = Fixture::new(&[("a.rs", HELLO)]);
    let mut store = f.store();
    sync(&mut store, &f.root).unwrap();
    let model = FakeEmbedder::default();
    let results = find(&store, &f.root, "hello", Mode::Hybrid, &model);
    assert_eq!(paths(&results), ["a.rs"]);
    assert!(results.note.is_some(), "missing vectors are reported");

    embed(&mut store, &f.root, &model).unwrap();
    let broken = FakeEmbedder {
        fail_after: Some(0),
        ..FakeEmbedder::default()
    };
    let results = find(&store, &f.root, "hello", Mode::Hybrid, &broken);
    assert_eq!(paths(&results), ["a.rs"]);
    assert!(results.note.unwrap().contains("model stopped"));
}

#[test]
fn stale_text_is_never_shown() {
    let f = Fixture::new(&[("a.rs", HELLO)]);
    let mut store = f.store();
    sync(&mut store, &f.root).unwrap();
    f.write("a.rs", "fn replaced() {}\nfn x() {}\nfn y() {}\n");
    let model = FakeEmbedder::default();
    assert!(find(&store, &f.root, "hello", Mode::Keyword, &model)
        .hits
        .is_empty());
}

#[test]
fn keywords_match_inside_identifiers() {
    let f = Fixture::new(&[
        ("a.ts", "function parseHTTPHeader() {}\n"),
        ("b.rs", "fn unrelated() {}\n"),
    ]);
    let mut store = f.store();
    sync(&mut store, &f.root).unwrap();
    let model = FakeEmbedder::default();
    for query in [
        "http header",
        "parseHTTPHeader",
        "parse_http_header",
        "\"header\" AND (",
    ] {
        assert_eq!(
            paths(&find(&store, &f.root, query, Mode::Keyword, &model)),
            ["a.ts"],
            "{query}"
        );
    }
}

#[test]
fn grep_equals_a_full_scan() {
    let files = [
        (
            "a.rs",
            "fn alpha() {}\nlet Alpha = 1;\n// café \"quoted\"\n",
        ),
        ("src/b.rs", "alpha beta\nalpha\nab\naxxb\n"),
        ("src2/c.txt", "alphabet\n\n"),
    ];
    let f = Fixture::new(&files);
    let mut store = f.store();
    let (namespace, _) = sync(&mut store, &f.root).unwrap();
    let cases = [
        ("alpha", true),
        ("ab", true),
        ("a", true),
        ("\"quoted\"", true),
        ("café", true),
        ("fn alpha()", true),
        ("alpha|beta", false),
        ("(?i)alpha", false),
        ("a.*b", false),
        ("^alpha(bet)?$", false),
        ("alpha(xyz)?", false),
        ("(alpha){1,2}", false),
        ("[ab]lpha b", false),
        ("nothing here", true),
    ];
    for (pattern, literal) in cases {
        let source = if literal {
            regex::escape(pattern)
        } else {
            pattern.to_owned()
        };
        let regex = regex::Regex::new(&source).unwrap();
        let mut expected = Vec::new();
        for (path, text) in files {
            for (index, line) in text.lines().enumerate() {
                if regex.is_match(line) {
                    expected.push(Match {
                        path: path.into(),
                        line: index + 1,
                        text: line.into(),
                    });
                }
            }
        }
        let found = grep(&store, namespace, &f.root, pattern, literal, None, 1000).unwrap();
        assert_eq!(found, expected, "{pattern}");
    }
    let within = grep(&store, namespace, &f.root, "alpha", true, Some("src"), 1000).unwrap();
    assert_eq!(within.len(), 2, "`src` must not match `src2`");
}

#[test]
fn concurrent_syncs_leave_one_clean_index() {
    let f = Fixture::new(&[]);
    for i in 0..40 {
        f.write(&format!("f{i}.rs"), &format!("fn shared_{i}() {{}}\n"));
    }
    f.store();
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| sync(&mut f.store(), &f.root).unwrap());
        }
    });
    let store = f.store();
    let status = store
        .status(store.namespace(&f.root).unwrap().unwrap(), "fake")
        .unwrap();
    assert_eq!((status.files, status.chunks), (40, 40));
}
