//! Fixed trusted controller protocol. No caller chooses code, paths or environment.

use company_os_core::workspace_security::{Digest, ObjectId};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest as _, Sha256};
use std::{
    io::Read,
    path::{Path, PathBuf},
    time::Duration,
};

use crate::harness::macos_workspace_baseline::BaselineScope;

#[derive(Clone)]
pub(crate) struct DriverPins {
    pub python_path: PathBuf,
    pub python_sha256: String,
    pub controller_path: PathBuf,
    pub controller_sha256: String,
    pub coordinator_path: PathBuf,
    pub coordinator_sha256: String,
    pub host_config_path: PathBuf,
}

impl DriverPins {
    pub(crate) fn from_environment() -> Option<Self> {
        Some(Self {
            python_path: std::env::var_os("HSM_MACOS_RUNTIME_PYTHON_PATH")?.into(),
            python_sha256: std::env::var("HSM_MACOS_RUNTIME_PYTHON_SHA256").ok()?,
            controller_path: std::env::var_os("HSM_MACOS_RUNTIME_CONTROLLER_PATH")?.into(),
            controller_sha256: std::env::var("HSM_MACOS_RUNTIME_CONTROLLER_SHA256").ok()?,
            coordinator_path: std::env::var_os("HSM_MACOS_RUNTIME_COORDINATOR_PATH")?.into(),
            coordinator_sha256: std::env::var("HSM_MACOS_RUNTIME_COORDINATOR_SHA256").ok()?,
            host_config_path: std::env::var_os("HSM_MACOS_RUNTIME_HOST_CONFIG_PATH")?.into(),
        })
    }

    pub(crate) fn bound_company(&self) -> Result<uuid::Uuid, &'static str> {
        // Resolve only the safe enrollment scope before admission. Artifact
        // failures belong to the admitted diagnostic's tool/terminal receipts.
        self.validate_host_config()?;
        let bytes = std::fs::read(&self.host_config_path)
            .map_err(|_| "macos_runtime_host_configuration_invalid")?;
        let value: Value = serde_json::from_slice(&bytes)
            .map_err(|_| "macos_runtime_host_configuration_invalid")?;
        let id: ObjectId =
            serde_json::from_value(value.get("company_id").cloned().unwrap_or(Value::Null))
                .map_err(|_| "macos_runtime_host_configuration_invalid")?;
        Ok(id.as_uuid())
    }

    pub(crate) fn validate(&self) -> Result<(), &'static str> {
        for (path, expected) in [
            (&self.python_path, &self.python_sha256),
            (&self.controller_path, &self.controller_sha256),
            (&self.coordinator_path, &self.coordinator_sha256),
        ] {
            if !path.is_absolute() || file_digest(path)? != *expected {
                return Err("macos_runtime_integration_pin_mismatch");
            }
        }
        self.validate_host_config()
    }

    fn validate_host_config(&self) -> Result<(), &'static str> {
        let path = &self.host_config_path;
        let metadata = path
            .symlink_metadata()
            .map_err(|_| "macos_runtime_host_configuration_invalid")?;
        if !path.is_absolute() || !metadata.is_file() || metadata.len() > 256 * 1024 {
            return Err("macos_runtime_host_configuration_invalid");
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            // SAFETY: geteuid has no preconditions or borrowed state.
            if metadata.mode() & 0o777 != 0o600 || metadata.uid() != unsafe { libc::geteuid() } {
                return Err("macos_runtime_host_configuration_invalid");
            }
        }
        Ok(())
    }
}

pub(crate) fn file_digest(path: &Path) -> Result<String, &'static str> {
    let mut file = std::fs::File::open(path).map_err(|_| "macos_runtime_artifact_unavailable")?;
    let metadata = file
        .metadata()
        .map_err(|_| "macos_runtime_artifact_unavailable")?;
    if !metadata.is_file() || metadata.len() > 16 * 1024 * 1024 * 1024 {
        return Err("macos_runtime_artifact_unavailable");
    }
    let mut digest = Sha256::new();
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let count = file
            .read(&mut buffer)
            .map_err(|_| "macos_runtime_artifact_unavailable")?;
        if count == 0 {
            break;
        }
        digest.update(&buffer[..count]);
    }
    Ok(format!("sha256:{:x}", digest.finalize()))
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct DriverScope {
    company_id: ObjectId,
    task_id: ObjectId,
    run_id: ObjectId,
    dispatch_generation: ObjectId,
    call_id: ObjectId,
}

