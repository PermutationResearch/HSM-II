use super::*;
use crate::company_os::work_package_governance::{hash_principal_token, PRINCIPAL_TOKEN_HEADER};
use sqlx::types::Json as SqlxJson;

async fn company(pool: &PgPool, home: Option<&std::path::Path>) -> Uuid {
    sqlx::query_scalar(
        r#"INSERT INTO companies (slug, display_name, hsmii_home, metadata)
           VALUES ($1, 'Instance Co', $2, '{}') RETURNING id"#,
    )
    .bind(format!("instance-{}", Uuid::new_v4()))
    .bind(home.map(|h| h.to_string_lossy().to_string()))
    .fetch_one(pool)
    .await
    .expect("company")
}

/// An active agent holding a principal token, delegated the given scopes.
async fn principal(pool: &PgPool, company_id: Uuid, name: &str, scopes: &[&str]) -> HeaderMap {
    let agent_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,$2,'worker','active') RETURNING id",
    )
    .bind(company_id)
    .bind(name)
    .fetch_one(pool)
    .await
    .expect("agent");
    token_for(pool, company_id, name, Some(agent_id)).await;
    let grantor_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'delegation-root','owner','active') ON CONFLICT(company_id,name) DO UPDATE SET status='active', role='owner' RETURNING id",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .expect("grantor");
    for scope in scopes {
        sqlx::query(
            r#"INSERT INTO company_delegations
               (company_id,grantor,grantee,action_scope,expires_at,
                grantor_kind,grantor_id,grantee_kind,grantee_id)
               VALUES ($1,'delegation-root',$2,$3,now()+interval '1 hour',
                       'company_agent',$4,'company_agent',$5)
               ON CONFLICT DO NOTHING"#,
        )
        .bind(company_id)
        .bind(name)
        .bind(scope)
        .bind(grantor_id)
        .bind(agent_id)
        .execute(pool)
        .await
        .expect("delegation");
    }
    headers_for(name)
}

async fn token_for(pool: &PgPool, company_id: Uuid, name: &str, agent_id: Option<Uuid>) {
    let token = token_text(name);
    match agent_id {
        Some(agent_id) => sqlx::query(
            "INSERT INTO company_principal_tokens(company_id,principal,token_hash,created_by,principal_kind,principal_id) VALUES($1,$2,$3,'test','company_agent',$4)",
        )
        .bind(company_id)
        .bind(name)
        .bind(hash_principal_token(&token))
        .bind(agent_id)
        .execute(pool)
        .await
        .expect("agent token"),
        // An outside harness is an agent binding: active tokens must name a
        // live identity (company_principal_tokens_active_identity_chk).
        None => sqlx::query(
            r#"WITH binding AS (
                 INSERT INTO agent_bindings(company_id,label,runtime_kind)
                 VALUES($1,$2,'mcp') RETURNING id)
               INSERT INTO company_principal_tokens
                 (company_id,principal,token_hash,created_by,principal_kind,principal_id)
               SELECT $1,$2,$3,'test','agent_binding',binding.id FROM binding"#,
        )
        .bind(company_id)
        .bind(name)
        .bind(hash_principal_token(&token))
        .execute(pool)
        .await
        .expect("outside token"),
    };
}

fn token_text(name: &str) -> String {
    format!("hsmp_instance_{name}")
}

fn headers_for(name: &str) -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(
        PRINCIPAL_TOKEN_HEADER,
        token_text(name).parse().expect("header"),
    );
    headers
}

fn admission(company_id: Uuid, actor: &str) -> Extension<VerifiedMutationAdmission> {
    Extension(VerifiedMutationAdmission {
        company_id,
        actor: actor.into(),
        platform_authority: false,
    })
}

fn state(pool: &PgPool) -> ConsoleState {
    ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-agent-instance-tests"),
        Some(pool.clone()),
    )
}

