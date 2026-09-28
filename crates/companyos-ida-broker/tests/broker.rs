#![cfg(unix)]

use companyos_ida_broker::{request, run, BrokerConfig, HostControl, Launcher};
use serde_json::{json, Value};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

#[derive(Default)]
struct FakeLauncher {
    launches: AtomicUsize,
    stops: Arc<AtomicUsize>,
    info_error: Arc<AtomicBool>,
}

struct FakeHost {
    path: PathBuf,
    stops: Arc<AtomicUsize>,
    stopped: bool,
    info_error: Arc<AtomicBool>,
}

impl HostControl for FakeHost {
    fn info(&mut self) -> Result<Value, String> {
        if self.info_error.load(Ordering::SeqCst) {
            return Err("bridge_unavailable".into());
        }
        Ok(json!({"database_path":self.path}))
    }
    fn alive(&mut self) -> bool {
        !self.stopped
    }
    fn stop(&mut self) {
        if !self.stopped {
            self.stopped = true;
            self.stops.fetch_add(1, Ordering::SeqCst);
        }
    }
}

impl Launcher for FakeLauncher {
    fn launch(
        &self,
        database: &Path,
        _runtime_dir: &Path,
        _timeout: Duration,
    ) -> Result<Box<dyn HostControl>, String> {
        self.launches.fetch_add(1, Ordering::SeqCst);
        Ok(Box::new(FakeHost {
            path: database.to_path_buf(),
            stops: self.stops.clone(),
            stopped: false,
            info_error: self.info_error.clone(),
        }))
    }
}

fn start(
    root: &Path,
    socket: &Path,
    ttl: Duration,
    launcher: Arc<FakeLauncher>,
) -> thread::JoinHandle<Result<(), String>> {
    fs::set_permissions(socket.parent().unwrap(), fs::Permissions::from_mode(0o700)).unwrap();
    let config = BrokerConfig {
        socket_path: socket.to_path_buf(),
        allowed_root: root.to_path_buf(),
        lease_ttl: ttl,
        open_timeout: Duration::from_secs(1),
    };
    let worker = thread::spawn(move || run(config, launcher));
    let deadline = Instant::now() + Duration::from_secs(2);
    while !socket.exists() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(10));
    }
    if !socket.exists() {
        panic!("broker socket did not become ready: {:?}", worker.join());
    }
    worker
}

fn cli(socket: &Path, command: &str, extra: &[&str]) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_companyos-ida-broker"))
        .arg(command)
        .arg("--socket")
        .arg(socket)
        .args(extra)
        .output()
        .expect("run client");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).expect("client JSON")
}

#[test]
fn two_client_processes_share_one_host_and_release_only_their_own_leases() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("databases");
    fs::create_dir(&root).unwrap();
    let db = root.join("sample.i64");
    fs::write(&db, b"fixture").unwrap();
    let socket = temp.path().join("broker.sock");
    let launcher = Arc::new(FakeLauncher::default());
    let worker = start(&root, &socket, Duration::from_secs(5), launcher.clone());

    let path = db.to_str().unwrap();
    let first = cli(&socket, "open", &["--path", path]);
    let second = cli(&socket, "open", &["--path", path]);
    assert_eq!(first["host_id"], second["host_id"]);
    assert_eq!(first["reused"], false);
    assert_eq!(second["reused"], true);
    assert_ne!(first["lease_id"], second["lease_id"]);
    assert_eq!(launcher.launches.load(Ordering::SeqCst), 1);

    let host = first["host_id"].as_str().unwrap();
    let one = first["lease_id"].as_str().unwrap();
    let two = second["lease_id"].as_str().unwrap();
    assert_eq!(
        cli(&socket, "info", &["--host", host, "--lease", two])["info"]["database_path"],
        db.canonicalize().unwrap().to_str().unwrap()
    );
    assert_eq!(
        cli(&socket, "release", &["--host", host, "--lease", one])["remaining_leases"],
        1
    );
    assert_eq!(launcher.stops.load(Ordering::SeqCst), 0);
    assert_eq!(
        cli(&socket, "release", &["--host", host, "--lease", two])["remaining_leases"],
        0
    );
    assert_eq!(launcher.stops.load(Ordering::SeqCst), 1);
    assert!(cli(&socket, "list", &[])["hosts"]
        .as_array()
        .unwrap()
        .is_empty());
    cli(&socket, "shutdown", &[]);
    worker.join().unwrap().unwrap();
}

