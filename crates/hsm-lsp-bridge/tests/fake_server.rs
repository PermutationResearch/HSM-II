//! Behavior of the LSP session against a scripted fake server
//! (`tests/fixtures/fake_lsp_server.py`): framing, server-initiated traffic,
//! timeouts, error mapping, and workspace-root confinement.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use hsm_lsp_bridge::{LspBridgeError, LspSession, SymbolQuery};
use tokio::process::{Child, Command};

const LIB_RS: &str = "pub struct Widget;\npub fn build_widget() -> Widget {\n    Widget\n}\nconst _: fn() -> Widget = build_widget;\n";
const QUICK: Duration = Duration::from_secs(10);

struct Fixture {
    _outer: tempfile::TempDir,
    root: PathBuf,
    // Kept alive for the session; kill_on_drop reaps the fake.
    _child: Child,
    session: LspSession,
}

fn fake_server_script() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake_lsp_server.py")
}

fn spawn(mode: &str) -> Fixture {
    let outer = tempfile::tempdir().expect("tempdir");
    let root = outer.path().join("workspace");
    std::fs::create_dir_all(root.join("src")).expect("workspace dirs");
    std::fs::write(root.join("src/lib.rs"), LIB_RS).expect("lib.rs");
    std::fs::write(outer.path().join("secret.rs"), "pub fn secret() {}\n").expect("secret.rs");

    let mut child = Command::new("python3")
        .arg(fake_server_script())
        .arg(mode)
        .current_dir(&root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .expect("spawn python3 fake LSP server");
    let stdin = child.stdin.take().expect("stdin");
    let stdout = child.stdout.take().expect("stdout");
    let session = LspSession::new(stdin, stdout, &root).expect("session");
    Fixture {
        _outer: outer,
        root,
        _child: child,
        session,
    }
}

fn at(file: &str, line: u32, character: u32) -> SymbolQuery<'_> {
    SymbolQuery {
        file: Path::new(file),
        line,
        character,
    }
}

#[tokio::test]
async fn references_return_workspace_evidence_and_drop_outside_locations() {
    let mut fx = spawn("normal");
    let set = fx
        .session
        .references(&at("src/lib.rs", 1, 7), true, QUICK)
        .await
        .expect("references");

    assert_eq!(
        set.locations.len(),
        2,
        "only in-workspace file locations survive: {set:?}"
    );
    let first = &set.locations[0];
    assert_eq!(first.path, "src/lib.rs");
    assert_eq!(
        (first.range.start.line, first.range.start.character),
        (1, 7),
        "requested 0-based position must reach the server"
    );
    assert_eq!((first.range.end.line, first.range.end.character), (1, 19));
    assert_eq!(
        first.excerpt.as_deref(),
        Some("pub fn build_widget() -> Widget {")
    );
    assert_eq!(set.locations[1].excerpt.as_deref(), Some("}"));
    assert_eq!(
        set.filtered_outside_workspace, 2,
        "file:///etc/hosts and untitled: are outside the root"
    );
    assert!(!set.truncated);
    assert!(!fx.session.is_closed());
}

#[tokio::test]
async fn definition_maps_location_links_to_target_selection_range() {
    let mut fx = spawn("normal");
    let set = fx
        .session
        .definition(&at("src/lib.rs", 4, 26), QUICK)
        .await
        .expect("definition");

    assert_eq!(set.locations.len(), 1, "{set:?}");
    let target = &set.locations[0];
    assert_eq!(target.path, "src/lib.rs");
    assert_eq!(
        (target.range.start.line, target.range.start.character),
        (1, 7)
    );
    assert_eq!((target.range.end.line, target.range.end.character), (1, 19));
    assert_eq!(
        target.excerpt.as_deref(),
        Some("pub fn build_widget() -> Widget {")
    );
}

#[tokio::test]
async fn rename_preview_returns_edits_refuses_apply_and_leaves_files_unchanged() {
    let mut fx = spawn("normal");
    let before = std::fs::read_to_string(fx.root.join("src/lib.rs")).unwrap();
    let preview = fx
        .session
        .rename_preview(&at("src/lib.rs", 1, 7), "make_widget", QUICK)
        .await
        .expect("rename preview (the fake errors if the client agreed to apply an edit)");

    assert_eq!(preview.new_name, "make_widget");
    assert!(!preview.applied);
    assert_eq!(preview.files.len(), 1, "{preview:?}");
    assert_eq!(preview.files[0].path, "src/lib.rs");
    assert_eq!(preview.files[0].edits.len(), 2);
    assert_eq!(preview.files[0].edits[0].new_text, "make_widget");
    assert_eq!(
        preview.files[0].edits[0].excerpt.as_deref(),
        Some("pub fn build_widget() -> Widget {")
    );
    assert_eq!(preview.edit_count, 2);
    assert_eq!(preview.resource_operations.len(), 1);
    assert_eq!(preview.resource_operations[0].kind, "rename");
    assert_eq!(preview.resource_operations[0].path, "src/lib.rs");
    assert_eq!(
        preview.resource_operations[0].new_path.as_deref(),
        Some("src/renamed.rs")
    );
    assert_eq!(
        preview.filtered_outside_workspace, 1,
        "the /etc/hosts edit is outside the root"
    );
    assert!(
        !preview.complete,
        "a preview missing an outside edit must not claim completeness"
    );

    let after = std::fs::read_to_string(fx.root.join("src/lib.rs")).unwrap();
    assert_eq!(before, after, "rename_preview must never write");
    assert!(!fx.root.join("src/renamed.rs").exists());
}

