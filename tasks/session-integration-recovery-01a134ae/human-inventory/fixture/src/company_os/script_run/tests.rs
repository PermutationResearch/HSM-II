use std::os::unix::fs::PermissionsExt;

use serde_json::json;
use sqlx::PgPool;

use super::*;
use crate::company_os::trigger_delivery::trigger_subscription_tick_with;

const TIMEOUT: Duration = Duration::from_secs(60);

fn exited(
    stdout: &str,
    stderr: &str,
    code: i32,
) -> Result<(String, String, i32), OwnedProcessError> {
    Ok((stdout.to_string(), stderr.to_string(), code))
}

fn write_script(dir: &Path, name: &str, body: &str) {
    let path = dir.join(name);
    std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).expect("write script");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).expect("chmod");
}

fn enabled(root: &Path) -> ScriptRunConfig {
    ScriptRunConfig {
        enabled: true,
        root: Some(root.to_path_buf()),
    }
}

#[test]
fn script_names_must_be_bare_file_names() {
    assert!(validate_script_name("disk-check.sh").is_ok());
    assert!(validate_script_name("report_v2.py").is_ok());
    for bad in [
        "",
        "../escape.sh",
        "sub/dir.sh",
        ".hidden",
        "..",
        "a b.sh",
        "x;rm",
        "/bin/sh",
    ] {
        assert!(
            validate_script_name(bad).is_err(),
            "{bad:?} must be rejected"
        );
    }
}

#[test]
fn spec_applies_defaults_and_bounds_timeout() {
    let spec = parse_spec(&json!({ "script": "a.sh" })).expect("minimal spec");
    assert_eq!(spec.timeout, Duration::from_secs(DEFAULT_TIMEOUT_SECS));
    assert_eq!(spec.channel, DEFAULT_CHANNEL);
    assert!(parse_spec(&json!({ "script": "a.sh", "timeout_sec": 0 })).is_err());
    assert!(parse_spec(&json!({ "script": "a.sh", "timeout_sec": MAX_TIMEOUT_SECS + 1 })).is_err());
    assert!(parse_spec(&json!({ "script": "a.sh", "channel": "ops alerts" })).is_err());
    assert!(parse_spec(&Value::Null).is_err(), "script is required");
}

#[test]
fn non_empty_stdout_is_delivered_verbatim() {
    assert_eq!(
        classify(&exited("disk 42% used\n", "", 0), TIMEOUT),
        ScriptOutcome::Deliver {
            text: "disk 42% used".into(),
            truncated: false
        }
    );
}

#[test]
fn empty_stdout_is_silent() {
    assert_eq!(
        classify(&exited("  \n", "noise on stderr", 0), TIMEOUT),
        ScriptOutcome::Silent {
            reason: "empty_stdout"
        }
    );
}

#[test]
fn control_line_opts_out_or_is_stripped() {
    for control in [r#"{"deliver": false}"#, r#"{"wakeAgent": false}"#] {
        assert_eq!(
            classify(
                &exited(&format!("checked 3 hosts\n{control}\n"), "", 0),
                TIMEOUT
            ),
            ScriptOutcome::Silent {
                reason: "script_opted_out"
            },
            "{control}"
        );
    }
    assert_eq!(
        classify(&exited("changed!\n{\"deliver\": true}", "", 0), TIMEOUT),
        ScriptOutcome::Deliver {
            text: "changed!".into(),
            truncated: false
        }
    );
    // A JSON last line without a control key is ordinary output.
    assert_eq!(
        classify(&exited("{\"count\": 3}", "", 0), TIMEOUT),
        ScriptOutcome::Deliver {
            text: "{\"count\": 3}".into(),
            truncated: false
        }
    );
}

#[test]
fn oversized_stdout_is_capped_and_flagged() {
    let long = "x".repeat(MAX_DELIVERED_CHARS + 10);
    match classify(&exited(&long, "", 0), TIMEOUT) {
        ScriptOutcome::Deliver { text, truncated } => {
            assert_eq!(text.chars().count(), MAX_DELIVERED_CHARS);
            assert!(truncated);
        }
        other => panic!("expected delivery, got {other:?}"),
    }
}

