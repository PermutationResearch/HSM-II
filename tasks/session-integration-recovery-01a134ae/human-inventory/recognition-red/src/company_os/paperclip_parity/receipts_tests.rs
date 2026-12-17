use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
};
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

use super::{receipt_show, receipt_verify, receipts};
use crate::company_os::run_execution_events::{self, AppendRunEventBody};
use crate::console::ConsoleState;

async fn append_event(
    pool: &PgPool,
    company_id: Uuid,
    run_id: Uuid,
    task_id: Uuid,
    event_type: &str,
    phase: &str,
    payload: serde_json::Value,
) {
    run_execution_events::append(
        pool,
        run_id,
        company_id,
        Some(task_id),
        &AppendRunEventBody {
            event_type: event_type.into(),
            phase: Some(phase.into()),
            lane: None,
            backend: None,
            model: None,
            tool_name: None,
            duration_ms: None,
            error_code: None,
            fallback_reason: None,
            payload: Some(payload),
        },
    )
    .await
    .expect("append execution event");
}

async fn principal_headers(pool: &PgPool, company_id: Uuid) -> HeaderMap {
    let bootstrap =
        crate::company_os::work_package_api::bootstrap_owner_principal(pool, company_id, true)
            .await
            .expect("bootstrap receipt reader");
    let mut headers = HeaderMap::new();
    headers.insert(
        crate::company_os::work_package_governance::PRINCIPAL_TOKEN_HEADER,
        bootstrap["principal_token"]
            .as_str()
            .expect("principal token")
            .parse()
            .expect("principal header"),
    );
    headers
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn unified_receipts_mask_every_pending_run_payload(pool: PgPool) {
    let company_id: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) VALUES('receipt-pending-mask','Receipt pending mask') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .expect("seed company");
    let task_id: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,display_number) VALUES($1,'Pending receipt task',1) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("seed task");
    let pending_run_id: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_runs(company_id,task_id,status) VALUES($1,$2,'running') RETURNING id",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("seed pending run");
    append_event(
        &pool,
        company_id,
        pending_run_id,
        task_id,
        "external_adapter_runner_completed",
        "complete",
        json!({"summary":"TERMINAL_SECRET","message":"TERMINAL_SECRET"}),
    )
    .await;
    append_event(
        &pool,
        company_id,
        pending_run_id,
        task_id,
        "tool_result",
        "tool",
        json!({"result":"NONTERMINAL_SECRET"}),
    )
    .await;
    let ordinary_run_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO agent_runs(company_id,task_id,status,meta) VALUES($1,$2,'running','{"task_lifecycle_authority":"none","result_classification":"observational_nonterminal"}'::jsonb) RETURNING id"#,
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("seed ordinary run");
    append_event(
        &pool,
        company_id,
        ordinary_run_id,
        task_id,
        "tool_result",
        "tool",
        json!({"result":"VISIBLE_CONTROL"}),
    )
    .await;
    sqlx::query("UPDATE agent_runs SET status='settlement_pending' WHERE id=$1")
        .bind(pending_run_id)
        .execute(&pool)
        .await
        .expect("stage pending run");

    let headers = principal_headers(&pool, company_id).await;
    let state = ConsoleState::new("/tmp/hsm-unified-receipts".into(), Some(pool));
    let response = receipts(State(state), Path(company_id), headers)
        .await
        .expect("load unified receipts")
        .0;
    let items = response["receipts"].as_array().expect("receipt array");
    let pending = items
        .iter()
        .filter(|item| item["subject_id"] == pending_run_id.to_string())
        .collect::<Vec<_>>();
    assert_eq!(pending.len(), 2);
    for item in &pending {
        assert_eq!(
            item["payload"],
            json!({
                "external_close_required": true,
                "result_withheld_until_settlement": true,
            })
        );
        let encoded = item.to_string();
        assert!(!encoded.contains("TERMINAL_SECRET"));
        assert!(!encoded.contains("NONTERMINAL_SECRET"));
    }
    let terminal = pending
        .iter()
        .find(|item| item["kind"] == "execution_settlement_pending")
        .expect("masked terminal event");
    assert_eq!(terminal["phase"], "settlement_pending");
    let nonterminal = pending
        .iter()
        .find(|item| item["kind"] == "tool_result")
        .expect("masked nonterminal event");
    assert_eq!(nonterminal["phase"], "tool");

    let ordinary = items
        .iter()
        .find(|item| item["subject_id"] == ordinary_run_id.to_string())
        .expect("ordinary run receipt");
    assert_eq!(ordinary["payload"]["result"], "VISIBLE_CONTROL");
    assert_eq!(ordinary["family"], "run_event");
    assert!(ordinary["id"].as_str().unwrap().starts_with("run_event:"));
    assert_eq!(ordinary["verification_supported"], false);
}

