//! Host-configured native helper. Agents never choose the executable or its arguments.

use std::{
    collections::HashMap,
    path::PathBuf,
    process::Stdio,
    sync::{Arc, Mutex},
};

use async_trait::async_trait;
use chrono::Utc;
use serde_json::{json, Value};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::Command,
};
use uuid::Uuid;

use super::{
    register_desktop_adapter, DesktopActionResult, DesktopAdapterHealth,
    DesktopAdapterRegistration, DesktopComputerRequest, DesktopControlAdapter, DesktopObservation,
    OBSERVATION_MAX_AGE_SECONDS,
};

const MAX_WIRE_BYTES: usize = 900_000;
const MAX_CONTENT_BYTES: usize = 700_000;
const MAX_BINDINGS: usize = 128;
const NATIVE_SCHEMA: &str = "hsm.company_os.desktop_native.v1";

#[derive(Clone)]
struct BoundObservation {
    run_id: Uuid,
    frame_id: Uuid,
    snapshot_id: Option<Uuid>,
    observation: DesktopObservation,
}

pub struct LocalDesktopAdapter {
    helper_path: PathBuf,
    operator_principal: Option<String>,
    stop_file: Option<PathBuf>,
    allowed_bundle_ids: Vec<String>,
    adapter_id: Uuid,
    observations: Mutex<HashMap<Uuid, BoundObservation>>,
    // A single host has one input focus. Serialize native calls across all runs.
    operation_lock: tokio::sync::Mutex<()>,
}