#[test]
fn failures_carry_reason_codes() {
    match classify(&exited("partial", "boom\n", 3), TIMEOUT) {
        ScriptOutcome::Failed {
            reason_code,
            detail,
        } => {
            assert_eq!(reason_code, "nonzero_exit");
            assert!(
                detail.contains("code 3") && detail.contains("boom"),
                "{detail}"
            );
        }
        other => panic!("expected failure, got {other:?}"),
    }
    assert!(matches!(
        classify(&Err(OwnedProcessError::TimedOut), TIMEOUT),
        ScriptOutcome::Failed {
            reason_code: "timeout",
            ..
        }
    ));
    assert!(matches!(
        classify(
            &Err(OwnedProcessError::Spawn("exec format error".into())),
            TIMEOUT
        ),
        ScriptOutcome::Failed {
            reason_code: "spawn_failed",
            ..
        }
    ));
}

#[test]
fn resolution_is_confined_to_the_company_directory() {
    let root = tempfile::tempdir().expect("root");
    let company_id = Uuid::new_v4();
    let company_dir = root.path().join(company_id.to_string());
    std::fs::create_dir(&company_dir).expect("company dir");
    write_script(&company_dir, "ok.sh", "echo ok");
    std::fs::write(company_dir.join("plain.sh"), "echo no").expect("plain");
    let outside = root.path().join("outside.sh");
    write_script(root.path(), "outside.sh", "echo escaped");
    std::os::unix::fs::symlink(&outside, company_dir.join("link.sh")).expect("symlink");

    let (_, path) = resolve_script(root.path(), company_id, "ok.sh").expect("contained script");
    assert!(path.ends_with("ok.sh"));
    let code = |script: &str| {
        resolve_script(root.path(), company_id, script)
            .unwrap_err()
            .reason_code
    };
    assert_eq!(code("plain.sh"), "script_not_executable");
    assert_eq!(code("link.sh"), "script_outside_company_dir");
    assert_eq!(code("missing.sh"), "script_not_found");
    assert_eq!(
        resolve_script(root.path(), Uuid::new_v4(), "ok.sh")
            .unwrap_err()
            .reason_code,
        "script_dir_missing",
        "another company's directory is not reachable"
    );
}

#[test]
fn webhook_and_disabled_hosts_are_refused_before_resolution() {
    let payload = json!({ "script": "ok.sh" });
    let request = |trigger_kind| ScriptRunRequest {
        company_id: Uuid::new_v4(),
        subscription_id: Uuid::new_v4(),
        trigger_kind,
        action_payload: &payload,
        previous_error: None,
        actor: "test",
        governance: None,
    };
    let root = tempfile::tempdir().expect("root");
    assert_eq!(
        admit(&ScriptRunConfig::default(), &request("manual"))
            .unwrap_err()
            .reason_code,
        "script_runs_disabled"
    );
    assert_eq!(
        admit(&enabled(root.path()), &request("webhook"))
            .unwrap_err()
            .reason_code,
        "webhook_trigger_not_allowed"
    );
}

async fn seed_company(pool: &PgPool, slug: &str) -> Uuid {
    sqlx::query_scalar("INSERT INTO companies (slug, display_name) VALUES ($1, $1) RETURNING id")
        .bind(slug)
        .fetch_one(pool)
        .await
        .expect("seed company")
}