async fn insert_terminal_receipt(
    pool: &PgPool,
    company_id: Uuid,
    task_id: Uuid,
    sequence: i64,
    previous_hash: &str,
    force_hash: Option<&str>,
) -> Uuid {
    insert_terminal_receipt_at(
        pool,
        company_id,
        task_id,
        sequence,
        previous_hash,
        force_hash,
        chrono::Utc::now(),
    )
    .await
}

async fn insert_terminal_receipt_at(
    pool: &PgPool,
    company_id: Uuid,
    task_id: Uuid,
    sequence: i64,
    previous_hash: &str,
    force_hash: Option<&str>,
    created_at: chrono::DateTime<chrono::Utc>,
) -> Uuid {
    let id = Uuid::new_v4();
    let payload = json!({"schema":"company_os.terminal_receipt.v2","test":sequence});
    let computed: String = sqlx::query_scalar(
        "SELECT company_terminal_receipt_hash($1,$2,$3,$4,NULL,0,'done','terminal_settled',$5,$6)",
    )
    .bind(id)
    .bind(company_id)
    .bind(sequence)
    .bind(task_id)
    .bind(previous_hash)
    .bind(sqlx::types::Json(payload.clone()))
    .fetch_one(pool)
    .await
    .expect("compute terminal receipt hash");
    let receipt_hash = force_hash.unwrap_or(&computed);
    sqlx::query(
        r#"INSERT INTO company_terminal_receipts(
               id,company_id,sequence,task_id,run_id,terminal_generation,
               terminal_state,receipt_kind,previous_hash,receipt_hash,payload,created_at
           ) VALUES($1,$2,$3,$4,NULL,0,'done','terminal_settled',$5,$6,$7,$8)"#,
    )
    .bind(id)
    .bind(company_id)
    .bind(sequence)
    .bind(task_id)
    .bind(previous_hash)
    .bind(receipt_hash)
    .bind(sqlx::types::Json(payload))
    .bind(created_at)
    .execute(pool)
    .await
    .expect("insert terminal receipt");
    sqlx::query(
        r#"INSERT INTO company_terminal_receipt_heads(company_id,last_sequence,last_receipt_hash)
           VALUES($1,$2,$3)
           ON CONFLICT(company_id) DO UPDATE
           SET last_sequence=EXCLUDED.last_sequence,last_receipt_hash=EXCLUDED.last_receipt_hash"#,
    )
    .bind(company_id)
    .bind(sequence)
    .bind(receipt_hash)
    .execute(pool)
    .await
    .expect("advance terminal receipt head");
    id
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn receipt_show_and_verify_use_company_scoped_authoritative_terminal_evidence(pool: PgPool) {
    let company_id: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) VALUES('receipt-verify-a','Receipt verify A') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let other_company_id: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) VALUES('receipt-verify-b','Receipt verify B') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let task_id: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,display_number) VALUES($1,'Receipt task A',1) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let other_task_id: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,display_number) VALUES($1,'Receipt task B',1) RETURNING id",
    )
    .bind(other_company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let zero_hash = "0".repeat(64);
    let receipt_id = insert_terminal_receipt(&pool, company_id, task_id, 1, &zero_hash, None).await;
    let foreign_receipt_id =
        insert_terminal_receipt(&pool, other_company_id, other_task_id, 1, &zero_hash, None).await;
    let headers = principal_headers(&pool, company_id).await;
    let state = ConsoleState::new("/tmp/hsm-terminal-receipt".into(), Some(pool.clone()));

    let shown = receipt_show(
        State(state.clone()),
        Path((company_id, format!("terminal:{receipt_id}"))),
        headers.clone(),
    )
    .await
    .expect("show own terminal receipt")
    .0;
    assert_eq!(shown["receipt"]["id"], format!("terminal:{receipt_id}"));
    assert_eq!(shown["receipt"]["sequence"], 1);
    assert_eq!(shown["receipt"]["verification_supported"], true);

    let verified = receipt_verify(
        State(state.clone()),
        Path((company_id, format!("terminal:{receipt_id}"))),
        headers.clone(),
    )
    .await
    .expect("verify own terminal receipt")
    .0;
    assert_eq!(verified["verification_supported"], true);
    assert_eq!(verified["verified"], true);
    assert_eq!(verified["evidence"]["hash_matches"], true);
    assert_eq!(verified["evidence"]["previous_link_matches"], true);
    assert_eq!(verified["evidence"]["company_chain"]["valid"], true);
    assert_eq!(
        verified["evidence"]["company_chain"]["expected_head_hash"],
        shown["receipt"]["receipt_hash"]
    );

    let cross_company = receipt_show(
        State(state),
        Path((company_id, format!("terminal:{foreign_receipt_id}"))),
        headers,
    )
    .await
    .unwrap_err();
    assert_eq!(cross_company.0, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn receipt_verify_reports_unsupported_families_and_detects_bad_terminal_hashes(pool: PgPool) {
    let company_id: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) VALUES('receipt-verify-contract','Receipt verify contract') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let task_id: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,display_number) VALUES($1,'Receipt contract task',1) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let governance_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO governance_events(company_id,actor,action,subject_type,subject_id,payload)
           VALUES($1,'test','observed','task',$2,'{}') RETURNING id"#,
    )
    .bind(company_id)
    .bind(task_id.to_string())
    .fetch_one(&pool)
    .await
    .unwrap();
    let bad_hash = "f".repeat(64);
    let bad_receipt_id = insert_terminal_receipt(
        &pool,
        company_id,
        task_id,
        1,
        &"0".repeat(64),
        Some(&bad_hash),
    )
    .await;
    let headers = principal_headers(&pool, company_id).await;
    let state = ConsoleState::new("/tmp/hsm-receipt-contract".into(), Some(pool));

    let unsupported = receipt_verify(
        State(state.clone()),
        Path((company_id, format!("governance:{governance_id}"))),
        headers.clone(),
    )
    .await
    .expect("classify unsupported receipt family")
    .0;
    assert_eq!(unsupported["verification_supported"], false);
    assert!(unsupported["verified"].is_null());
    assert_eq!(unsupported["reason"], "no_authoritative_digest_contract");

    let invalid = receipt_verify(
        State(state),
        Path((company_id, format!("terminal:{bad_receipt_id}"))),
        headers,
    )
    .await
    .expect("report invalid receipt evidence")
    .0;
    assert_eq!(invalid["verification_supported"], true);
    assert_eq!(invalid["verified"], false);
    assert_eq!(invalid["evidence"]["hash_matches"], false);
    assert_eq!(invalid["evidence"]["company_chain"]["valid"], false);
}

