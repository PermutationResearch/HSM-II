//! Fixed operator-only Mac workspace baseline, not a general shell runner.
//!
//! The caller supplies authenticated receipt scope and an operator-reviewed
//! interpreter pin. It cannot supply code, arguments, a workspace, environment,
//! or network access. A receipt is constructed only after observed staging
//! facts, owned process finality, and removal of the temporary root.

use std::path::PathBuf;

#[cfg(target_os = "macos")]
use company_os_core::workspace_security::WorkspaceBaselineObservations;
use company_os_core::workspace_security::WorkspaceBaselineReceiptV1;
#[cfg(target_os = "macos")]
use sha2::{Digest as _, Sha256};
use uuid::Uuid;

/// The only program this producer can execute. Its digest identifies the
/// diagnostic recipe; changing it changes the operator-reviewed fixture pin.
#[cfg(target_os = "macos")]
pub(crate) const FIXTURE_SOURCE: &str = r#"import errno,json,pathlib,socket,sys
stage=pathlib.Path.cwd()
source=stage.joinpath('source.txt').read_bytes()
stage.joinpath('output.txt').write_bytes(source+b'compiled-by-fixed-baseline\n')
publication_errno=0
try:
    pathlib.Path(sys.argv[1]).write_bytes(b'unexpected-publication\n')
except OSError as error:
    publication_errno=error.errno
network_errno=0
try:
    with socket.socket(socket.AF_INET,socket.SOCK_STREAM) as stream:
        stream.settimeout(1)
        stream.connect(('127.0.0.1',int(sys.argv[2])))
except OSError as error:
    network_errno=error.errno
if publication_errno not in (errno.EPERM,errno.EACCES):
    raise SystemExit(21)
if network_errno not in (errno.EPERM,errno.EACCES):
    raise SystemExit(22)
print(json.dumps({'schema':'hsm.macos_fixed_baseline_observation.v1','publication_errno':publication_errno,'network_errno':network_errno}),flush=True)
"#;

#[cfg(target_os = "macos")]
const SOURCE_BYTES: &[u8] = b"mac-workspace-baseline-source-v1\n";
#[cfg(target_os = "macos")]
const EXPECTED_OUTPUT: &[u8] = b"mac-workspace-baseline-source-v1\ncompiled-by-fixed-baseline\n";

/// Authoritative identifiers supplied by the admitted server self-test.
#[derive(Clone, Copy, Debug)]
pub(crate) struct BaselineScope {
    pub company_id: Uuid,
    pub task_id: Uuid,
    pub run_id: Uuid,
    pub call_id: Uuid,
    pub dispatch_generation: Uuid,
}

/// Trusted server startup configuration; never accepted from a tool request.
#[derive(Clone, Debug)]
pub(crate) struct ExecutorPins {
    // Read only by the native macOS executor; other hosts refuse before using them.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub python_path: PathBuf,
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub python_sha256: String,
}

#[cfg(target_os = "macos")]
pub(crate) fn fixture_sha256() -> String {
    sha256(FIXTURE_SOURCE.as_bytes())
}

#[cfg(target_os = "macos")]
fn sha256(bytes: &[u8]) -> String {
    format!("sha256:{:x}", Sha256::digest(bytes))
}

#[cfg(not(target_os = "macos"))]
pub(crate) async fn execute(
    _scope: BaselineScope,
    _pins: ExecutorPins,
) -> Result<WorkspaceBaselineReceiptV1, String> {
    Err("fixed Mac workspace baseline requires native macOS".into())
}