#[tokio::test]
async fn rename_preview_reads_the_legacy_changes_map() {
    let mut fx = spawn("legacy_changes");
    let preview = fx
        .session
        .rename_preview(&at("src/lib.rs", 1, 7), "make_widget", QUICK)
        .await
        .expect("rename preview");

    assert_eq!(preview.files.len(), 1, "{preview:?}");
    assert_eq!(preview.files[0].edits.len(), 2);
    assert_eq!(preview.filtered_outside_workspace, 1);
    assert!(preview.resource_operations.is_empty());
}

#[tokio::test]
async fn rename_preview_rejects_an_empty_name_before_contacting_the_server() {
    let mut fx = spawn("normal");
    let err = fx
        .session
        .rename_preview(&at("src/lib.rs", 1, 7), "  ", QUICK)
        .await
        .unwrap_err();
    assert_eq!(err.kind(), "invalid_request", "{err}");
}

#[tokio::test]
async fn unanswered_request_times_out_and_the_late_reply_is_discarded() {
    let mut fx = spawn("late");
    // Initialize on a generous budget so only the references wait is short.
    fx.session
        .definition(&at("src/lib.rs", 4, 26), QUICK)
        .await
        .expect("warm-up definition");
    let err = fx
        .session
        .references(&at("src/lib.rs", 1, 7), true, Duration::from_millis(400))
        .await
        .unwrap_err();
    assert!(matches!(err, LspBridgeError::Timeout { .. }), "{err:?}");
    assert_eq!(err.kind(), "timeout");
    assert!(
        !fx.session.is_closed(),
        "a read-phase timeout keeps the stream aligned"
    );

    // The fake now sends the stale references reply before the definition
    // reply; the session must skip it by id and still answer correctly.
    let set = fx
        .session
        .definition(&at("src/lib.rs", 4, 26), QUICK)
        .await
        .expect("definition after timeout");
    assert_eq!(set.locations.len(), 1, "{set:?}");
    assert_eq!(set.locations[0].range.start.line, 1);
}

#[tokio::test]
async fn non_json_body_is_a_protocol_error_that_closes_the_session() {
    let mut fx = spawn("garbage");
    let err = fx
        .session
        .references(&at("src/lib.rs", 1, 7), true, QUICK)
        .await
        .unwrap_err();
    assert_eq!(err.kind(), "protocol", "{err}");
    assert!(fx.session.is_closed());

    let again = fx
        .session
        .definition(&at("src/lib.rs", 1, 7), QUICK)
        .await
        .unwrap_err();
    assert_eq!(again.kind(), "session_closed", "{again}");
}

#[tokio::test]
async fn oversized_frame_is_refused_without_buffering_it() {
    let mut fx = spawn("oversized");
    let err = fx
        .session
        .references(&at("src/lib.rs", 1, 7), true, QUICK)
        .await
        .unwrap_err();
    assert!(
        matches!(err, LspBridgeError::Oversized { len, .. } if len == 1 << 31),
        "{err:?}"
    );
    assert!(fx.session.is_closed());
}

#[tokio::test]
async fn server_error_reply_maps_to_a_typed_response_error() {
    let mut fx = spawn("error");
    let err = fx
        .session
        .references(&at("src/lib.rs", 1, 7), true, QUICK)
        .await
        .unwrap_err();
    match &err {
        LspBridgeError::Response {
            method,
            code,
            message,
        } => {
            assert_eq!(method, "textDocument/references");
            assert_eq!(*code, -32603);
            assert_eq!(message, "index exploded");
        }
        other => panic!("expected a response error, got {other:?}"),
    }
    assert_eq!(err.kind(), "response_error");
    assert!(
        !fx.session.is_closed(),
        "a well-formed error reply keeps the session"
    );
}

#[tokio::test]
async fn content_modified_is_retried_within_the_deadline() {
    let mut fx = spawn("content_modified");
    let set = fx
        .session
        .references(&at("src/lib.rs", 1, 7), true, QUICK)
        .await
        .expect("retried references");
    assert_eq!(set.locations.len(), 2, "{set:?}");
}

#[tokio::test]
async fn server_exit_is_a_transport_error() {
    let mut fx = spawn("crash");
    let err = fx
        .session
        .references(&at("src/lib.rs", 1, 7), true, QUICK)
        .await
        .unwrap_err();
    assert_eq!(err.kind(), "transport", "{err}");
    assert!(fx.session.is_closed());
}

#[tokio::test]
async fn missing_provider_is_reported_as_unsupported() {
    let mut fx = spawn("nocaps");
    let err = fx
        .session
        .definition(&at("src/lib.rs", 1, 7), QUICK)
        .await
        .unwrap_err();
    assert_eq!(err.kind(), "unsupported", "{err}");
    assert!(err.to_string().contains("definitionProvider"), "{err}");
}

#[tokio::test]
async fn files_outside_the_workspace_root_are_refused() {
    let mut fx = spawn("normal");

    let parent = fx
        .session
        .references(&at("../secret.rs", 0, 7), true, QUICK)
        .await
        .unwrap_err();
    assert_eq!(parent.kind(), "outside_workspace", "{parent}");

    let absolute = fx.root.parent().unwrap().join("secret.rs");
    let query = SymbolQuery {
        file: &absolute,
        line: 0,
        character: 7,
    };
    let absolute_err = fx
        .session
        .references(&query, true, QUICK)
        .await
        .unwrap_err();
    assert_eq!(absolute_err.kind(), "outside_workspace", "{absolute_err}");

    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&absolute, fx.root.join("src/escape.rs")).unwrap();
        let link = fx
            .session
            .references(&at("src/escape.rs", 0, 7), true, QUICK)
            .await
            .unwrap_err();
        assert_eq!(link.kind(), "outside_workspace", "{link}");
    }
    assert!(
        !fx.session.is_closed(),
        "a refused path never reaches the server"
    );
}
