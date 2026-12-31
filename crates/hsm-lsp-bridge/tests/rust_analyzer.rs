//! Opt-in check against a real rust-analyzer on a tiny fixture crate.
//!
//! Run with `cargo test -p hsm-lsp-bridge --test rust_analyzer -- --ignored`.
//! `HSM_LSP_RUST_ANALYZER` may name the binary; otherwise `rust-analyzer` on
//! PATH is used. The test skips (passes with a note) when no working binary
//! answers `--version`, for example a rustup proxy without the component.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use hsm_lsp_bridge::{LspSession, SymbolQuery};
use tokio::process::Command;

const LIB_RS: &str = "pub struct Widget;\npub fn build_widget() -> Widget {\n    Widget\n}\nconst _: fn() -> Widget = build_widget;\n";

fn rust_analyzer_binary() -> Option<PathBuf> {
    let candidate = std::env::var_os("HSM_LSP_RUST_ANALYZER")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("rust-analyzer"));
    let works = std::process::Command::new(&candidate)
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false);
    works.then_some(candidate)
}

#[tokio::test]
#[ignore = "needs a working rust-analyzer; run with --ignored"]
async fn rust_analyzer_answers_references_definition_and_rename_preview() {
    let Some(binary) = rust_analyzer_binary() else {
        eprintln!("skipping: no working rust-analyzer (set HSM_LSP_RUST_ANALYZER or install the rustup component)");
        return;
    };
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("Cargo.toml"),
        "[package]\nname = \"lsp_fixture\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[workspace]\n",
    )
    .unwrap();
    std::fs::write(root.join("src/lib.rs"), LIB_RS).unwrap();

    let mut child = Command::new(&binary)
        .current_dir(root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .expect("spawn rust-analyzer");
    let stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    let mut session = LspSession::new(stdin, stdout, root).expect("session");
    let call = |line, character| SymbolQuery {
        file: Path::new("src/lib.rs"),
        line,
        character,
    };

    // rust-analyzer answers with partial (often empty) results while the
    // workspace is still loading, so poll until both the declaration and the
    // second use are indexed. Either can arrive first.
    let started = Instant::now();
    let references = loop {
        let set = session
            .references(&call(1, 7), true, Duration::from_secs(30))
            .await
            .expect("references");
        let declared = set
            .locations
            .iter()
            .any(|loc| loc.range.start.line == 1 && loc.range.start.character == 7);
        let used = set.locations.iter().any(|loc| loc.range.start.line == 4);
        if declared && used {
            break set;
        }
        assert!(
            started.elapsed() < Duration::from_secs(180),
            "rust-analyzer never indexed the fixture: {set:?}"
        );
        tokio::time::sleep(Duration::from_millis(500)).await;
    };
    assert!(references
        .locations
        .iter()
        .all(|loc| loc.path == "src/lib.rs"));

    let definition = session
        .definition(&call(4, 26), Duration::from_secs(30))
        .await
        .expect("definition");
    assert_eq!(definition.locations.len(), 1, "{definition:?}");
    assert_eq!(definition.locations[0].path, "src/lib.rs");
    assert_eq!(definition.locations[0].range.start.line, 1);
    assert_eq!(definition.locations[0].range.start.character, 7);

    let preview = session
        .rename_preview(&call(1, 7), "make_widget", Duration::from_secs(30))
        .await
        .expect("rename preview");
    assert!(!preview.applied);
    assert!(preview.edit_count >= 2, "{preview:?}");
    assert!(preview
        .files
        .iter()
        .flat_map(|file| &file.edits)
        .all(|edit| edit.new_text == "make_widget"));
    assert_eq!(
        std::fs::read_to_string(root.join("src/lib.rs")).unwrap(),
        LIB_RS,
        "rename_preview must never write"
    );
}