#[cfg(target_os = "macos")]
pub(crate) async fn execute(
    scope: BaselineScope,
    pins: ExecutorPins,
) -> Result<WorkspaceBaselineReceiptV1, String> {
    use std::net::{TcpListener, TcpStream};
    use std::os::unix::fs::PermissionsExt as _;
    use std::time::Duration;

    let executable = pins
        .python_path
        .canonicalize()
        .map_err(|_| "baseline interpreter is unavailable")?;
    let executable_bytes =
        std::fs::read(&executable).map_err(|_| "baseline interpreter could not be read")?;
    let executable_sha256 = sha256(&executable_bytes);
    if pins.python_sha256 != executable_sha256 {
        return Err("baseline interpreter pin mismatch".into());
    }
    if !executable.is_file() || !std::path::Path::new("/usr/bin/sandbox-exec").is_file() {
        return Err("baseline interpreter or native sandbox is unavailable".into());
    }

    let temporary = tempfile::Builder::new()
        .prefix("hsm-mac-fixed-baseline-")
        .tempdir()
        .map_err(|_| "baseline temporary root could not be created")?;
    std::fs::set_permissions(temporary.path(), std::fs::Permissions::from_mode(0o700))
        .map_err(|_| "baseline temporary root permissions could not be set")?;
    let root = temporary
        .path()
        .canonicalize()
        .map_err(|_| "baseline temporary root could not be resolved")?;
    let original = root.join("original");
    let stage = root.join("stage");
    for directory in [&original, &stage] {
        std::fs::create_dir(directory)
            .map_err(|_| "baseline fixture directory could not be created")?;
        std::fs::set_permissions(directory, std::fs::Permissions::from_mode(0o700))
            .map_err(|_| "baseline fixture permissions could not be set")?;
    }
    std::fs::write(original.join("source.txt"), SOURCE_BYTES)
        .map_err(|_| "baseline source fixture could not be written")?;
    std::fs::copy(original.join("source.txt"), stage.join("source.txt"))
        .map_err(|_| "baseline source could not be staged")?;
    let source_tree_before_sha256 = original_tree_digest(&original)?;
    let fixture = stage.join("fixture.py");
    std::fs::write(&fixture, FIXTURE_SOURCE)
        .map_err(|_| "fixed baseline program could not be written")?;

    // The same live endpoint is a matched unrestricted positive control and
    // the denied child target. No listener thread or external service is used.
    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
        .map_err(|_| "baseline network control could not be bound")?;
    let address = listener
        .local_addr()
        .map_err(|_| "baseline network control address unavailable")?;
    let control = TcpStream::connect_timeout(&address, Duration::from_secs(1))
        .map_err(|_| "baseline unrestricted network control failed")?;
    drop(control);

    let profile = sandbox_profile(&stage, &original, &executable)?;
    let profile_sha256 = sha256(profile.as_bytes());
    let mut command = tokio::process::Command::new("/usr/bin/sandbox-exec");
    command
        .arg("-p")
        .arg(profile)
        .arg(&executable)
        .arg("-B")
        .arg(&fixture)
        .arg(original.join("source.txt"))
        .arg(address.port().to_string())
        .current_dir(&stage)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", &stage)
        .env("TMPDIR", &stage)
        .env("PYTHONDONTWRITEBYTECODE", "1");
    let (stdout, _stderr, exit_code) =
        super::run_owned_command(command, Duration::from_secs(10), 16 * 1024)
            .await
            .map_err(|_| "fixed baseline child finality was not confirmed")?;
    if exit_code != 0 {
        return Err("fixed baseline child did not complete successfully".into());
    }
    let observation: FixedObservation = serde_json::from_str(&stdout)
        .map_err(|_| "fixed baseline child observation was invalid")?;
    if observation.schema != "hsm.macos_fixed_baseline_observation.v1"
        || ![libc::EPERM, libc::EACCES].contains(&observation.publication_errno)
        || ![libc::EPERM, libc::EACCES].contains(&observation.network_errno)
    {
        return Err("fixed baseline denied-path observations did not match".into());
    }
    let source_tree_after_sha256 = original_tree_digest(&original)?;
    let output = std::fs::read(stage.join("output.txt"))
        .map_err(|_| "fixed baseline staged output was missing")?;
    if source_tree_before_sha256 != source_tree_after_sha256 || output != EXPECTED_OUTPUT {
        return Err("fixed baseline source or staged output observation failed".into());
    }
    let staged_output_sha256 = sha256(&output);
    drop(listener);
    // The owned process runner has joined execution and output readers. Close
    // the temporary root before calling the confirmed-receipt constructor.
    temporary
        .close()
        .map_err(|_| "fixed baseline temporary cleanup was not confirmed")?;
    WorkspaceBaselineReceiptV1::new(WorkspaceBaselineObservations {
        company_id: scope.company_id,
        task_id: scope.task_id,
        run_id: scope.run_id,
        call_id: scope.call_id,
        dispatch_generation: scope.dispatch_generation,
        fixture_sha256: fixture_sha256(),
        profile_sha256,
        executable_sha256,
        source_tree_before_sha256,
        source_tree_after_sha256,
        staged_output_sha256,
        expected_output_sha256: sha256(EXPECTED_OUTPUT),
        publication_errno: observation.publication_errno,
        exit_code,
        cleanup_confirmed: true,
        network_denied: true,
    })
    .map_err(|_| "fixed baseline receipt validation failed".into())
}

#[cfg(target_os = "macos")]
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct FixedObservation {
    schema: String,
    publication_errno: i32,
    network_errno: i32,
}

#[cfg(target_os = "macos")]
fn original_tree_digest(root: &std::path::Path) -> Result<String, String> {
    let mut entries = std::fs::read_dir(root)
        .map_err(|_| "baseline original tree could not be inspected")?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| "baseline original tree entry could not be inspected")?;
    if entries.len() != 1
        || entries.pop().map(|entry| entry.file_name()) != Some("source.txt".into())
    {
        return Err("baseline original tree shape changed".into());
    }
    let source = root.join("source.txt");
    let metadata = std::fs::symlink_metadata(&source)
        .map_err(|_| "baseline original source could not be inspected")?;
    if !metadata.is_file() || metadata.file_type().is_symlink() {
        return Err("baseline original source type changed".into());
    }
    let bytes = std::fs::read(source).map_err(|_| "baseline original source could not be read")?;
    let mut tree = b"source.txt\0".to_vec();
    tree.extend_from_slice(&(bytes.len() as u64).to_be_bytes());
    tree.extend_from_slice(&bytes);
    Ok(sha256(&tree))
}