impl LocalDesktopAdapter {
    pub fn new(helper_path: PathBuf, allowed_bundle_ids: Vec<String>) -> Result<Self, String> {
        if !helper_path.is_absolute() || !helper_path.is_file() {
            return Err("desktop helper must be an existing absolute executable path".into());
        }
        if allowed_bundle_ids.is_empty()
            || allowed_bundle_ids.len() > 32
            || allowed_bundle_ids.iter().any(|id| {
                id.is_empty()
                    || id.len() > 255
                    || !id
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || b".-".contains(&byte))
            })
        {
            return Err("desktop control requires 1-32 explicit valid allowed bundle IDs".into());
        }
        Ok(Self {
            helper_path,
            operator_principal: None,
            stop_file: None,
            allowed_bundle_ids,
            adapter_id: Uuid::new_v4(),
            observations: Mutex::new(HashMap::new()),
            operation_lock: tokio::sync::Mutex::new(()),
        })
    }

    /// Host configuration only. This identity is never accepted from a tool request.
    pub fn with_operator_principal(mut self, principal: String) -> Result<Self, String> {
        if principal.is_empty()
            || principal.trim() != principal
            || principal.len() > 256
            || principal.chars().any(char::is_control)
        {
            return Err(
                "HSM_COMPANY_DESKTOP_PRINCIPAL must be an exact bounded operator identity".into(),
            );
        }
        self.operator_principal = Some(principal);
        Ok(self)
    }

    async fn call(&self, mut request: Value) -> Result<Value, String> {
        if request["operation"] != "health" && self.stopped() {
            return Err("desktop control is stopped by the local operator".into());
        }
        request["schema"] = json!(NATIVE_SCHEMA);
        request["allowed_bundle_ids"] = json!(self.allowed_bundle_ids);
        request["stop_file"] = json!(self.stop_file);
        let input = serde_json::to_vec(&request).map_err(|error| error.to_string())?;
        if input.len() > MAX_WIRE_BYTES {
            return Err("desktop helper request exceeds bounded transport".into());
        }
        let _operation = self.operation_lock.lock().await;
        let mut child = Command::new(&self.helper_path)
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|error| format!("desktop helper could not start: {error}"))?;
        let mut stdin = child
            .stdin
            .take()
            .ok_or("desktop helper stdin unavailable")?;
        let stdout = child
            .stdout
            .take()
            .ok_or("desktop helper stdout unavailable")?;
        let exchange = async {
            stdin
                .write_all(&input)
                .await
                .map_err(|error| error.to_string())?;
            stdin.shutdown().await.map_err(|error| error.to_string())?;
            drop(stdin);
            let mut bytes = Vec::new();
            stdout
                .take((MAX_WIRE_BYTES + 1) as u64)
                .read_to_end(&mut bytes)
                .await
                .map_err(|error| error.to_string())?;
            if bytes.len() > MAX_WIRE_BYTES {
                return Err("desktop helper response exceeds bounded transport".into());
            }
            let status = child.wait().await.map_err(|error| error.to_string())?;
            let response: Value = serde_json::from_slice(&bytes)
                .map_err(|_| "desktop helper failed or returned invalid JSON".to_owned())?;
            if response.get("error").is_some() {
                return Err(response["error"]
                    .as_str()
                    .unwrap_or("desktop helper refused request")
                    .chars()
                    .take(512)
                    .collect());
            }
            if !status.success() {
                return Err("desktop helper failed; outcome may require reconciliation".into());
            }
            Ok(response)
        };
        tokio::time::timeout(std::time::Duration::from_secs(20), exchange)
            .await
            .map_err(|_| {
                "desktop helper timed out; outcome may require reconciliation".to_owned()
            })?
    }

    fn health_from(&self, native: &Value) -> DesktopAdapterHealth {
        DesktopAdapterHealth {
            adapter_id: self.adapter_id,
            generation: 1,
            platform: "macos".into(),
            protocol_version: NATIVE_SCHEMA.into(),
            capabilities: native["capabilities"]
                .as_array()
                .map(|items| {
                    items
                        .iter()
                        .filter_map(|item| item.as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default(),
            status: if self.stopped() {
                "stopped"
            } else {
                native["status"].as_str().unwrap_or("unavailable")
            }
            .into(),
            observed_at: Utc::now(),
        }
    }

    fn stopped(&self) -> bool {
        self.stop_file.as_ref().is_some_and(|path| path.exists())
    }

    fn validate_observation(&self, observation: &DesktopObservation) -> Result<(), String> {
        let age = Utc::now().signed_duration_since(observation.captured_at);
        if age.num_seconds() < -2 || age.num_seconds() > OBSERVATION_MAX_AGE_SECONDS {
            return Err("desktop native observation is stale or future-dated".into());
        }
        if serde_json::to_vec(&observation.content)
            .map_err(|error| error.to_string())?
            .len()
            > MAX_CONTENT_BYTES
        {
            return Err("desktop native observation content exceeds 700000 bytes".into());
        }
        let target = observation.content["target_bundle_id"]
            .as_str()
            .ok_or("desktop native observation lacks target app binding")?;
        if !self.allowed_bundle_ids.iter().any(|id| id == target) {
            return Err(
                "desktop native observation targets an app outside the allowed list".into(),
            );
        }
        Ok(())
    }

    fn select_observation(
        &self,
        run_id: Uuid,
        request: &DesktopComputerRequest,
    ) -> Result<DesktopObservation, String> {
        let observations = self
            .observations
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let selected = if let Some(frame_id) = request.frame_id {
            observations.get(&frame_id)
        } else {
            observations.values().find(|entry| {
                request.snapshot_id.is_some() && entry.snapshot_id == request.snapshot_id
            })
        }
        .ok_or("desktop observation is no longer available; observe again")?;
        if selected.run_id != run_id
            || request.frame_id.is_some_and(|id| id != selected.frame_id)
            || request
                .snapshot_id
                .is_some_and(|id| Some(id) != selected.snapshot_id)
        {
            return Err("desktop observation belongs to another run or snapshot".into());
        }
        self.validate_observation(&selected.observation)?;
        Ok(selected.observation.clone())
    }
}

#[async_trait]
impl DesktopControlAdapter for LocalDesktopAdapter {
    fn authorizes_principal(&self, principal: &str) -> bool {
        self.operator_principal.as_deref() == Some(principal)
    }
    async fn health(&self) -> Result<DesktopAdapterHealth, String> {
        let native = self.call(json!({"operation":"health"})).await?;
        Ok(self.health_from(&native))
    }

    async fn operator_status(&self) -> Result<Value, String> {
        let native = self.call(json!({"operation":"health"})).await?;
        Ok(json!({"adapter":self.health_from(&native),
            "allowed_bundle_ids":self.allowed_bundle_ids,"native":native,"stopped":self.stopped()}))
    }

    async fn observe(&self, run_id: Uuid) -> Result<DesktopObservation, String> {
        self.observe_target(run_id, None).await
    }

    async fn observe_target(
        &self,
        run_id: Uuid,
        target: Option<&str>,
    ) -> Result<DesktopObservation, String> {
        if target.is_none() && self.allowed_bundle_ids.len() > 1 {
            return Err(
                "desktop target_bundle_id is required when multiple apps are allowed".into(),
            );
        }
        let target = target.unwrap_or(&self.allowed_bundle_ids[0]);
        if !self.allowed_bundle_ids.iter().any(|id| id == target) {
            return Err("desktop target app is outside the host allowed list".into());
        }
        let native = self
            .call(json!({"operation":"observe", "run_id":run_id,
            "target_bundle_id":target}))
            .await?;
        let observation: DesktopObservation = serde_json::from_value(native)
            .map_err(|error| format!("desktop helper observation invalid: {error}"))?;
        self.validate_observation(&observation)?;
        Ok(observation)
    }

    fn bind_observation(
        &self,
        run_id: Uuid,
        frame_id: Uuid,
        snapshot_id: Option<Uuid>,
        observation: &DesktopObservation,
    ) -> Result<(), String> {
        self.validate_observation(observation)?;
        let mut observations = self
            .observations
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        observations.retain(|_, entry| {
            Utc::now()
                .signed_duration_since(entry.observation.captured_at)
                .num_seconds()
                <= 30
        });
        if observations.len() >= MAX_BINDINGS {
            return Err(
                "desktop observation capacity reached; retry after stale frames expire".into(),
            );
        }
        observations.insert(
            frame_id,
            BoundObservation {
                run_id,
                frame_id,
                snapshot_id,
                observation: observation.clone(),
            },
        );
        Ok(())
    }

    async fn execute(
        &self,
        run_id: Uuid,
        request: &DesktopComputerRequest,
    ) -> Result<DesktopActionResult, String> {
        let observation = self.select_observation(run_id, request)?;
        let native = self
            .call(json!({"operation":"execute","run_id":run_id,
            "request":request,"observation":observation}))
            .await?;
        let result: DesktopActionResult = serde_json::from_value(native)
            .map_err(|error| format!("desktop helper action result invalid: {error}"))?;
        if let Some(post) = &result.post_observation {
            self.validate_observation(post)?;
        }
        Ok(result)
    }

    fn bound_observation(&self, run_id: Uuid, frame_id: Uuid) -> Option<DesktopObservation> {
        let observations = self
            .observations
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let bound = observations.get(&frame_id)?;
        if bound.run_id != run_id || self.validate_observation(&bound.observation).is_err() {
            return None;
        }
        Some(bound.observation.clone())
    }
}

/// Called once by the API host. Keep the returned guard alive as long as it serves requests.
/// Partial configuration is an error; absent configuration leaves desktop authority disabled.
pub fn register_local_desktop_adapter_from_environment(
) -> Result<Option<DesktopAdapterRegistration>, String> {
    let helper = std::env::var("HSM_COMPANY_DESKTOP_HELPER_PATH").ok();
    let company = std::env::var("HSM_COMPANY_DESKTOP_COMPANY_ID").ok();
    let allowed = std::env::var("HSM_COMPANY_DESKTOP_ALLOWED_BUNDLE_IDS").ok();
    let principal = std::env::var("HSM_COMPANY_DESKTOP_PRINCIPAL").ok();
    if helper.is_none() && company.is_none() && allowed.is_none() && principal.is_none() {
        return Ok(None);
    }
    let company_id = company
        .ok_or("HSM_COMPANY_DESKTOP_COMPANY_ID is required")?
        .parse::<Uuid>()
        .map_err(|_| "desktop company ID must be a UUID")?;
    let mut adapter = LocalDesktopAdapter::new(
        PathBuf::from(helper.ok_or("HSM_COMPANY_DESKTOP_HELPER_PATH is required")?),
        allowed
            .ok_or("HSM_COMPANY_DESKTOP_ALLOWED_BUNDLE_IDS is required")?
            .split(',')
            .map(|id| id.trim().to_owned())
            .collect(),
    )?
    .with_operator_principal(principal.ok_or("HSM_COMPANY_DESKTOP_PRINCIPAL is required")?)?;
    if let Ok(stop_file) = std::env::var("HSM_COMPANY_DESKTOP_STOP_FILE") {
        let stop_file = PathBuf::from(stop_file);
        if !stop_file.is_absolute() {
            return Err("HSM_COMPANY_DESKTOP_STOP_FILE must be an absolute path".into());
        }
        adapter.stop_file = Some(stop_file);
    }
    Ok(Some(register_desktop_adapter(
        company_id,
        Arc::new(adapter),
    )))
}

pub fn local_desktop_control_configured(company_id: Uuid) -> bool {
    super::registered_adapter(company_id).is_some()
        && !std::env::var("HSM_COMPANY_DESKTOP_STOP_FILE")
            .ok()
            .is_some_and(|path| PathBuf::from(path).exists())
}

pub fn local_desktop_control_authorized(company_id: Uuid, actor: &str) -> bool {
    local_desktop_control_configured(company_id)
        && super::registered_adapter(company_id)
            .is_some_and(|adapter| adapter.authorizes_principal(actor))
}

#[cfg(test)]
#[path = "local_adapter_tests.rs"]
mod tests;