impl DriverScope {
    fn new(scope: BaselineScope) -> Result<Self, &'static str> {
        let identity = |id: uuid::Uuid| {
            ObjectId::try_from(id.to_string()).map_err(|_| "macos_runtime_driver_scope_invalid")
        };
        Ok(Self {
            company_id: identity(scope.company_id)?,
            task_id: identity(scope.task_id)?,
            run_id: identity(scope.run_id)?,
            dispatch_generation: identity(scope.dispatch_generation)?,
            call_id: identity(scope.call_id)?,
        })
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Checks {
    prepared_before_spawn: bool,
    actual_policy_pins_matched: bool,
    fixed_session_observed: bool,
    clean_child_environment: bool,
    owned_workers_joined: bool,
    default_execution_disabled: bool,
}

impl Checks {
    fn passed(&self) -> bool {
        self.prepared_before_spawn
            && self.actual_policy_pins_matched
            && self.fixed_session_observed
            && self.clean_child_environment
            && self.owned_workers_joined
            && self.default_execution_disabled
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct DriverResult {
    schema: String,
    scope: DriverScope,
    passed: bool,
    checks: Checks,
    policy_revision_id: Option<ObjectId>,
    policy_sha256: Option<Digest>,
    observer_id: Option<ObjectId>,
    coordinator_sha256: Option<Digest>,
    profile_sha256: Option<Digest>,
    proxy_sha256: Option<Digest>,
    artifact_sha256: Option<Digest>,
    config_sha256: Option<Digest>,
    failure_code: Option<String>,
    #[serde(rename = "runtimeIntegration")]
    runtime_integration: String,
    #[serde(rename = "activationAvailable")]
    activation_available: bool,
}

fn validate_result(
    value: Value,
    scope: &DriverScope,
    coordinator: &str,
) -> Result<Value, &'static str> {
    let expected_keys = [
        "schema",
        "scope",
        "passed",
        "checks",
        "policy_revision_id",
        "policy_sha256",
        "observer_id",
        "coordinator_sha256",
        "profile_sha256",
        "proxy_sha256",
        "artifact_sha256",
        "config_sha256",
        "failure_code",
        "runtimeIntegration",
        "activationAvailable",
    ];
    if !value.as_object().is_some_and(|row| {
        row.len() == expected_keys.len() && expected_keys.iter().all(|key| row.contains_key(*key))
    }) {
        return Err("macos_runtime_driver_result_invalid");
    }
    let result: DriverResult =
        serde_json::from_value(value).map_err(|_| "macos_runtime_driver_result_invalid")?;
    let complete = result.policy_revision_id.is_some()
        && result.policy_sha256.is_some()
        && result.observer_id.is_some()
        && result.profile_sha256.is_some()
        && result.proxy_sha256.is_some()
        && result.artifact_sha256.is_some()
        && result.config_sha256.is_some()
        && result
            .coordinator_sha256
            .as_ref()
            .is_some_and(|value| value.as_str() == coordinator);
    if result.schema != "company_os.macos_runtime_integration_driver_result.v1"
        || &result.scope != scope
        || result.runtime_integration != "blocked"
        || result.activation_available
        || result.passed != result.checks.passed()
        || (result.passed && (!complete || result.failure_code.is_some()))
        || (!result.passed && result.failure_code.as_deref() != Some("integration_failed"))
    {
        return Err("macos_runtime_driver_result_invalid");
    }
    serde_json::to_value(result).map_err(|_| "macos_runtime_driver_result_invalid")
}

/// The controller reads the owner principal token and the shared transport
/// bearer from stdin, so nothing outside its pinned files may load into it.
/// Isolated mode (`-I`) ignores `PYTHON*` variables and the user
/// site-packages directory; with `HOME=/tmp` that directory would resolve
/// under world-writable `/tmp`, where any local process could plant a `.pth`
/// file or `usercustomize.py`. The controller puts its own source directory
/// on `sys.path` itself, so isolation does not break its imports.
fn controller_command(pins: &DriverPins) -> tokio::process::Command {
    let mut command = tokio::process::Command::new(&pins.python_path);
    command
        .arg("-I")
        .arg("-B")
        .arg(&pins.controller_path)
        .env_clear();
    command
        .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin:/opt/homebrew/bin")
        .env("HOME", "/tmp")
        .env("TMPDIR", std::env::temp_dir())
        .env("LANG", "C.UTF-8");
    command
}

pub(crate) async fn execute(
    pins: &DriverPins,
    scope: BaselineScope,
    principal: &str,
    bearer: &str,
) -> Result<Value, &'static str> {
    pins.validate()?;
    let scope = DriverScope::new(scope)?;
    let input = serde_json::to_vec(
        &json!({"schema":"company_os.macos_runtime_integration_driver_input.v1",
        "scope":scope,"host_config_path":pins.host_config_path,"principal_token":principal,
        "transport_bearer":bearer,"runtime_execution":"disabled"}),
    )
    .map_err(|_| "macos_runtime_driver_input_invalid")?;
    let (stdout, _stderr, code) = crate::harness::owned_process::run_owned_command_with_input(
        controller_command(pins),
        Some(input),
        Duration::from_secs(90),
        8193,
    )
    .await
    .map_err(|_| "macos_runtime_driver_failed")?;
    if code != 0 {
        return Err("macos_runtime_driver_failed");
    }
    if stdout.len() > 8192 {
        return Err("macos_runtime_driver_result_invalid");
    }
    let value = serde_json::from_str(&stdout).map_err(|_| "macos_runtime_driver_result_invalid")?;
    validate_result(value, &scope, &pins.coordinator_sha256)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// User site-packages would resolve under `HOME=/tmp`; the controller must
    /// start in isolated mode before its own script path.
    #[test]
    fn controller_starts_isolated_from_user_site_and_python_environment() {
        let pins = DriverPins {
            python_path: PathBuf::from("/opt/pinned/python3"),
            python_sha256: String::new(),
            controller_path: PathBuf::from("/opt/pinned/runtime_fixture_controller.py"),
            controller_sha256: String::new(),
            coordinator_path: PathBuf::from("/opt/pinned/coordinator"),
            coordinator_sha256: String::new(),
            host_config_path: PathBuf::from("/opt/pinned/host.json"),
        };
        let command = controller_command(&pins);
        let args: Vec<_> = command.as_std().get_args().collect();
        let isolated = args.iter().position(|arg| *arg == "-I");
        let script = args
            .iter()
            .position(|arg| *arg == pins.controller_path.as_os_str());
        assert!(
            matches!((isolated, script), (Some(flag), Some(path)) if flag < path),
            "controller must run with -I before its script: {args:?}"
        );
        let inherited: Vec<_> = command
            .as_std()
            .get_envs()
            .filter(|(name, _)| name.to_string_lossy().starts_with("PYTHON"))
            .collect();
        assert!(inherited.is_empty(), "no PYTHON* variables: {inherited:?}");
    }
}