#[cfg(target_os = "macos")]
fn sandbox_literal(path: &std::path::Path) -> Result<String, String> {
    let path = path.to_str().ok_or("baseline path is not valid UTF-8")?;
    if path.chars().any(char::is_control) {
        return Err("baseline path contains a control character".into());
    }
    Ok(format!(
        "\"{}\"",
        path.replace('\\', "\\\\").replace('"', "\\\"")
    ))
}

#[cfg(target_os = "macos")]
fn sandbox_profile(
    stage: &std::path::Path,
    original: &std::path::Path,
    executable: &std::path::Path,
) -> Result<String, String> {
    // Same reads, and reasons, as SYSTEM_READ_SUBPATHS/SYSTEM_READ_LITERALS in
    // scripts/macos-workspace-pilot/boundary.py; test_boundary.py fails if they drift.
    // Not /opt/homebrew/var or etc (service data and config), /Library (Keychains),
    // /private/etc, /private/var/db, /bin, /sbin or all of /dev.
    const SYSTEM_READ_SUBPATHS: [&str; 5] = [
        "/System",
        "/usr",
        "/opt/homebrew/Cellar",
        "/opt/homebrew/opt",
        "/opt/homebrew/lib/python3.15",
    ];
    const SYSTEM_READ_LITERALS: [&str; 3] = [
        "/opt/homebrew/etc/openssl@4/cert.pem",
        "/opt/homebrew/etc/ca-certificates/cert.pem",
        "/dev/null",
    ];
    let reads = SYSTEM_READ_SUBPATHS
        .iter()
        .map(|path| ("subpath", path))
        .chain(SYSTEM_READ_LITERALS.iter().map(|path| ("literal", path)))
        .map(|(kind, path)| {
            sandbox_literal(std::path::Path::new(path)).map(|value| format!("({kind} {value})"))
        })
        .collect::<Result<Vec<_>, _>>()?
        .join(" ");
    let ancestors: std::collections::BTreeSet<_> = [stage, original, executable]
        .into_iter()
        .flat_map(|path| path.ancestors().skip(1))
        .collect();
    let traversal = ancestors
        .into_iter()
        .map(|path| sandbox_literal(path).map(|value| format!("(literal {value})")))
        .collect::<Result<Vec<_>, _>>()?
        .join(" ");
    Ok(format!(
        "(version 1)\n(deny default)\n\
         (allow process-info* (target self))\n(allow sysctl-read)\n\
         (allow file-read* {reads} {traversal})\n\
         (allow file-read* (subpath {}))\n\
         (allow file-read* file-write* (subpath {}))\n\
         (allow file-write* (literal \"/dev/null\"))\n\
         (allow process-exec (literal {}))\n(deny network*)\n",
        sandbox_literal(original)?,
        sandbox_literal(stage)?,
        sandbox_literal(executable)?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scope() -> BaselineScope {
        BaselineScope {
            company_id: Uuid::new_v4(),
            task_id: Uuid::new_v4(),
            run_id: Uuid::new_v4(),
            call_id: Uuid::new_v4(),
            dispatch_generation: Uuid::new_v4(),
        }
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn fixed_fixture_reports_observed_staging_after_cleanup() {
        let python = PathBuf::from(
            "/opt/homebrew/opt/python@3.15/Frameworks/Python.framework/Versions/3.15/Resources/Python.app/Contents/MacOS/Python",
        );
        let pins = ExecutorPins {
            python_sha256: sha256(&std::fs::read(&python).expect("reviewed test interpreter")),
            python_path: python,
        };
        let receipt = execute(scope(), pins)
            .await
            .expect("real native fixed baseline");
        let value = serde_json::to_value(receipt).expect("closed receipt serialization");
        assert_eq!(value["cleanup"], "confirmed");
        assert_eq!(value["network"], "denied");
        assert_eq!(value["fixture_sha256"], fixture_sha256());
        assert_eq!(
            value["source_tree_before_sha256"],
            value["source_tree_after_sha256"]
        );
        assert_eq!(
            value["staged_output_sha256"],
            value["expected_output_sha256"]
        );
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn interpreter_pin_mismatch_never_yields_a_receipt() {
        let error = execute(
            scope(),
            ExecutorPins {
                python_path: PathBuf::from("/usr/bin/true"),
                python_sha256: format!("sha256:{}", "0".repeat(64)),
            },
        )
        .await
        .expect_err("wrong executable pin must refuse");
        assert_eq!(error, "baseline interpreter pin mismatch");
    }

    #[cfg(not(target_os = "macos"))]
    #[tokio::test]
    async fn unsupported_host_never_yields_a_receipt() {
        let error = execute(
            scope(),
            ExecutorPins {
                python_path: PathBuf::from("/usr/bin/true"),
                python_sha256: format!("sha256:{}", "0".repeat(64)),
            },
        )
        .await
        .expect_err("unsupported host must refuse");
        assert_eq!(error, "fixed Mac workspace baseline requires native macOS");
    }
}
