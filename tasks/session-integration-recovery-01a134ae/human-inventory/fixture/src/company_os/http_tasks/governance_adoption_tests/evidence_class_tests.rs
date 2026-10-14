//! Typed evidence classes on the task evidence path
//! (bead hsm-doctrine-evidence-classes-0act).
//!
//! Refusal-site contract (hsm-refusal-receipts-g3ki): every test asserts the
//! request was refused AND the reason-coded `evidence_refused` task event
//! exists.

use super::*;

fn git(dir: &std::path::Path, args: &[&str]) {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .expect("git runs");
    assert!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// Company + task whose `hsmii_home` is a real git work tree containing
/// `tracked.md` (committed) and `untracked.md` (on disk only).
async fn company_with_workspace(pool: &PgPool, slug: &str) -> (Uuid, Uuid, tempfile::TempDir) {
    let (company_id, task_id) = test_company_and_task(pool, slug).await;
    let dir = tempfile::tempdir().unwrap();
    git(dir.path(), &["init", "--quiet"]);
    git(dir.path(), &["config", "user.email", "test@example.com"]);
    git(dir.path(), &["config", "user.name", "test"]);
    std::fs::write(dir.path().join("tracked.md"), "evidence").unwrap();
    std::fs::write(dir.path().join("untracked.md"), "loose").unwrap();
    git(dir.path(), &["add", "tracked.md"]);
    git(dir.path(), &["commit", "--quiet", "-m", "seed"]);
    sqlx::query("UPDATE companies SET hsmii_home=$2 WHERE id=$1")
        .bind(company_id)
        .bind(dir.path().to_string_lossy().to_string())
        .execute(pool)
        .await
        .unwrap();
    (company_id, task_id, dir)
}

fn note_body(actor: &str, class_meta: Value) -> PostStigmergicNoteBody {
    PostStigmergicNoteBody {
        text: "evidence note".into(),
        actor: actor.into(),
        meta: Some(class_meta),
    }
}

fn repo_grounded_meta(path: &str) -> Value {
    json!({
        "kind": "mcp_operation_evidence",
        "operation_id": "op-1",
        "verification": {
            "class": "repo_grounded",
            "citations": [{"path": path}],
        }
    })
}

async fn evidence_refusal_events(pool: &PgPool, task_id: Uuid) -> Vec<Value> {
    sqlx::query_scalar::<_, SqlxJson<Value>>(
        "SELECT payload FROM task_events WHERE task_id=$1 AND event_type='evidence_refused' ORDER BY seq",
    )
    .bind(task_id)
    .fetch_all(pool)
    .await
    .unwrap()
    .into_iter()
    .map(|SqlxJson(payload)| payload)
    .collect()
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn untracked_citation_is_refused_and_receipted(pool: PgPool) {
    let (company_id, task_id, _dir) = company_with_workspace(&pool, "evidence-untracked").await;
    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-evidence-untracked"),
        Some(pool.clone()),
    );
    let headers = owner_headers(&pool, company_id, "evidence-owner").await;

    let refused = post_task_stigmergic_note(
        State(state),
        Path(task_id),
        headers,
        Json(note_body(
            "evidence-owner",
            repo_grounded_meta("untracked.md"),
        )),
    )
    .await
    .unwrap_err();
    assert_eq!(refused.0, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(refused.1["code"], "evidence_path_untracked");

    let events = evidence_refusal_events(&pool, task_id).await;
    assert_eq!(events.len(), 1, "refusal must be receipted");
    assert_eq!(events[0]["code"], "evidence_path_untracked");
    assert_eq!(events[0]["phase"], "note_admission");

    // The refused note must not have landed.
    let notes: SqlxJson<Value> = sqlx::query_scalar("SELECT context_notes FROM tasks WHERE id=$1")
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(notes.0, json!([]));
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn tracked_citation_is_accepted_and_stamped(pool: PgPool) {
    let (company_id, task_id, _dir) = company_with_workspace(&pool, "evidence-tracked").await;
    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-evidence-tracked"),
        Some(pool.clone()),
    );
    let headers = owner_headers(&pool, company_id, "evidence-owner").await;

    let response = post_task_stigmergic_note(
        State(state),
        Path(task_id),
        headers,
        Json(note_body(
            "evidence-owner",
            repo_grounded_meta("tracked.md"),
        )),
    )
    .await
    .unwrap();
    assert_eq!(response.0["ok"], json!(true));
    let verification = &response.0["context_notes"][0]["meta"]["verification"];
    assert_eq!(verification["class"], "repo_grounded");
    assert_eq!(verification["validation"]["mode"], "citations_checked");
    assert_eq!(
        verification["validation"]["checks"][0]["tracked"],
        json!(true)
    );

    assert!(evidence_refusal_events(&pool, task_id).await.is_empty());
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn untagged_verification_is_recorded_unclassified(pool: PgPool) {
    let (company_id, task_id) = test_company_and_task(&pool, "evidence-untagged").await;
    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-evidence-untagged"),
        Some(pool.clone()),
    );
    let headers = owner_headers(&pool, company_id, "evidence-owner").await;

    let response = post_task_stigmergic_note(
        State(state),
        Path(task_id),
        headers,
        Json(note_body(
            "evidence-owner",
            json!({"verification": {"note": "ran the thing"}}),
        )),
    )
    .await
    .unwrap();
    let verification = &response.0["context_notes"][0]["meta"]["verification"];
    assert_eq!(verification["class"], "unclassified");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn close_gate_refuses_until_validated_evidence_exists(pool: PgPool) {
    let (company_id, task_id, _dir) = company_with_workspace(&pool, "evidence-close-gate").await;
    sqlx::query(
        r#"UPDATE tasks
           SET step_policy = '{"close_evidence":{"require":["repo_grounded"]}}'::jsonb
           WHERE id=$1"#,
    )
    .bind(task_id)
    .execute(&pool)
    .await
    .unwrap();
    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-evidence-close-gate"),
        Some(pool.clone()),
    );
    let headers = owner_headers(&pool, company_id, "gate-owner").await;
    let close_body = || PatchTaskStateBody {
        state: "done".into(),
        actor: "gate-owner".into(),
        expected_state: None,
        expected_version: None,
        reason: None,
        source_revision: None,
        source_channel_id: None,
        source_message_id: None,
        webauthn_ceremony_id: None,
        webauthn_response: None,
    };

    let refused = patch_task_state(
        State(state.clone()),
        Path(task_id),
        headers.clone(),
        Json(close_body()),
    )
    .await
    .unwrap_err();
    assert_eq!(refused.0, StatusCode::CONFLICT);
    assert_eq!(refused.1["code"], "task_close_evidence_missing");
    assert_eq!(refused.1["missing_classes"], json!(["repo_grounded"]));

    let events = evidence_refusal_events(&pool, task_id).await;
    assert_eq!(events.len(), 1, "close refusal must be receipted");
    assert_eq!(events[0]["code"], "task_close_evidence_missing");
    assert_eq!(events[0]["phase"], "terminal_transition");

    let still_open: String = sqlx::query_scalar("SELECT state FROM tasks WHERE id=$1")
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(still_open, "open");

    // Land a validated repo_grounded note, then the same close succeeds.
    let _ = post_task_stigmergic_note(
        State(state.clone()),
        Path(task_id),
        headers.clone(),
        Json(note_body("gate-owner", repo_grounded_meta("tracked.md"))),
    )
    .await
    .unwrap();
    let closed = patch_task_state(State(state), Path(task_id), headers, Json(close_body()))
        .await
        .unwrap();
    assert_eq!(closed.0["task"]["state"], "done");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn malformed_close_policy_fails_closed(pool: PgPool) {
    let (company_id, task_id) = test_company_and_task(&pool, "evidence-bad-policy").await;
    sqlx::query(
        r#"UPDATE tasks
           SET step_policy = '{"close_evidence":{"require":["vibes"]}}'::jsonb
           WHERE id=$1"#,
    )
    .bind(task_id)
    .execute(&pool)
    .await
    .unwrap();
    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-evidence-bad-policy"),
        Some(pool.clone()),
    );
    let headers = owner_headers(&pool, company_id, "policy-owner").await;

    let refused = patch_task_state(
        State(state),
        Path(task_id),
        headers,
        Json(PatchTaskStateBody {
            state: "done".into(),
            actor: "policy-owner".into(),
            expected_state: None,
            expected_version: None,
            reason: None,
            source_revision: None,
            source_channel_id: None,
            source_message_id: None,
            webauthn_ceremony_id: None,
            webauthn_response: None,
        }),
    )
    .await
    .unwrap_err();
    assert_eq!(refused.0, StatusCode::CONFLICT);
    assert_eq!(refused.1["code"], "task_close_evidence_missing");
    assert_eq!(
        refused.1["missing_classes"],
        json!([super::super::super::task_evidence::EVIDENCE_POLICY_INVALID])
    );
}