/// A schedule subscription whose yearly occurrence (Jan 1) lies between its
/// creation and now, so exactly one occurrence is due regardless of today.
async fn seed_due_script_subscription(pool: &PgPool, company_id: Uuid, script: &str) -> Uuid {
    sqlx::query_scalar(
        r#"INSERT INTO company_trigger_subscriptions
           (company_id, connector_key, provider_key, event_type, trigger_kind, filter_spec,
            action_type, action_payload, status, created_by, created_at)
           VALUES ($1, 'company_os', 'script', 'schedule', 'schedule', $2,
                   'company_script_run', $3, 'active', 'test', now() - interval '400 days')
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(sqlx::types::Json(json!({ "cron": "0 0 1 1 *" })))
    .bind(sqlx::types::Json(
        json!({ "script": script, "timeout_sec": 10 }),
    ))
    .fetch_one(pool)
    .await
    .expect("seed script subscription")
}

async fn tick_once(pool: &PgPool, config: &ScriptRunConfig) -> Vec<String> {
    let handles = trigger_subscription_tick_with(pool, config)
        .await
        .expect("tick");
    let mut outcomes = Vec::new();
    for handle in handles {
        outcomes.push(handle.await.expect("script run task").outcome);
    }
    outcomes
}

async fn channel_bodies(pool: &PgPool, company_id: Uuid) -> Vec<String> {
    sqlx::query_scalar(
        r#"SELECT m.body FROM agent_channel_messages m
           JOIN agent_channels c ON c.company_id = m.company_id AND c.id = m.channel_id
           WHERE m.company_id = $1 AND c.kind = 'broadcast' AND c.name = 'script-runs'
           ORDER BY m.sequence"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .expect("channel messages")
}

async fn receipt_count(pool: &PgPool, company_id: Uuid, action: &str) -> i64 {
    sqlx::query_scalar(
        "SELECT count(*) FROM governance_events WHERE company_id = $1 AND action = $2",
    )
    .bind(company_id)
    .bind(action)
    .fetch_one(pool)
    .await
    .expect("receipt count")
}

fn provision(root: &Path, company_id: Uuid, script: &str, body: &str) {
    let dir = root.join(company_id.to_string());
    std::fs::create_dir_all(&dir).expect("company dir");
    write_script(&dir, script, body);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn due_script_delivers_stdout_to_channel_without_creating_a_task(pool: PgPool) {
    let root = tempfile::tempdir().expect("root");
    let company_id = seed_company(&pool, "script-run-deliver").await;
    provision(
        root.path(),
        company_id,
        "report.sh",
        "printf 'disk 42%% used\\n'",
    );
    let sub = seed_due_script_subscription(&pool, company_id, "report.sh").await;
    let config = enabled(root.path());

    assert_eq!(tick_once(&pool, &config).await, vec!["success".to_string()]);

    assert_eq!(
        channel_bodies(&pool, company_id).await,
        vec!["disk 42% used".to_string()]
    );
    assert_eq!(receipt_count(&pool, company_id, COMPLETED_ACTION).await, 1);
    let tasks: i64 = sqlx::query_scalar("SELECT count(*) FROM tasks WHERE company_id = $1")
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("task count");
    assert_eq!(tasks, 0, "a script run must not create agent work");
    let watermark: Option<chrono::DateTime<chrono::Utc>> = sqlx::query_scalar(
        "SELECT last_delivered_at FROM company_trigger_subscriptions WHERE id = $1",
    )
    .bind(sub)
    .fetch_one(&pool)
    .await
    .expect("watermark");
    assert!(watermark.is_some(), "the occurrence must be claimed");

    assert!(
        tick_once(&pool, &config).await.is_empty(),
        "a consumed occurrence must not run again"
    );
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn script_environment_does_not_inherit_console_secrets(pool: PgPool) {
    let root = tempfile::tempdir().expect("root");
    let company_id = seed_company(&pool, "script-run-env").await;
    // sqlx::test itself requires DATABASE_URL in this process's environment.
    assert!(std::env::var("DATABASE_URL").is_ok());
    provision(
        root.path(),
        company_id,
        "env.sh",
        "echo \"db=${DATABASE_URL:-unset} company=$HSM_COMPANY_ID\"",
    );
    seed_due_script_subscription(&pool, company_id, "env.sh").await;

    tick_once(&pool, &enabled(root.path())).await;

    assert_eq!(
        channel_bodies(&pool, company_id).await,
        vec![format!("db=unset company={company_id}")]
    );
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn opted_out_script_posts_nothing(pool: PgPool) {
    let root = tempfile::tempdir().expect("root");
    let company_id = seed_company(&pool, "script-run-silent").await;
    provision(
        root.path(),
        company_id,
        "quiet.sh",
        "echo 'no change'; echo '{\"deliver\": false}'",
    );
    seed_due_script_subscription(&pool, company_id, "quiet.sh").await;

    assert_eq!(
        tick_once(&pool, &enabled(root.path())).await,
        vec!["success".to_string()]
    );

    assert!(channel_bodies(&pool, company_id).await.is_empty());
    let silent: Option<String> = sqlx::query_scalar(
        "SELECT payload->>'silent_reason' FROM governance_events WHERE company_id = $1 AND action = $2",
    )
    .bind(company_id)
    .bind(COMPLETED_ACTION)
    .fetch_one(&pool)
    .await
    .expect("completion receipt");
    assert_eq!(silent.as_deref(), Some("script_opted_out"));
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn failing_script_posts_alert_and_records_error(pool: PgPool) {
    let root = tempfile::tempdir().expect("root");
    let company_id = seed_company(&pool, "script-run-fail").await;
    provision(
        root.path(),
        company_id,
        "broken.sh",
        "echo boom >&2; exit 3",
    );
    let sub = seed_due_script_subscription(&pool, company_id, "broken.sh").await;

    assert_eq!(
        tick_once(&pool, &enabled(root.path())).await,
        vec!["error".to_string()]
    );

    let bodies = channel_bodies(&pool, company_id).await;
    assert_eq!(bodies.len(), 1);
    assert!(
        bodies[0].contains("broken.sh")
            && bodies[0].contains("nonzero_exit")
            && bodies[0].contains("boom"),
        "{}",
        bodies[0]
    );
    assert_eq!(receipt_count(&pool, company_id, FAILED_ACTION).await, 1);
    let last_error: Option<String> =
        sqlx::query_scalar("SELECT last_error FROM company_trigger_subscriptions WHERE id = $1")
            .bind(sub)
            .fetch_one(&pool)
            .await
            .expect("last_error");
    assert!(
        last_error
            .unwrap_or_default()
            .starts_with("script run failed (nonzero_exit)"),
        "failure must be visible on the subscription"
    );
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn disabled_host_refuses_manual_run_with_receipt_and_schedules_nothing(pool: PgPool) {
    let company_id = seed_company(&pool, "script-run-disabled").await;
    let sub = seed_due_script_subscription(&pool, company_id, "report.sh").await;
    let disabled = ScriptRunConfig::default();

    assert!(tick_once(&pool, &disabled).await.is_empty());
    assert_eq!(receipt_count(&pool, company_id, REFUSED_ACTION).await, 0);

    let payload = json!({ "script": "report.sh" });
    let governance = json!({ "principal": "operator" });
    let result = run(
        &pool,
        &disabled,
        &ScriptRunRequest {
            company_id,
            subscription_id: sub,
            trigger_kind: "schedule",
            action_payload: &payload,
            previous_error: None,
            actor: "operator",
            governance: Some(&governance),
        },
    )
    .await;

    assert_eq!(result.outcome, "skipped");
    assert_eq!(result.detail["reason_code"], "script_runs_disabled");
    let reason: Option<String> = sqlx::query_scalar(
        "SELECT payload->>'reason_code' FROM governance_events WHERE company_id = $1 AND action = $2",
    )
    .bind(company_id)
    .bind(REFUSED_ACTION)
    .fetch_one(&pool)
    .await
    .expect("refusal receipt");
    assert_eq!(reason.as_deref(), Some("script_runs_disabled"));
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn unchanged_scheduled_refusal_is_receipted_once(pool: PgPool) {
    let root = tempfile::tempdir().expect("root");
    let company_id = seed_company(&pool, "script-run-missing").await;
    std::fs::create_dir_all(root.path().join(company_id.to_string())).expect("company dir");
    let sub = seed_due_script_subscription(&pool, company_id, "missing.sh").await;
    let config = enabled(root.path());

    assert_eq!(tick_once(&pool, &config).await, vec!["skipped".to_string()]);
    assert_eq!(receipt_count(&pool, company_id, REFUSED_ACTION).await, 1);

    // Make the next occurrence due again; the refusal is unchanged.
    sqlx::query("UPDATE company_trigger_subscriptions SET last_delivered_at = now() - interval '400 days' WHERE id = $1")
        .bind(sub)
        .execute(&pool)
        .await
        .expect("rewind watermark");
    assert_eq!(tick_once(&pool, &config).await, vec!["skipped".to_string()]);
    assert_eq!(
        receipt_count(&pool, company_id, REFUSED_ACTION).await,
        1,
        "an unchanged scheduled refusal must not re-receipt every occurrence"
    );
}
