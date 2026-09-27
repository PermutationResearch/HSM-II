//! Operator-only end-to-end probe for an installed VCS broker.
//!
//! `prepare` is run by root and creates a short-lived, scoped database fixture.
//! `execute` is run as the authorized peer and receives only that scoped
//! capability fixture. The peer never receives the broker database credential.

use anyhow::{anyhow, Context};
use hyper_stigmergy::company_os::vcs_backend::{RepositoryIdentity, WorkspaceIdentity};
use hyper_stigmergy::company_os::vcs_broker::{
    digest_registered_repository_source, verify_broker_publication_artifact, VcsBrokerClient,
    VcsBrokerRequest, VcsBrokerResponse,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::postgres::PgPoolOptions;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::fd::OwnedFd;
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use uuid::Uuid;

enum ProbeCommand {
    Prepare {
        source: PathBuf,
        backend: String,
    },
    Execute {
        socket: PathBuf,
        broker_uid: u32,
        broker_gid: u32,
        fixture: PathBuf,
    },
    Verify {
        result: PathBuf,
        published_root: PathBuf,
        expected_backend: String,
        expected_payload: String,
    },
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ProbeFixture {
    version: u16,
    backend: String,
    expected_workspace_slug: String,
    expected_repository_slot: String,
    request: serde_json::Value,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ProbeResult {
    request_id: Uuid,
    backend: String,
    workspace_slug: String,
    repository_slot: String,
    content_digest: String,
    vcs_commit_id: String,
    vcs_change_id: Option<String>,
}

fn checked_backend(value: String) -> anyhow::Result<String> {
    if matches!(value.as_str(), "git" | "jujutsu") {
        Ok(value)
    } else {
        Err(anyhow!("probe backend must be git or jujutsu"))
    }
}

/// Whether `slug` is a governed workspace slug (`workspace-<32 lowercase hex>`,
/// as produced by `WorkspaceIdentity::slug`). Mirrors the sibling check in
/// `company_os::vcs_broker::workspace_clone::is_governed_workspace_slug`: a
/// probe result read from disk is untrusted input, so its `workspace_slug`
/// must be constrained to this exact shape before it is ever joined onto a
/// root-owned path (`published_root.join(...)`) — otherwise a value such as
/// `..` could escape the vault directory.
fn is_governed_workspace_slug(slug: &str) -> bool {
    slug.strip_prefix("workspace-").is_some_and(|hex| {
        hex.len() == 32
            && hex
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    })
}

/// Whether `slot` is a governed repository slot (`repository-<64 lowercase
/// hex>`, as produced in `prepare_fixture`). Same rationale as
/// `is_governed_workspace_slug`: `repository_slot` from an untrusted probe
/// result is joined onto a root-owned path and must be constrained to this
/// exact shape first.
fn is_governed_repository_slot(slot: &str) -> bool {
    slot.strip_prefix("repository-").is_some_and(|hex| {
        hex.len() == 64
            && hex
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    })
}

fn parse_args() -> anyhow::Result<ProbeCommand> {
    if std::env::var("HSM_VCS_BROKER_PROBE_ACK").as_deref() != Ok("1") {
        return Err(anyhow!(
            "set HSM_VCS_BROKER_PROBE_ACK=1 to acknowledge installed-broker probing"
        ));
    }
    let arguments = std::env::args().skip(1).collect::<Vec<_>>();
    match arguments.as_slice() {
        [command, source, backend] if command == "prepare" => Ok(ProbeCommand::Prepare {
            source: PathBuf::from(source),
            backend: checked_backend(backend.clone())?,
        }),
        [command, socket, broker_uid, broker_gid, fixture] if command == "execute" => {
            Ok(ProbeCommand::Execute {
                socket: PathBuf::from(socket),
                broker_uid: broker_uid.parse().context("invalid broker UID")?,
                broker_gid: broker_gid.parse().context("invalid broker GID")?,
                fixture: PathBuf::from(fixture),
            })
        }
        [command, result, published_root, backend, expected_payload] if command == "verify" => {
            Ok(ProbeCommand::Verify {
                result: PathBuf::from(result),
                published_root: PathBuf::from(published_root),
                expected_backend: checked_backend(backend.clone())?,
                expected_payload: expected_payload.clone(),
            })
        }
        _ => Err(anyhow!(
            "usage: hsm_vcs_broker_probe prepare <source> <git|jujutsu> | execute <socket> <broker-uid> <broker-gid> <fixture> | verify <result> <published-root> <git|jujutsu> <expected-payload>"
        )),
    }
}

fn validate_source(path: &Path) -> anyhow::Result<(PathBuf, i64, i64)> {
    if !path.is_absolute() {
        return Err(anyhow!("probe source must be absolute"));
    }
    let metadata = std::fs::symlink_metadata(path).context("probe source is unavailable")?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err(anyhow!("probe source must be a non-symlink directory"));
    }
    let canonical = path
        .canonicalize()
        .context("probe source cannot be resolved")?;
    let device = i64::try_from(metadata.dev()).context("probe source device exceeds SQL range")?;
    let inode = i64::try_from(metadata.ino()).context("probe source inode exceeds SQL range")?;
    Ok((canonical, device, inode))
}

fn read_database_url() -> anyhow::Result<String> {
    let path = std::env::var("HSM_COMPANY_OS_DATABASE_URL_FILE")
        .map_err(|_| anyhow!("HSM_COMPANY_OS_DATABASE_URL_FILE is required for prepare"))?;
    let metadata =
        std::fs::symlink_metadata(&path).context("probe database URL file is unavailable")?;
    if !metadata.is_file() || metadata.file_type().is_symlink() || metadata.mode() & 0o7777 != 0o600
    {
        return Err(anyhow!(
            "probe database URL file must be a non-symlink mode-0600 file"
        ));
    }
    let value = std::fs::read_to_string(path)
        .context("probe database URL file cannot be read")?
        .trim()
        .to_string();
    if value.is_empty() {
        return Err(anyhow!("probe database URL is empty"));
    }
    Ok(value)
}

async fn prepare_fixture(source: PathBuf, backend: String) -> anyhow::Result<()> {
    if unsafe { libc::geteuid() } != 0 {
        return Err(anyhow!("probe fixture preparation must run as root"));
    }
    let (source, source_device, source_inode) = validate_source(&source)?;
    let database_url = read_database_url()?;
    let pool = PgPoolOptions::new()
        .max_connections(1)
        .connect(&database_url)
        .await
        .context("probe database connection failed")?;
    drop(database_url);

    let marker = Uuid::new_v4();
    // This probe runs against the runtime database by design, so the row it
    // mints must declare itself disposable; reads filter on lifecycle.
    let company_id = sqlx::query_scalar::<_, Uuid>(
        "INSERT INTO companies (slug, display_name, lifecycle) VALUES ($1, $1, 'fixture') RETURNING id",
    )
    .bind(format!("vcs-broker-probe-{marker}"))
    .fetch_one(&pool)
    .await?;
    let task_id = sqlx::query_scalar::<_, Uuid>(
        "INSERT INTO tasks (company_id, title, display_number) VALUES ($1,'VCS broker probe',1) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await?;
    let run_id = sqlx::query_scalar::<_, Uuid>(
        "INSERT INTO agent_runs (company_id, task_id) VALUES ($1,$2) RETURNING id",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await?;
    let repository_id = Uuid::new_v4();
    let repository = RepositoryIdentity::new(company_id, repository_id);
    let workspace = WorkspaceIdentity::new(repository, task_id, run_id, "installed-probe", 1)
        .map_err(|error| anyhow!(error))?;
    let mut capability_hasher = Sha256::new();
    capability_hasher.update(marker.as_bytes());
    capability_hasher.update(Uuid::new_v4().as_bytes());
    let capability_hash = format!("{:x}", capability_hasher.finalize());
    let mut admin = pool.begin().await?;
    sqlx::query("SET LOCAL ROLE hsm_admin")
        .execute(&mut *admin)
        .await?;
    let source_content_digest =
        digest_registered_repository_source(&source).map_err(|error| anyhow!(error))?;
    sqlx::query("SELECT company_vcs_repository_admin_register($1,$2,$3,$4,$5,$6,1,$7)")
        .bind(company_id)
        .bind(repository_id)
        .bind(source.to_string_lossy().as_ref())
        .bind(&backend)
        .bind(source_device)
        .bind(source_inode)
        .bind(source_content_digest)
        .execute(&mut *admin)
        .await?;
    sqlx::query(
        r#"SELECT company_vcs_workspace_admin_issue_capability(
           $1,$2,$3,1,$4,$5,'installed-probe',1,$6,$7,
           now() + interval '15 minutes')"#,
    )
    .bind(&capability_hash)
    .bind(company_id)
    .bind(repository_id)
    .bind(task_id)
    .bind(run_id)
    .bind(&backend)
    .bind(workspace.slug())
    .execute(&mut *admin)
    .await?;
    admin.commit().await?;

    let fixture = ProbeFixture {
        version: 1,
        backend: backend.clone(),
        expected_workspace_slug: workspace.slug().to_string(),
        expected_repository_slot: {
            let mut hasher = Sha256::new();
            hasher.update(company_id.as_bytes());
            hasher.update(repository_id.as_bytes());
            hasher.update(1_u64.to_be_bytes());
            hasher.update(match backend.as_str() {
                "git" => b"git".as_slice(),
                "jujutsu" => b"jujutsu".as_slice(),
                _ => unreachable!(),
            });
            format!("repository-{:x}", hasher.finalize())
        },
        request: serde_json::json!({
            "protocol_version": 2,
            "request_id": Uuid::new_v4(),
            "authorization": {
                "capability_hash": capability_hash,
                "company_id": company_id,
                "repository_id": repository_id,
                "repository_generation": 1,
                "task_id": task_id,
                "run_id": run_id,
                "agent_id": "installed-probe",
                "workspace_generation": 1,
                "backend": backend
            },
            "operation": { "kind": "provision_workspace" }
        }),
    };
    serde_json::to_writer(std::io::stdout().lock(), &fixture)?;
    println!();
    pool.close().await;
    Ok(())
}

fn read_fixture(path: &Path) -> anyhow::Result<ProbeFixture> {
    if path == Path::new("-") {
        let mut bytes = Vec::new();
        std::io::stdin()
            .take(64 * 1024 + 1)
            .read_to_end(&mut bytes)
            .context("probe fixture pipe cannot be read")?;
        if bytes.len() > 64 * 1024 {
            return Err(anyhow!("probe fixture pipe exceeds 64 KiB"));
        }
        return validate_fixture(
            serde_json::from_slice(&bytes).context("probe fixture pipe is invalid JSON")?,
        );
    }
    if !path.is_absolute() {
        return Err(anyhow!("probe fixture path must be absolute"));
    }
    let metadata = std::fs::symlink_metadata(path).context("probe fixture is unavailable")?;
    if !metadata.is_file()
        || metadata.file_type().is_symlink()
        || metadata.uid() != unsafe { libc::geteuid() }
        || !matches!(metadata.mode() & 0o7777, 0o400 | 0o600)
    {
        return Err(anyhow!(
            "probe fixture must be a peer-owned non-symlink mode-0400 or mode-0600 file"
        ));
    }
    let fixture: ProbeFixture =
        serde_json::from_slice(&std::fs::read(path).context("probe fixture cannot be read")?)?;
    validate_fixture(fixture)
}

fn validate_fixture(fixture: ProbeFixture) -> anyhow::Result<ProbeFixture> {
    if fixture.version != 1 {
        return Err(anyhow!("probe fixture version is unsupported"));
    }
    checked_backend(fixture.backend.clone())?;
    if fixture.expected_workspace_slug.is_empty() || fixture.expected_workspace_slug.len() > 256 {
        return Err(anyhow!("probe fixture workspace slug is invalid"));
    }
    if !fixture.expected_repository_slot.starts_with("repository-")
        || fixture.expected_repository_slot.len() != "repository-".len() + 64
    {
        return Err(anyhow!("probe fixture repository slot is invalid"));
    }
    Ok(fixture)
}

async fn execute_fixture(
    socket: PathBuf,
    broker_uid: u32,
    broker_gid: u32,
    fixture_path: PathBuf,
) -> anyhow::Result<()> {
    let fixture = read_fixture(&fixture_path)?;
    let request_id = fixture
        .request
        .get("request_id")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| anyhow!("probe fixture request ID is unavailable"))?
        .parse::<Uuid>()
        .context("probe fixture request ID is invalid")?;
    let request =
        VcsBrokerRequest::from_json(fixture.request.clone()).map_err(|error| anyhow!(error))?;
    if let Ok(ready_path) = std::env::var("HSM_VCS_BROKER_PROBE_READY_FILE") {
        std::fs::write(ready_path, b"ready\n").context("probe ready barrier failed")?;
    }
    if let Ok(start_path) = std::env::var("HSM_VCS_BROKER_PROBE_START_FILE") {
        let deadline = Instant::now() + Duration::from_secs(30);
        while !Path::new(&start_path).exists() {
            if Instant::now() >= deadline {
                return Err(anyhow!("probe start barrier timed out"));
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    let response = if let Ok(supervisor) = std::env::var("HSM_VCS_BROKER_SUPERVISOR_BINARY") {
        execute_via_supervisor(
            Path::new(&supervisor),
            &socket,
            broker_uid,
            broker_gid,
            &fixture.request,
        )?
    } else {
        let mut client = VcsBrokerClient::connect(&socket, broker_uid, broker_gid)
            .map_err(|error| anyhow!(error))?;
        client
            .send_request(&request)
            .map_err(|error| anyhow!(error))?;
        client
            .read_response_with_timeout(Duration::from_secs(180))
            .map_err(|error| anyhow!(error))?
    };
    if response.request_id() != request_id {
        return Err(anyhow!("installed VCS broker response identity mismatch"));
    }
    if let Some(error_class) = response.error_class() {
        return Err(anyhow!(
            "installed VCS broker returned error class `{error_class}`"
        ));
    }
    if response.workspace_slug() != Some(fixture.expected_workspace_slug.as_str()) {
        return Err(anyhow!(
            "installed workspace identity does not match the fixture"
        ));
    }
    let change_identity_matches = match fixture.backend.as_str() {
        "git" => response.vcs_change_id().is_none(),
        "jujutsu" => response
            .vcs_change_id()
            .is_some_and(|value| !value.is_empty()),
        _ => false,
    };
    if !change_identity_matches {
        return Err(anyhow!(
            "installed VCS identity does not match the requested backend"
        ));
    }
    println!(
        "{}",
        serde_json::json!({
            "request_id": response.request_id(),
            "backend": fixture.backend,
            "workspace_slug": response.workspace_slug(),
            "repository_slot": fixture.expected_repository_slot,
            "content_digest": response.content_digest(),
            "vcs_commit_id": response.vcs_commit_id(),
            "vcs_change_id": response.vcs_change_id(),
        })
    );
    Ok(())
}

fn execute_via_supervisor(
    supervisor: &Path,
    socket: &Path,
    broker_uid: u32,
    broker_gid: u32,
    request: &serde_json::Value,
) -> anyhow::Result<VcsBrokerResponse> {
    if !supervisor.is_absolute() {
        return Err(anyhow!("installed supervisor path must be absolute"));
    }
    let metadata = std::fs::symlink_metadata(supervisor)
        .context("installed supervisor binary is unavailable")?;
    if !metadata.is_file()
        || metadata.file_type().is_symlink()
        || metadata.uid() != 0
        || metadata.mode() & 0o7777 != 0o755
    {
        return Err(anyhow!(
            "installed supervisor must be a root-owned non-symlink mode-0755 file"
        ));
    }
    let (mut response_reader, response_writer) =
        UnixStream::pair().context("supervisor response channel creation failed")?;
    let response_writer: OwnedFd = response_writer.into();
    let mut child = Command::new(supervisor)
        .arg(socket)
        .arg(broker_uid.to_string())
        .arg(broker_gid.to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::from(response_writer))
        .stderr(Stdio::inherit())
        .spawn()
        .context("installed supervisor process could not start")?;
    let mut child_stdin = child
        .stdin
        .take()
        .ok_or_else(|| anyhow!("installed supervisor stdin is unavailable"))?;
    serde_json::to_writer(&mut child_stdin, request)
        .context("installed supervisor request serialization failed")?;
    child_stdin
        .flush()
        .context("installed supervisor request flush failed")?;
    drop(child_stdin);

    response_reader
        .set_read_timeout(Some(Duration::from_secs(180)))
        .context("installed supervisor response deadline failed")?;
    let mut frame = Vec::new();
    let read_result = BufReader::new(&mut response_reader)
        .take(16 * 1024 + 1)
        .read_until(b'\n', &mut frame);
    if let Err(read_error) = read_result {
        // The read failed or timed out: the supervisor may still be running
        // (e.g. hung mid-handoff). Kill and reap it here so it is not left
        // as an unmanaged/zombie process before we return the error.
        let _ = child.kill();
        let _ = child.wait();
        return Err(
            anyhow::Error::new(read_error).context("installed supervisor response read failed")
        );
    }
    let status = child
        .wait()
        .context("installed supervisor process wait failed")?;
    if !status.success() {
        return Err(anyhow!(
            "installed supervisor exited without a successful handoff"
        ));
    }
    if frame.len() > 16 * 1024 || frame.last() != Some(&b'\n') {
        return Err(anyhow!("installed supervisor response frame is invalid"));
    }
    frame.pop();
    let value =
        serde_json::from_slice(&frame).context("installed supervisor response is invalid JSON")?;
    VcsBrokerResponse::from_json(value).map_err(|error| anyhow!(error))
}

async fn verify_result(
    result_path: PathBuf,
    published_root: PathBuf,
    expected_backend: String,
    expected_payload: String,
) -> anyhow::Result<()> {
    if unsafe { libc::geteuid() } != 0 {
        return Err(anyhow!("probe result verification must run as root"));
    }
    let result_metadata =
        std::fs::symlink_metadata(&result_path).context("probe result is unavailable")?;
    if !result_metadata.is_file() || result_metadata.file_type().is_symlink() {
        return Err(anyhow!("probe result must be a non-symlink file"));
    }
    let result: ProbeResult = serde_json::from_slice(
        &std::fs::read(&result_path).context("probe result cannot be read")?,
    )?;
    // Validate the shape of both identifiers before either is ever joined
    // onto a root-owned path below: a probe result is untrusted input, and
    // `repository_slot` in particular is never cross-checked against the
    // completed ledger row (the ledger query does not return it), so this
    // format check is the only thing standing between it and a path-traversal
    // read as root.
    if !is_governed_workspace_slug(&result.workspace_slug) {
        return Err(anyhow!("probe result workspace slug is invalid"));
    }
    if !is_governed_repository_slot(&result.repository_slot) {
        return Err(anyhow!("probe result repository slot is invalid"));
    }
    if result.backend != expected_backend {
        return Err(anyhow!("probe result backend does not match"));
    }
    let database_url = read_database_url()?;
    let pool = PgPoolOptions::new()
        .max_connections(1)
        .connect(&database_url)
        .await
        .context("probe verification database connection failed")?;
    drop(database_url);
    let mut admin = pool.begin().await?;
    sqlx::query("SET LOCAL ROLE hsm_admin")
        .execute(&mut *admin)
        .await?;
    let ledger = sqlx::query_as::<
        _,
        (
            String,
            String,
            String,
            String,
            Option<String>,
            String,
            Uuid,
            Uuid,
            i64,
            i64,
            i64,
        ),
    >(
        r#"SELECT state, backend, content_digest, vcs_commit_id, vcs_change_id, workspace_slug,
                  company_id, repository_id, repository_generation,
                  successor_device, successor_inode
             FROM company_vcs_broker_admin_completed_proof($1)"#,
    )
    .bind(result.request_id)
    .fetch_one(&mut *admin)
    .await
    .context("probe publication ledger row is unavailable")?;
    admin.commit().await?;
    pool.close().await;
    if ledger.0 != "completed"
        || ledger.1 != result.backend
        || ledger.2 != result.content_digest
        || ledger.3 != result.vcs_commit_id
        || ledger.4 != result.vcs_change_id
        || ledger.5 != result.workspace_slug
    {
        return Err(anyhow!(
            "probe result does not match the completed immutable ledger"
        ));
    }
    let mut repository_hasher = Sha256::new();
    repository_hasher.update(ledger.6.as_bytes());
    repository_hasher.update(ledger.7.as_bytes());
    repository_hasher.update(ledger.8.to_be_bytes());
    repository_hasher.update(result.backend.as_bytes());
    let ledger_repository_slot = format!("repository-{:x}", repository_hasher.finalize());
    if ledger_repository_slot != result.repository_slot {
        return Err(anyhow!(
            "probe repository slot does not match the completed immutable ledger"
        ));
    }
    // Bind the workspace path to the completed ledger before reading any
    // root-owned publication data. The shape check above prevents traversal;
    // this equality check prevents a valid but unrelated workspace slug from
    // being used for a pre-ledger payload read.
    let publication = published_root.join(&result.workspace_slug);
    let publication_metadata =
        std::fs::symlink_metadata(&publication).context("probe publication is unavailable")?;
    if !publication_metadata.is_dir() || publication_metadata.file_type().is_symlink() {
        return Err(anyhow!("probe publication must be a non-symlink directory"));
    }
    let repository = published_root
        .parent()
        .ok_or_else(|| anyhow!("probe vault root is unavailable"))?
        .join("repositories")
        .join(&ledger_repository_slot);
    let repository_metadata =
        std::fs::symlink_metadata(&repository).context("probe repository slot is unavailable")?;
    if !repository_metadata.is_dir() || repository_metadata.file_type().is_symlink() {
        return Err(anyhow!(
            "probe repository slot must be a non-symlink directory"
        ));
    }
    let payload = std::fs::read_to_string(publication.join("payload.txt"))
        .context("probe publication payload is unavailable")?;
    if payload.trim_end() != expected_payload {
        return Err(anyhow!("probe publication payload does not match"));
    }
    let successor_device =
        u64::try_from(ledger.9).context("probe ledger successor device is invalid")?;
    let successor_inode =
        u64::try_from(ledger.10).context("probe ledger successor inode is invalid")?;
    verify_broker_publication_artifact(
        &publication,
        successor_device,
        successor_inode,
        &result.content_digest,
    )
    .map_err(|error| anyhow!(error))?;
    Ok(())
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    match parse_args()? {
        ProbeCommand::Prepare { source, backend } => prepare_fixture(source, backend).await,
        ProbeCommand::Execute {
            socket,
            broker_uid,
            broker_gid,
            fixture,
        } => execute_fixture(socket, broker_uid, broker_gid, fixture).await,
        ProbeCommand::Verify {
            result,
            published_root,
            expected_backend,
            expected_payload,
        } => verify_result(result, published_root, expected_backend, expected_payload).await,
    }
}