#[test]
fn path_policy_rejects_symlinks_escape_and_non_idb_files_without_starting_a_host() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("databases");
    fs::create_dir(&root).unwrap();
    let outside = temp.path().join("outside.i64");
    let wrong_ext = root.join("source.bin");
    let link = root.join("linked.i64");
    fs::write(&outside, b"fixture").unwrap();
    fs::write(&wrong_ext, b"fixture").unwrap();
    std::os::unix::fs::symlink(&outside, &link).unwrap();
    let socket = temp.path().join("broker.sock");
    let launcher = Arc::new(FakeLauncher::default());
    let worker = start(&root, &socket, Duration::from_secs(5), launcher.clone());

    assert!(request(&socket, "host.open", json!({"path":outside}))
        .unwrap_err()
        .contains("outside allowed root"));
    assert!(request(&socket, "host.open", json!({"path":link}))
        .unwrap_err()
        .contains("non-symlink"));
    assert!(request(&socket, "host.open", json!({"path":wrong_ext}))
        .unwrap_err()
        .contains(".idb or .i64"));
    assert_eq!(launcher.launches.load(Ordering::SeqCst), 0);
    request(&socket, "broker.shutdown", json!({})).unwrap();
    worker.join().unwrap().unwrap();
}

#[test]
fn expired_lease_reaps_the_host_and_refuses_stale_calls() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("databases");
    fs::create_dir(&root).unwrap();
    let db = root.join("sample.idb");
    fs::write(&db, b"fixture").unwrap();
    let socket = temp.path().join("broker.sock");
    let launcher = Arc::new(FakeLauncher::default());
    let worker = start(&root, &socket, Duration::from_millis(100), launcher.clone());

    let opened = request(&socket, "host.open", json!({"path":db})).unwrap();
    thread::sleep(Duration::from_millis(180));
    let listed = request(&socket, "host.list", json!({})).unwrap();
    assert!(listed["hosts"].as_array().unwrap().is_empty());
    assert_eq!(launcher.stops.load(Ordering::SeqCst), 1);
    assert!(request(
        &socket,
        "host.info",
        json!({"host_id":opened["host_id"],"lease_id":opened["lease_id"]})
    )
    .is_err());
    request(&socket, "broker.shutdown", json!({})).unwrap();
    worker.join().unwrap().unwrap();
}

#[test]
fn renew_requires_a_responsive_host() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("databases");
    fs::create_dir(&root).unwrap();
    let db = root.join("sample.i64");
    fs::write(&db, b"fixture").unwrap();
    let socket = temp.path().join("broker.sock");
    let launcher = Arc::new(FakeLauncher::default());
    let worker = start(&root, &socket, Duration::from_secs(5), launcher.clone());

    let opened = request(&socket, "host.open", json!({"path":db})).unwrap();
    launcher.info_error.store(true, Ordering::SeqCst);
    assert!(request(
        &socket,
        "host.renew",
        json!({"host_id":opened["host_id"],"lease_id":opened["lease_id"]})
    )
    .unwrap_err()
    .contains("bridge_unavailable"));
    launcher.info_error.store(false, Ordering::SeqCst);
    request(&socket, "broker.shutdown", json!({})).unwrap();
    worker.join().unwrap().unwrap();
    assert_eq!(launcher.stops.load(Ordering::SeqCst), 1);
}
