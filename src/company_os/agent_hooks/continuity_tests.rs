//! Operating rule "memory loss" end to end through the agent-hook handlers:
//! a reported context wipe blocks governed tool admission until the state is
//! read back. See `docs/company-os/OPERATING_RULES.md`.

use super::*;

struct Harness {
    state: ConsoleState,
    headers: HeaderMap,
    admission: VerifiedMutationAdmission,
    company_id: Uuid,
    task_id: Uuid,
}

/// A company whose bootstrapped owner holds a live lease on one task.
async fn harness(pool: sqlx::PgPool, slug: &str) -> Harness {
    let company_id: Uuid =
        sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
            .bind(slug)
            .fetch_one(&pool)
            .await
            .unwrap();
    let task_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO tasks(company_id,title,state,display_number,checked_out_by,checked_out_until)
           VALUES($1,'Reconcile March invoices','in_progress',1,'owner',now()+interval '10 minutes')
           RETURNING id"#,
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let state = ConsoleState::new(std::env::temp_dir(), Some(pool));
    let bootstrap = super::super::work_package_api::bootstrap_owner_principal(
        state.company_db.as_ref().unwrap(),
        company_id,
        true,
    )
    .await
    .unwrap();
    let mut headers = HeaderMap::new();
    headers.insert(
        super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
        bootstrap["principal_token"]
            .as_str()
            .unwrap()
            .parse()
            .unwrap(),
    );
    Harness {
        state,
        headers,
        admission: VerifiedMutationAdmission {
            company_id,
            actor: "owner".to_string(),
            platform_authority: false,
        },
        company_id,
        task_id,
    }
}

async fn admit(h: &Harness, call_id: &str) -> Value {
    let body = AdmissionBody {
        schema: ADMISSION_SCHEMA.to_string(),
        company_id: h.company_id,
        task_id: h.task_id,
        task_lease_id: None,
        call_id: call_id.to_string(),
        tool_name: "Write".to_string(),
        effect: ToolEffect {
            mutating: true,
            cost_incurring: false,
            vcs: false,
            high_stakes: false,
        },
        input_digest: format!("sha256:{}", "a".repeat(64)),
        input_summary: None,
        session_id: Some("session-1".to_string()),
    };
    post_admission(
        State(h.state.clone()),
        Path(h.company_id),
        h.headers.clone(),
        Extension(h.admission.clone()),
        Json(body),
    )
    .await
    .unwrap_or_else(|(status, body)| panic!("admission errored {status}: {}", body.0))
    .0
}

async fn reset(h: &Harness, source: &str) -> Result<Value, ApiError> {
    post_context_reset(
        State(h.state.clone()),
        Path(h.company_id),
        h.headers.clone(),
        Extension(h.admission.clone()),
        Json(ContextResetBody {
            schema: CONTEXT_RESET_SCHEMA.to_string(),
            company_id: h.company_id,
            task_id: h.task_id,
            source: source.to_string(),
            session_id: Some("session-1".to_string()),
        }),
    )
    .await
    .map(|json| json.0)
}

async fn read_back(h: &Harness) -> Result<Value, ApiError> {
    post_state_readback(
        State(h.state.clone()),
        Path(h.company_id),
        h.headers.clone(),
        Extension(h.admission.clone()),
        Json(StateReadbackBody {
            schema: STATE_READBACK_SCHEMA.to_string(),
            company_id: h.company_id,
            task_id: h.task_id,
            session_id: Some("session-1".to_string()),
        }),
    )
    .await
    .map(|json| json.0)
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn a_reported_wipe_blocks_governed_calls_until_the_state_is_read_back(pool: sqlx::PgPool) {
    let h = harness(pool, "hook-memory-loss").await;
    assert_eq!(
        admit(&h, "call-before").await["allowed"],
        json!(true),
        "an agent that never lost context is admitted"
    );

    let recorded = reset(&h, "compact")
        .await
        .expect("reset by the lease holder");
    assert_eq!(recorded["recorded"], json!(true));

    let refused = admit(&h, "call-after-wipe").await;
    assert_eq!(refused["allowed"], json!(false));
    assert_eq!(refused["reason"], json!(STATE_READBACK_REQUIRED));
    assert_eq!(
        refused["state_readback_path"],
        json!(state_readback_path(h.company_id))
    );

    let readback = read_back(&h).await.expect("readback by the lease holder");
    assert_eq!(
        readback["state"]["title"],
        json!("Reconcile March invoices")
    );
    assert_eq!(
        readback["state"]["schema"],
        json!(super::super::handoff_brief::HANDOFF_BRIEF_SCHEMA)
    );
    let digest = readback["state_digest"].as_str().unwrap();
    assert!(
        valid_digest(digest),
        "readback names the state it delivered: {digest}"
    );

    assert_eq!(
        admit(&h, "call-after-readback").await["allowed"],
        json!(true),
        "reading the state back restores admission"
    );

    let actions: Vec<String> = sqlx::query_scalar(
        r#"SELECT action FROM governance_events
            WHERE company_id=$1 AND action IN ('agent_context_reset','agent_state_readback')
            ORDER BY created_at, id"#,
    )
    .bind(h.company_id)
    .fetch_all(h.state.company_db.as_ref().unwrap())
    .await
    .unwrap();
    assert_eq!(
        actions.len(),
        2,
        "both continuity events are receipted: {actions:?}"
    );
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn continuity_calls_require_the_live_lease_and_a_known_wipe(pool: sqlx::PgPool) {
    let h = harness(pool, "hook-memory-lease").await;
    let (status, _) = reset(&h, "startup")
        .await
        .expect_err("a fresh session is not a wipe");
    assert_eq!(status, StatusCode::BAD_REQUEST);

    sqlx::query("UPDATE tasks SET checked_out_by='someone-else' WHERE id=$1")
        .bind(h.task_id)
        .execute(h.state.company_db.as_ref().unwrap())
        .await
        .unwrap();
    let (status, _) = reset(&h, "resume")
        .await
        .expect_err("only the lease holder reports its own wipe");
    assert_eq!(status, StatusCode::CONFLICT);
    let (status, _) = read_back(&h)
        .await
        .expect_err("only the lease holder records a readback");
    assert_eq!(status, StatusCode::CONFLICT);
}
