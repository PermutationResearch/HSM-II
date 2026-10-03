use super::*;
use crate::company_os::desktop_control::{DesktopFrameObservation, DesktopUiObservation};

fn adapter() -> LocalDesktopAdapter {
    // This executable must never be reached by rejected operations in these tests.
    LocalDesktopAdapter::new(
        PathBuf::from("/usr/bin/false"),
        vec!["com.apple.TextEdit".into()],
    )
    .unwrap()
}

fn observation() -> DesktopObservation {
    DesktopObservation {
        captured_at: Utc::now(),
        frame: DesktopFrameObservation {
            width: 800,
            height: 600,
            scale_factor: 1.0,
            display_origin_x: 0,
            display_origin_y: 0,
            screenshot_digest: format!("sha256:{}", "a".repeat(64)),
            artifact_ref: None,
        },
        snapshot: Some(DesktopUiObservation {
            tree_digest: format!("sha256:{}", "b".repeat(64)),
            node_count: 1,
            artifact_ref: None,
        }),
        content: json!({"target_bundle_id":"com.apple.TextEdit","pid":42,"tree":[{"node_ref":"root"}]}),
    }
}

fn request(frame_id: Uuid, snapshot_id: Uuid) -> DesktopComputerRequest {
    serde_json::from_value(json!({"schema":"hsm.company_os.desktop_computer.v1",
        "idempotency_key":"test-input","operation":"key","frame_id":frame_id,
        "snapshot_id":snapshot_id,"key":"Meta+Q"}))
    .unwrap()
}

#[test]
fn native_helper_configuration_requires_explicit_app_scope() {
    assert!(
        LocalDesktopAdapter::new(
            PathBuf::from("relative-helper"),
            vec!["com.apple.TextEdit".into()]
        )
        .is_err()
    );
    assert!(LocalDesktopAdapter::new(PathBuf::from("/usr/bin/false"), vec![]).is_err());
    assert!(LocalDesktopAdapter::new(PathBuf::from("/usr/bin/false"), vec!["*".into()]).is_err());
}

#[test]
fn desktop_authority_requires_an_explicit_matching_host_operator() {
    assert!(
        !adapter().authorizes_principal("owner"),
        "company/app configuration alone must not authorize a principal"
    );
    let adapter = adapter()
        .with_operator_principal("local-owner".into())
        .unwrap();
    assert!(adapter.authorizes_principal("local-owner"));
    for other in ["owner", "admin", "worker", "Local-Owner", "local-owner "] {
        assert!(
            !adapter.authorizes_principal(other),
            "host operator pin must not authorize {other}"
        );
    }
    assert!(super::super::principal_authorized(
        &adapter,
        "local-owner",
        "local-owner"
    ));
    assert!(
        !super::super::principal_authorized(&adapter, "worker", "local-owner"),
        "another authenticated principal cannot present the operator grant"
    );
    assert!(
        !super::super::principal_authorized(&adapter, "local-owner", "worker"),
        "operator authentication cannot widen another principal's grant"
    );
}

#[test]
fn malformed_operator_identity_is_not_silently_normalized() {
    for principal in ["", " owner", "owner ", "owner\n"] {
        assert!(adapter().with_operator_principal(principal.into()).is_err());
    }
}

#[tokio::test]
async fn input_cannot_reuse_another_runs_native_observation() {
    let adapter = adapter();
    let run = Uuid::new_v4();
    let frame = Uuid::new_v4();
    let snapshot = Uuid::new_v4();
    adapter
        .bind_observation(run, frame, Some(snapshot), &observation())
        .unwrap();
    let error = adapter
        .execute(Uuid::new_v4(), &request(frame, snapshot))
        .await
        .unwrap_err();
    assert!(
        error.contains("another run"),
        "foreign run must fail before helper input: {error}"
    );
}

#[tokio::test]
async fn input_cannot_mix_observed_frames_and_snapshots() {
    let adapter = adapter();
    let run = Uuid::new_v4();
    let frame = Uuid::new_v4();
    adapter
        .bind_observation(run, frame, Some(Uuid::new_v4()), &observation())
        .unwrap();
    let error = adapter
        .execute(run, &request(frame, Uuid::new_v4()))
        .await
        .unwrap_err();
    assert!(
        error.contains("another run or snapshot"),
        "mixed snapshot must fail before helper input: {error}"
    );
}

#[tokio::test]
async fn target_outside_allowed_apps_never_reaches_helper() {
    let error = adapter()
        .observe_target(Uuid::new_v4(), Some("com.apple.Terminal"))
        .await
        .unwrap_err();
    assert!(
        error.contains("outside the host allowed list"),
        "unlisted app must be refused: {error}"
    );
}

#[tokio::test]
async fn multiple_allowed_apps_require_an_explicit_observation_target() {
    let adapter = LocalDesktopAdapter::new(
        PathBuf::from("/usr/bin/false"),
        vec!["com.apple.TextEdit".into(), "com.apple.Safari".into()],
    )
    .unwrap();
    let error = adapter.observe(Uuid::new_v4()).await.unwrap_err();
    assert!(
        error.contains("target_bundle_id is required"),
        "ambiguous target must fail before capture: {error}"
    );
}

#[test]
fn expired_native_evidence_cannot_be_bound_for_input() {
    let mut observed = observation();
    observed.captured_at = Utc::now() - chrono::Duration::seconds(31);
    let error = adapter()
        .bind_observation(Uuid::new_v4(), Uuid::new_v4(), None, &observed)
        .unwrap_err();
    assert!(
        error.contains("stale"),
        "expired observations must be refused: {error}"
    );
}

#[tokio::test]
async fn local_stop_refuses_observation_without_starting_helper() {
    let stop = tempfile::NamedTempFile::new().unwrap();
    let mut adapter = adapter();
    adapter.stop_file = Some(stop.path().to_owned());
    let error = adapter.observe(Uuid::new_v4()).await.unwrap_err();
    assert!(
        error.contains("stopped by the local operator"),
        "stop must fence helper launch: {error}"
    );
}
