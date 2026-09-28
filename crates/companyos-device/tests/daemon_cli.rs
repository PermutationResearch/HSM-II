use serde_json::Value;
use std::process::Command;

fn companyos(home: &std::path::Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_companyos"));
    command
        .env("COMPANYOS_HOME", home)
        .env("COMPANYOS_SERVICE_MODE", "direct")
        .env(
            "COMPANYOS_DAEMON_BIN",
            env!("CARGO_BIN_EXE_companyos-daemon"),
        );
    command
}

/// Reads a session's events until `needle` appears or three seconds pass;
/// output timing depends on the daemon tick and the child, not on the test.
fn wait_for_event(home: &std::path::Path, session_id: &str, needle: &str) -> String {
    let mut last = String::new();
    for _ in 0..30 {
        let output = companyos(home)
            .args(["harness", "events", session_id, "--json"])
            .output()
            .expect("read events");
        last = String::from_utf8_lossy(&output.stdout).into_owned();
        if last.contains(needle) {
            return last;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    last
}

#[test]
fn employee_can_start_observe_restart_and_stop_the_live_daemon() {
    let home = tempfile::tempdir().expect("temporary Company OS home");

    let start = companyos(home.path())
        .args(["daemon", "start"])
        .output()
        .expect("run daemon start");
    assert!(
        start.status.success(),
        "start failed: {}",
        String::from_utf8_lossy(&start.stderr)
    );

    let status = companyos(home.path())
        .args(["status", "--json"])
        .output()
        .expect("run status");
    assert!(
        status.status.success(),
        "status failed: {}",
        String::from_utf8_lossy(&status.stderr)
    );
    let status: Value = serde_json::from_slice(&status.stdout).expect("status JSON");
    assert_eq!(status["daemon"]["healthy"], true);
    let first_pid = status["daemon"]["pid"].as_u64().expect("daemon pid");

    let restart = companyos(home.path())
        .args(["daemon", "restart"])
        .output()
        .expect("run daemon restart");
    assert!(
        restart.status.success(),
        "restart failed: {}",
        String::from_utf8_lossy(&restart.stderr)
    );
    let status = companyos(home.path())
        .args(["status", "--json"])
        .output()
        .expect("run status after restart");
    let status: Value = serde_json::from_slice(&status.stdout).expect("status JSON after restart");
    assert_eq!(status["daemon"]["healthy"], true);
    assert_ne!(status["daemon"]["pid"].as_u64(), Some(first_pid));

    let stop = companyos(home.path())
        .args(["daemon", "stop"])
        .output()
        .expect("run daemon stop");
    assert!(
        stop.status.success(),
        "stop failed: {}",
        String::from_utf8_lossy(&stop.stderr)
    );

    let stopped = companyos(home.path())
        .args(["daemon", "status", "--json"])
        .output()
        .expect("run stopped status");
    assert!(!stopped.status.success());
    let stopped: Value = serde_json::from_slice(&stopped.stdout).expect("stopped status JSON");
    assert_eq!(stopped["healthy"], false);
}

#[cfg(unix)]
#[test]
fn doctor_fix_starts_the_daemon_and_installs_an_allowed_missing_harness() {
    use std::{fs, os::unix::fs::PermissionsExt};

    let home = tempfile::tempdir().expect("temporary Company OS home");
    let binaries = home.path().join("test-bin");
    fs::create_dir(&binaries).expect("test bin directory");
    let codex = binaries.join("codex");
    fs::write(&codex, "#!/bin/sh\nexit 0\n").expect("fake Codex");
    fs::set_permissions(&codex, fs::Permissions::from_mode(0o755)).expect("fake Codex permissions");
    let npm = binaries.join("npm");
    fs::write(&npm, "#!/bin/sh\nprintf '#!/bin/sh\\nexit 0\\n' > \"$COMPANYOS_TEST_BIN/claude\"\n/bin/chmod 755 \"$COMPANYOS_TEST_BIN/claude\"\n").expect("fake npm");
    fs::set_permissions(&npm, fs::Permissions::from_mode(0o755)).expect("fake npm permissions");

    let output = companyos(home.path())
        .env("PATH", &binaries)
        .env("COMPANYOS_TEST_BIN", &binaries)
        .args(["doctor", "--fix"])
        .output()
        .expect("run doctor fix");
    assert!(
        output.status.success(),
        "doctor --fix failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("daemon: OK"), "{stdout}");
    assert!(
        stdout.contains("harness claude-code: available"),
        "{stdout}"
    );
    assert!(
        binaries.join("claude").is_file(),
        "allowed harness installer did not run"
    );

    let stop = companyos(home.path())
        .args(["daemon", "stop"])
        .output()
        .expect("stop repaired daemon");
    assert!(
        stop.status.success(),
        "stop failed: {}",
        String::from_utf8_lossy(&stop.stderr)
    );
}

#[cfg(unix)]
#[test]
fn employee_can_launch_attach_pause_resume_and_stop_claude_with_local_events() {
    use std::{fs, os::unix::fs::PermissionsExt};

    let home = tempfile::tempdir().expect("temporary Company OS home");
    let workspace = home.path().join("workspace");
    let binaries = home.path().join("test-bin");
    fs::create_dir(&workspace).expect("workspace");
    fs::create_dir(&binaries).expect("test bin");
    let claude = binaries.join("claude");
    fs::write(
        &claude,
        "#!/bin/sh\necho claude-ready\nwhile :; do /bin/sleep 1; done\n",
    )
    .expect("fake Claude");
    fs::set_permissions(&claude, fs::Permissions::from_mode(0o755))
        .expect("fake Claude permissions");

    let mut start = companyos(home.path());
    start.env("PATH", &binaries).args(["daemon", "start"]);
    let start = start.output().expect("start daemon");
    assert!(
        start.status.success(),
        "start failed: {}",
        String::from_utf8_lossy(&start.stderr)
    );

    let mut launch = companyos(home.path());
    launch.env("PATH", &binaries).args([
        "harness",
        "launch",
        "claude-code",
        "--workspace",
        workspace.to_str().unwrap(),
        "--json",
    ]);
    let launch = launch.output().expect("launch Claude");
    assert!(
        launch.status.success(),
        "launch failed: {}",
        String::from_utf8_lossy(&launch.stderr)
    );
    let launch: Value = serde_json::from_slice(&launch.stdout).expect("launch JSON");
    let session_id = launch["session_id"]
        .as_str()
        .expect("session id")
        .to_owned();

    let events = wait_for_event(home.path(), &session_id, "claude-ready");
    assert!(events.contains("claude-ready"), "{events}");

    for action in ["pause", "resume", "attach", "stop"] {
        let output = companyos(home.path())
            .args(["harness", action, &session_id, "--json"])
            .output()
            .expect("control harness");
        assert!(
            output.status.success(),
            "{action} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    let stop = companyos(home.path())
        .args(["daemon", "stop"])
        .output()
        .expect("stop daemon");
    assert!(
        stop.status.success(),
        "stop failed: {}",
        String::from_utf8_lossy(&stop.stderr)
    );
}

#[cfg(unix)]
#[test]
fn companyos_open_launches_the_native_desktop_binary() {
    use std::{fs, os::unix::fs::PermissionsExt, thread, time::Duration};
    let home = tempfile::tempdir().expect("temporary Company OS home");
    let desktop = home.path().join("companyos-desktop");
    let marker = home.path().join("window-opened");
    fs::write(&desktop, "#!/bin/sh\ntouch \"$COMPANYOS_WINDOW_MARKER\"\n").expect("fake desktop");
    fs::set_permissions(&desktop, fs::Permissions::from_mode(0o755)).expect("desktop permissions");
    let output = companyos(home.path())
        .env("COMPANYOS_DESKTOP_BIN", &desktop)
        .env("COMPANYOS_WINDOW_MARKER", &marker)
        .arg("open")
        .output()
        .expect("open desktop");
    assert!(
        output.status.success(),
        "open failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    for _ in 0..20 {
        if marker.is_file() {
            return;
        }
        thread::sleep(Duration::from_millis(25));
    }
    panic!("native desktop process was not launched");
}

#[test]
fn enrollment_fails_closed_without_storing_the_token_and_reports_the_stable_device_id() {
    let home = tempfile::tempdir().expect("temporary Company OS home");
    let output = companyos(home.path())
        .args(["enroll", "--org", "acme", "--token", "one-time-token"])
        .output()
        .expect("run enrollment");
    assert!(
        !output.status.success(),
        "enrollment must fail closed without an exchange route"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("No token was stored"), "{stderr}");
    assert!(stderr.contains("device_id `"), "{stderr}");
    let identity = std::fs::read_to_string(home.path().join("data/device-identity.json"))
        .expect("device identity is retained for the administrator");
    assert!(
        !identity.contains("one-time-token"),
        "enrollment token leaked to disk"
    );
}

#[cfg(unix)]
#[test]
fn employee_can_launch_codex_and_read_its_event_stream() {
    use std::{fs, os::unix::fs::PermissionsExt, thread, time::Duration};
    let home = tempfile::tempdir().expect("temporary Company OS home");
    let workspace = home.path().join("workspace");
    let binaries = home.path().join("test-bin");
    fs::create_dir(&workspace).expect("workspace");
    fs::create_dir(&binaries).expect("test bin");
    let codex = binaries.join("codex");
    fs::write(&codex, "#!/bin/sh\necho codex-ready\n").expect("fake Codex");
    fs::set_permissions(&codex, fs::Permissions::from_mode(0o755)).expect("fake Codex permissions");

    let start = companyos(home.path())
        .env("PATH", &binaries)
        .args(["daemon", "start"])
        .output()
        .expect("start daemon");
    assert!(
        start.status.success(),
        "start failed: {}",
        String::from_utf8_lossy(&start.stderr)
    );
    let launch = companyos(home.path())
        .env("PATH", &binaries)
        .args([
            "harness",
            "launch",
            "codex",
            "--workspace",
            workspace.to_str().unwrap(),
            "--json",
        ])
        .output()
        .expect("launch Codex");
    assert!(
        launch.status.success(),
        "launch failed: {}",
        String::from_utf8_lossy(&launch.stderr)
    );
    let launched: Value = serde_json::from_slice(&launch.stdout).expect("launch JSON");
    let session_id = launched["session_id"].as_str().expect("session id");
    thread::sleep(Duration::from_millis(300));
    let events = companyos(home.path())
        .args(["harness", "events", session_id, "--json"])
        .output()
        .expect("read events");
    assert!(
        events.status.success(),
        "events failed: {}",
        String::from_utf8_lossy(&events.stderr)
    );
    assert!(String::from_utf8_lossy(&events.stdout).contains("codex-ready"));
    let stop = companyos(home.path())
        .args(["daemon", "stop"])
        .output()
        .expect("stop daemon");
    assert!(stop.status.success());
}

#[test]
fn harness_session_ids_cannot_escape_the_private_session_directory() {
    use std::fs;
    let home = tempfile::tempdir().expect("temporary Company OS home");
    let secret = home.path().join("secret");
    fs::create_dir(&secret).expect("secret fixture");
    fs::write(secret.join("session.json"), r#"{"session_id":"../../secret","adapter_id":"codex","workspace":"/tmp","pid":1,"status":"running","started_at":1}"#).expect("session fixture");
    fs::write(secret.join("events.jsonl"), r#"{"seq":1,"occurred_at_ms":1,"kind":"output","stream":"stdout","message":"must-not-escape"}"#).expect("event fixture");
    let start = companyos(home.path())
        .args(["daemon", "start"])
        .output()
        .expect("start daemon");
    assert!(start.status.success());
    let escaped = companyos(home.path())
        .args(["harness", "events", "../../secret", "--json"])
        .output()
        .expect("attempt traversal");
    assert!(
        !escaped.status.success(),
        "path traversal unexpectedly read: {}",
        String::from_utf8_lossy(&escaped.stdout)
    );
    assert!(!String::from_utf8_lossy(&escaped.stdout).contains("must-not-escape"));
    let _ = companyos(home.path()).args(["daemon", "stop"]).output();
}

#[cfg(unix)]
#[test]
fn harness_sessions_get_a_terminal_and_accept_operator_input() {
    use std::{fs, os::unix::fs::PermissionsExt};

    let home = tempfile::tempdir().expect("temporary Company OS home");
    let workspace = home.path().join("workspace");
    let binaries = home.path().join("test-bin");
    fs::create_dir(&workspace).expect("workspace");
    fs::create_dir(&binaries).expect("test bin");
    // Interactive harnesses refuse to start without a terminal; this fake one
    // reports what it was given, then waits for a line of operator input.
    let claude = binaries.join("claude");
    fs::write(
        &claude,
        "#!/bin/sh\nif [ -t 0 ]; then echo tty:yes; else echo tty:no; fi\nprintf 'prompt> '\nread line\necho \"got:$line\"\n",
    )
    .expect("fake Claude");
    fs::set_permissions(&claude, fs::Permissions::from_mode(0o755))
        .expect("fake Claude permissions");

    let mut start = companyos(home.path());
    start.env("PATH", &binaries).args(["daemon", "start"]);
    let start = start.output().expect("start daemon");
    assert!(
        start.status.success(),
        "start failed: {}",
        String::from_utf8_lossy(&start.stderr)
    );

    let mut launch = companyos(home.path());
    launch.env("PATH", &binaries).args([
        "harness",
        "launch",
        "claude-code",
        "--workspace",
        workspace.to_str().unwrap(),
        "--json",
    ]);
    let launch = launch.output().expect("launch Claude");
    assert!(
        launch.status.success(),
        "launch failed: {}",
        String::from_utf8_lossy(&launch.stderr)
    );
    let launch: Value = serde_json::from_slice(&launch.stdout).expect("launch JSON");
    assert_eq!(
        launch["transport"], "pty",
        "interactive adapters get a terminal"
    );
    let session_id = launch["session_id"]
        .as_str()
        .expect("session id")
        .to_owned();

    let before = wait_for_event(home.path(), &session_id, "prompt> ");
    assert!(
        before.contains("tty:yes"),
        "child must see a terminal: {before}"
    );
    assert!(
        before.contains("prompt> "),
        "a partial line without a newline must still be emitted: {before}"
    );

    let input = companyos(home.path())
        .args([
            "harness",
            "input",
            &session_id,
            "hello from the operator",
            "--json",
        ])
        .output()
        .expect("send input");
    assert!(
        input.status.success(),
        "input failed: {}",
        String::from_utf8_lossy(&input.stderr)
    );

    let after = wait_for_event(home.path(), &session_id, "exited:0");
    assert!(after.contains("got:hello from the operator"), "{after}");
    assert!(
        after.contains("exited:0"),
        "exit is recorded without a further command: {after}"
    );
    // The terminal echoes keystrokes as any terminal does; the daemon's own
    // record of the input carries only its size.
    let after: Value = serde_json::from_str(&after).expect("events JSON");
    let input_events: Vec<&Value> = after["events"]
        .as_array()
        .expect("events array")
        .iter()
        .filter(|event| event["kind"] == "input")
        .collect();
    assert_eq!(input_events.len(), 1, "{after}");
    assert_eq!(input_events[0]["message"], "24 bytes", "{after}");

    let stop = companyos(home.path())
        .args(["daemon", "stop"])
        .output()
        .expect("stop daemon");
    assert!(stop.status.success());
}