/// Regression: the unified timeline used to sort by comparing each item's `ts` field as a
/// plain string, but the `governance` family's `ts` comes from a Postgres `created_at::text`
/// cast (space-separated, e.g. "2024-06-01 23:00:00+00") while the `terminal` family embeds a
/// `chrono::DateTime<Utc>` directly (RFC 3339, "T"-separated, e.g. "2024-06-01T00:05:00+00:00").
/// Because `' ' < 'T'` in ASCII, any terminal-family timestamp sorted lexicographically ahead
/// of any governance-family timestamp on the same calendar day, regardless of which one was
/// actually more recent. This seeds a governance event late in the day and a terminal receipt
/// early the same day -- the governance event is the more recent of the two -- and asserts the
/// unified timeline (most-recent-first) puts it first.
#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn unified_receipts_order_survives_mixed_ts_string_formats_on_the_same_day(pool: PgPool) {
    let company_id: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) VALUES('receipt-ts-format-order','Receipt ts format order') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let task_id: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,display_number) VALUES($1,'ts format order task',1) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();

    let day_start = chrono::Utc::now()
        .date_naive()
        .and_hms_opt(0, 0, 0)
        .expect("midnight is a valid time")
        .and_utc();
    // Same calendar day as the terminal receipt below, but 23h later in the day -- the more
    // recent of the two.
    let governance_ts = day_start + chrono::Duration::hours(23);
    let governance_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO governance_events(company_id,actor,action,subject_type,subject_id,payload,created_at)
           VALUES($1,'test','observed','task',$2,'{}',$3) RETURNING id"#,
    )
    .bind(company_id)
    .bind(task_id.to_string())
    .bind(governance_ts)
    .fetch_one(&pool)
    .await
    .unwrap();

    // Same calendar day, but early in the day -- the earlier of the two.
    let terminal_ts = day_start + chrono::Duration::minutes(5);
    let terminal_id = insert_terminal_receipt_at(
        &pool,
        company_id,
        task_id,
        1,
        &"0".repeat(64),
        None,
        terminal_ts,
    )
    .await;

    let headers = principal_headers(&pool, company_id).await;
    let state = ConsoleState::new("/tmp/hsm-receipt-ts-format-order".into(), Some(pool));
    let response = receipts(State(state), Path(company_id), headers)
        .await
        .expect("load unified receipts")
        .0;
    let items = response["receipts"].as_array().expect("receipt array");

    let governance_index = items
        .iter()
        .position(|item| item["id"] == format!("governance:{governance_id}"))
        .expect("governance item present");
    let terminal_index = items
        .iter()
        .position(|item| item["id"] == format!("terminal:{terminal_id}"))
        .expect("terminal item present");
    assert!(
        governance_index < terminal_index,
        "the governance event (23:00) is more recent than the terminal receipt (00:05) on the \
         same day and must sort first in a most-recent-first timeline, regardless of the two \
         families' different `ts` string formats: governance_index={governance_index}, \
         terminal_index={terminal_index}"
    );
}