async fn send_as(
    pool: &PgPool,
    company_id: Uuid,
    actor: &str,
    body: Value,
) -> Result<(StatusCode, Value), ApiError> {
    post_send(
        State(state(pool)),
        Path(company_id),
        headers_for(actor),
        admission(company_id, actor),
        Json(serde_json::from_value(body).expect("send body")),
    )
    .await
    .map(|(status, Json(value))| (status, value))
}

async fn receipts(pool: &PgPool, company_id: Uuid, action: &str) -> Vec<Value> {
    sqlx::query_scalar::<_, SqlxJson<Value>>(
        "SELECT payload FROM governance_events WHERE company_id=$1 AND action=$2 ORDER BY created_at",
    )
    .bind(company_id)
    .bind(action)
    .fetch_all(pool)
    .await
    .expect("receipts")
    .into_iter()
    .map(|payload| payload.0)
    .collect()
}

async fn wake_statuses(pool: &PgPool, company_id: Uuid) -> Vec<(String, String)> {
    sqlx::query_as(
        r#"SELECT w.source, w.status FROM company_agent_wakes w
           WHERE w.company_id=$1 ORDER BY w.created_at, w.id"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .expect("wakes")
}

async fn fire(pool: &PgPool, company_id: Uuid) -> Vec<wakes::FiredWake> {
    wakes::fire_company(pool, company_id, Utc::now() + Duration::seconds(1))
        .await
        .expect("fire due wakes")
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn a_message_to_an_instance_lands_in_its_channel_and_wakes_it_once(pool: PgPool) {
    let company_id = company(&pool, None).await;
    principal(&pool, company_id, "specter", &[SCOPE_TASKS]).await;
    principal(&pool, company_id, "researcher", &[SCOPE_TASKS]).await;

    let (status, sent) = send_as(
        &pool,
        company_id,
        "specter",
        json!({"to": "instance:researcher", "body": "Find three sources on X.", "idempotency_key": "k1"}),
    )
    .await
    .expect("send");
    assert_eq!(status, StatusCode::CREATED, "{sent}");
    assert_eq!(sent["status"], "delivered");
    assert!(sent["wake_id"].is_string(), "{sent}");
    let body: String = sqlx::query_scalar(
        "SELECT body FROM agent_channel_messages WHERE company_id=$1 AND id=$2::uuid",
    )
    .bind(company_id)
    .bind(sent["message_id"].as_str().unwrap())
    .fetch_one(&pool)
    .await
    .expect("message stored");
    assert_eq!(body, "Find three sources on X.");

    let (status, retry) = send_as(
        &pool,
        company_id,
        "specter",
        json!({"to": "agent:researcher", "body": "Find three sources on X.", "idempotency_key": "k1"}),
    )
    .await
    .expect("retry");
    assert_eq!(status, StatusCode::OK);
    assert_eq!(retry["deduplicated"], true);
    assert_eq!(
        retry["wake_id"], sent["wake_id"],
        "a retry does not wake twice"
    );

    let fired = fire(&pool, company_id).await;
    assert_eq!(fired.len(), 1);
    assert_eq!(fired[0].agent, "researcher");
    let (owner, state, title, spec): (String, String, String, String) = sqlx::query_as(
        "SELECT owner_persona, state, title, specification FROM tasks WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(fired[0].task_id)
    .fetch_one(&pool)
    .await
    .expect("wake task");
    assert_eq!((owner.as_str(), state.as_str()), ("researcher", "open"));
    assert!(
        title.starts_with("Wake researcher: Message from specter"),
        "{title}"
    );
    assert!(
        !spec.contains("Find three sources"),
        "the task names the message but never copies its body: {spec}"
    );
    assert_eq!(
        wake_statuses(&pool, company_id).await,
        vec![("message".into(), "fired".into())]
    );
    assert_eq!(
        receipts(&pool, company_id, "agent_instance.wake_fired")
            .await
            .len(),
        1
    );
    assert!(
        fire(&pool, company_id).await.is_empty(),
        "a fired wake does not fire again"
    );
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn unknown_bare_and_self_addresses_are_refused_with_receipts(pool: PgPool) {
    let company_id = company(&pool, None).await;
    principal(&pool, company_id, "specter", &[SCOPE_TASKS]).await;
    let cases = [
        (
            "instance:ghost",
            StatusCode::CONFLICT,
            "addressee_not_found",
        ),
        ("researcher", StatusCode::BAD_REQUEST, "invalid_address"),
        ("instance:specter", StatusCode::CONFLICT, "self_addressed"),
        ("mcp:nobody", StatusCode::CONFLICT, "addressee_not_found"),
        ("mcp:specter", StatusCode::CONFLICT, "mcp_names_an_instance"),
    ];
    for (to, expected, _) in cases {
        let (status, _) = send_as(
            &pool,
            company_id,
            "specter",
            json!({"to": to, "body": "hi", "idempotency_key": to}),
        )
        .await
        .expect_err(to);
        assert_eq!(status, expected, "{to}");
    }
    let codes: Vec<String> = receipts(&pool, company_id, SEND_REFUSED_ACTION)
        .await
        .iter()
        .map(|r| r["reason_code"].as_str().unwrap_or_default().to_string())
        .collect();
    let expected: Vec<String> = cases.iter().map(|c| c.2.to_string()).collect();
    assert_eq!(
        codes, expected,
        "every refusal is receipted with its reason"
    );
    let messages: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM agent_channel_messages WHERE company_id=$1")
            .bind(company_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(messages, 0, "a refused send writes no message");
    assert!(wake_statuses(&pool, company_id).await.is_empty());
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn an_mcp_principal_receives_in_its_direct_channel_and_nothing_wakes(pool: PgPool) {
    let company_id = company(&pool, None).await;
    principal(&pool, company_id, "specter", &[SCOPE_TASKS]).await;
    token_for(&pool, company_id, "agent-app-adam", None).await;
    let (status, sent) = send_as(
        &pool,
        company_id,
        "specter",
        json!({"to": "mcp:agent-app-adam", "body": "Digest is ready.", "idempotency_key": "d1"}),
    )
    .await
    .expect("send to harness");
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(sent["transport"], "mcp");
    assert_eq!(sent["wake_id"], Value::Null);
    let members: Vec<String> = sqlx::query_scalar(
        "SELECT principal FROM agent_channel_members WHERE company_id=$1 AND channel_id=$2::uuid ORDER BY principal",
    )
    .bind(company_id)
    .bind(sent["channel_id"].as_str().unwrap())
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        members,
        vec!["agent-app-adam".to_string(), "specter".to_string()]
    );
    assert!(wake_statuses(&pool, company_id).await.is_empty());
}

async fn approve_as_owner(pool: &PgPool, company_id: Uuid, approval_key: &str) {
    let human = crate::company_os::tool_call_approvals::seed_test_human_decision_authority(
        pool, company_id, "adam", "owner",
    )
    .await;
    let mut tx = pool.begin().await.expect("begin decision");
    crate::company_os::tool_call_approvals::decide_tool_call_approval_tx(
        &mut tx,
        company_id,
        approval_key,
        "adam",
        "approve",
        None,
        &human.governance,
    )
    .await
    .expect("the human approves the exact email");
    tx.commit().await.expect("commit decision");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn an_email_waits_for_a_person_then_queues_and_only_the_worker_marks_it_sent(pool: PgPool) {
    let company_id = company(&pool, None).await;
    principal(&pool, company_id, "specter", &[SCOPE_TASKS]).await;
    principal(&pool, company_id, "mailops", &[SCOPE_CONNECTORS]).await;
    sqlx::query(
        "INSERT INTO company_customers(company_id,name,email,status) VALUES($1,'Adam','adam@example.com','active')",
    )
    .bind(company_id)
    .execute(&pool)
    .await
    .expect("contact");
    let email = json!({
        "to": "email:Adam@Example.com",
        "subject": "Morning digest",
        "body": "Three things changed overnight.",
        "idempotency_key": "e1",
    });

    let (status, unknown) = send_as(
        &pool,
        company_id,
        "specter",
        json!({"to": "email:stranger@example.com", "subject": "Hi", "body": "x", "idempotency_key": "e0"}),
    )
    .await
    .expect_err("unknown contact");
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(unknown["reason_code"], "unknown_contact");

    let (status, pending) = send_as(&pool, company_id, "specter", email.clone())
        .await
        .expect("first send asks for approval");
    assert_eq!(status, StatusCode::PRECONDITION_REQUIRED, "{pending}");
    assert_eq!(pending["executed"], false);
    let outbox: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM company_outbound_email WHERE company_id=$1")
            .bind(company_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(outbox, 0, "nothing is queued before a person decides");

    approve_as_owner(&pool, company_id, pending["approval_key"].as_str().unwrap()).await;
    let (status, queued) = send_as(&pool, company_id, "specter", email.clone())
        .await
        .expect("approved send queues");
    assert_eq!(status, StatusCode::ACCEPTED, "{queued}");
    assert_eq!(queued["transmitted"], false);
    let outbox_id = Uuid::parse_str(queued["outbox_id"].as_str().unwrap()).unwrap();
    let queued_receipts = receipts(&pool, company_id, "agent_instance.email_queued").await;
    assert_eq!(queued_receipts.len(), 1);
    assert_eq!(queued_receipts[0]["transmitted"], false);
    assert_eq!(queued_receipts[0]["approved_by"], "adam");

    let (_, again) = send_as(&pool, company_id, "specter", email.clone())
        .await
        .expect("retry");
    assert_eq!(again["deduplicated"], true);
    assert_eq!(again["outbox_id"], queued["outbox_id"]);

    let claim = |actor: &'static str| {
        post_outbox_claim(
            State(state(&pool)),
            Path((company_id, outbox_id)),
            headers_for(actor),
            admission(company_id, actor),
            Json(ClaimBody { lease_secs: None }),
        )
    };
    let Json(claimed) = claim("mailops").await.expect("worker claims");
    assert_eq!(claimed["item"]["to_address"], "adam@example.com");
    assert_eq!(claimed["item"]["status"], "claimed");
    let (status, _) = claim("mailops")
        .await
        .expect_err("a live claim is not re-claimable");
    assert_eq!(status, StatusCode::CONFLICT);

    let sent = |actor: &'static str| {
        post_outbox_sent(
            State(state(&pool)),
            Path((company_id, outbox_id)),
            headers_for(actor),
            admission(company_id, actor),
            Json(SentBody {
                provider_message_id: "graph-msg-1".into(),
            }),
        )
    };
    let (status, _) = sent("specter")
        .await
        .expect_err("only a connector-scoped worker settles");
    assert_eq!(status, StatusCode::FORBIDDEN);
    let Json(done) = sent("mailops").await.expect("worker reports sent");
    assert_eq!(done["item"]["status"], "sent");
    assert_eq!(done["item"]["provider_message_id"], "graph-msg-1");
    assert_eq!(
        receipts(&pool, company_id, "agent_instance.email_sent")
            .await
            .len(),
        1
    );
    let (status, _) = sent("mailops").await.expect_err("sent is terminal");
    assert_eq!(status, StatusCode::CONFLICT);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn an_agent_sets_its_own_alarm_but_not_another_agents(pool: PgPool) {
    let company_id = company(&pool, None).await;
    principal(&pool, company_id, "specter", &[SCOPE_TASKS]).await;
    principal(&pool, company_id, "researcher", &[SCOPE_TASKS]).await;
    let alarm = |body: Value| {
        post_alarm(
            State(state(&pool)),
            Path(company_id),
            headers_for("specter"),
            admission(company_id, "specter"),
            Json(serde_json::from_value(body).expect("alarm body")),
        )
    };
    let (status, Json(set)) =
        alarm(json!({"reason": "Check the build", "delay_secs": 0, "idempotency_key": "a1"}))
            .await
            .expect("self alarm");
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(set["source"], "self");
    let (status, Json(again)) =
        alarm(json!({"reason": "Check the build", "delay_secs": 0, "idempotency_key": "a1"}))
            .await
            .expect("retry");
    assert_eq!(
        (status, again["deduplicated"].clone()),
        (StatusCode::OK, json!(true))
    );

    let (status, _) = alarm(json!({"reason": "wake up", "agent": "researcher"}))
        .await
        .expect_err("a model agent cannot wake another agent");
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = alarm(json!({"reason": "later", "delay_secs": 40 * 86_400}))
        .await
        .expect_err("too far ahead");
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let refusals = receipts(&pool, company_id, ALARM_REFUSED_ACTION).await;
    assert_eq!(
        refusals
            .iter()
            .map(|r| r["reason_code"].clone())
            .collect::<Vec<_>>(),
        vec![json!("owner_or_admin_required"), json!("invalid_request")]
    );

    let fired = fire(&pool, company_id).await;
    assert_eq!(fired.len(), 1);
    assert_eq!(fired[0].agent, "specter");
}

const SCHEDULE: &str = r#"
version: 1
rules:
  - id: morning
    agent: specter
    at: "0 9 * * *"
    prompt: Send the morning digest.
  - id: launch
    agent: specter
    at: "2026-01-01T00:00:00Z"
    prompt: Announce the launch.
  - id: triage
    agent: specter
    on: message
    prompt: Triage the new message.
"#;

async fn compile(pool: &PgPool, company_id: Uuid, blob: &str, text: &str) -> wakes::CompileOutcome {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .unwrap();
    let outcome = wakes::compile_schedule_tx(&mut tx, company_id, Some((blob, text)))
        .await
        .expect("compile");
    tx.commit().await.unwrap();
    outcome
}

async fn active_rules(pool: &PgPool, company_id: Uuid) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT rule_id FROM company_agent_schedule_rules WHERE company_id=$1 AND active ORDER BY rule_id",
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .unwrap()
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn a_rejected_schedule_keeps_the_rules_in_force_and_rules_wake_their_agent(pool: PgPool) {
    let company_id = company(&pool, None).await;
    principal(&pool, company_id, "specter", &[SCOPE_TASKS]).await;
    principal(&pool, company_id, "researcher", &[SCOPE_TASKS]).await;
    let blob_a = "a".repeat(40);
    let blob_b = "b".repeat(40);
    assert_eq!(
        compile(&pool, company_id, &blob_a, SCHEDULE).await,
        wakes::CompileOutcome::Compiled { rules: 3 }
    );
    assert_eq!(
        active_rules(&pool, company_id).await,
        vec!["launch", "morning", "triage"]
    );

    let broken = SCHEDULE.replace("agent: specter\n    on:", "agent: ghost\n    on:");
    let outcome = compile(&pool, company_id, &blob_b, &broken).await;
    assert!(
        matches!(&outcome, wakes::CompileOutcome::Rejected { error } if error.contains("ghost")),
        "{outcome:?}"
    );
    assert_eq!(
        active_rules(&pool, company_id).await,
        vec!["launch", "morning", "triage"],
        "a rejected file changes nothing"
    );
    assert_eq!(
        receipts(&pool, company_id, "agent_instance.schedule_rejected")
            .await
            .len(),
        1
    );

    // The one-shot is already past: it fires once and retires.
    let fired = fire(&pool, company_id).await;
    assert_eq!(fired.len(), 1);
    assert!(fired.iter().all(|f| f.agent == "specter"));
    assert_eq!(
        active_rules(&pool, company_id).await,
        vec!["morning", "triage"]
    );
    assert!(
        fire(&pool, company_id).await.is_empty(),
        "the one-shot does not refire"
    );

    // A message wakes the recipient and its `on: message` rule, coalesced
    // into one task.
    send_as(
        &pool,
        company_id,
        "researcher",
        json!({"to": "instance:specter", "body": "Sources attached.", "idempotency_key": "m1"}),
    )
    .await
    .expect("send");
    let fired = fire(&pool, company_id).await;
    assert_eq!(fired.len(), 1);
    assert_eq!(
        fired[0].wake_ids.len(),
        2,
        "message wake + triage rule wake"
    );
    let spec: String = sqlx::query_scalar("SELECT specification FROM tasks WHERE id=$1")
        .bind(fired[0].task_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(spec.contains("Triage the new message."), "{spec}");

    // Removing a rule deactivates it; the others keep their history.
    let trimmed = SCHEDULE.split("  - id: triage").next().unwrap().to_string();
    assert_eq!(
        compile(&pool, company_id, &"c".repeat(40), &trimmed).await,
        wakes::CompileOutcome::Compiled { rules: 2 }
    );
    assert_eq!(active_rules(&pool, company_id).await, vec!["morning"]);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn views_show_what_reached_an_instance_and_what_it_did(pool: PgPool) {
    let company_id = company(&pool, None).await;
    principal(&pool, company_id, "specter", &[SCOPE_TASKS]).await;
    principal(&pool, company_id, "researcher", &[SCOPE_TASKS]).await;
    send_as(
        &pool,
        company_id,
        "specter",
        json!({"to": "instance:researcher", "body": "private body text", "idempotency_key": "v1"}),
    )
    .await
    .expect("send");
    let read = |agent: &'static str, journal: bool| {
        view(
            state(&pool),
            company_id,
            agent.to_string(),
            headers_for("specter"),
            ViewQuery {
                limit: None,
                before: None,
            },
            journal,
        )
    };
    let Json(events) = read("researcher", false).await.expect("events");
    let kinds: Vec<&str> = events["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["kind"].as_str().unwrap())
        .collect();
    assert_eq!(kinds, vec!["wake", "message"], "newest first: {events}");
    assert!(
        !events.to_string().contains("private body text"),
        "views never carry message bodies"
    );
    let Json(journal) = read("specter", true).await.expect("journal");
    assert_eq!(journal["items"][0]["kind"], "message_sent", "{journal}");
    let Json(empty) = read("specter", false).await.expect("sender events");
    assert_eq!(
        empty["items"],
        json!([]),
        "a sender's own message is not its event"
    );
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn a_committed_schedule_compiles_from_the_git_workspace(pool: PgPool) {
    let home = tempfile::Builder::new()
        .prefix("hsm-instance-ws-")
        .tempdir()
        .expect("home");
    let company_id = company(&pool, Some(home.path())).await;
    principal(&pool, company_id, "specter", &[SCOPE_TASKS]).await;
    assert_eq!(
        wakes::sync_company_schedule(&pool, company_id, home.path()).await,
        Ok(None),
        "a workspace that is not a repository has no schedule"
    );
    git_workspace::ensure_repo(home.path(), "owner")
        .await
        .expect("open for git");
    std::fs::write(home.path().join(schedule::SCHEDULE_FILE), SCHEDULE).unwrap();
    assert_eq!(
        wakes::sync_company_schedule(&pool, company_id, home.path()).await,
        Ok(None),
        "an uncommitted schedule is not compiled"
    );
    git_workspace::commit_path(home.path(), schedule::SCHEDULE_FILE, "owner", "schedule")
        .await
        .expect("commit");
    assert_eq!(
        wakes::sync_company_schedule(&pool, company_id, home.path()).await,
        Ok(Some(wakes::CompileOutcome::Compiled { rules: 3 }))
    );
    assert_eq!(
        wakes::sync_company_schedule(&pool, company_id, home.path()).await,
        Ok(None),
        "an unchanged blob is not recompiled"
    );
}
