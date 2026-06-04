//! Rustler NIF adapters over the native Company OS API.
//!
//! Keep this bridge thin: BEAM supervises workflows; Rust owns deterministic
//! execution primitives and resource handles.

use std::sync::Mutex;

use hyper_stigmergy::company_os::native_api::{
    self, dynamic_workflow_plan_inner, grade_artifact_inner, grade_artifact_to_json,
    open_region as native_open_region, snapshot_envelope_inner, AsupersyncRegion,
    DynamicWorkflowPlanRequest, GradeArtifactRequest,
};
use rustler::{Binary, Env, NewBinary, NifResult, ResourceArc, Term};
use serde_json::{json, Value};
use uuid::Uuid;

struct RegionResource {
    inner: Mutex<AsupersyncRegion>,
}

#[rustler::resource_impl]
impl rustler::Resource for RegionResource {}

fn decode_json_binary(term: Term) -> NifResult<Value> {
    let bin: Binary = term.decode()?;
    serde_json::from_slice(bin.as_slice())
        .map_err(|e| rustler::Error::Term(Box::new(e.to_string())))
}

fn decode_json_opts(term: Term) -> Value {
    decode_json_binary(term).unwrap_or_else(|_| json!({}))
}

fn encode_json_binary<'a>(env: Env<'a>, value: &Value) -> NifResult<Term<'a>> {
    let bytes =
        serde_json::to_vec(value).map_err(|e| rustler::Error::Term(Box::new(e.to_string())))?;
    let mut bin = NewBinary::new(env, bytes.len());
    bin.as_mut_slice().copy_from_slice(&bytes);
    Ok(bin.into())
}

fn region_json(resource: &RegionResource) -> NifResult<Value> {
    let guard = resource
        .inner
        .lock()
        .map_err(|_| rustler::Error::Term(Box::new("region lock poisoned".to_string())))?;
    Ok(guard.to_json())
}

/// `CompanyOsNative.run_skill(task_id, opts_json)`
///
/// Heavy worker execution needs a BEAM-owned `ConsoleState` resource and Tokio
/// runtime before cutover. This validates the task id and returns a typed
/// unavailable envelope instead of panicking inside the scheduler.
#[rustler::nif(schedule = "DirtyCpu")]
fn run_skill<'a>(env: Env<'a>, task_id: String, opts: Term) -> NifResult<Term<'a>> {
    let task_id = Uuid::parse_str(&task_id)
        .map_err(|e| rustler::Error::Term(Box::new(e.to_string())))?;
    let opts = decode_json_opts(opts);
    encode_json_binary(
        env,
        &json!({
            "ok": false,
            "status": "unavailable",
            "reason": "run_skill requires a BEAM ConsoleState ResourceArc + Tokio runtime; use hsm_console HTTP execute-worker until that resource is wired",
            "task_id": task_id,
            "opts": opts,
            "scheduler": "dirty_cpu",
        }),
    )
}

/// `CompanyOsNative.grade_artifact(artifact_json, opts_json)`
#[rustler::nif(schedule = "DirtyCpu")]
fn grade_artifact<'a>(env: Env<'a>, artifact: Term, opts: Term) -> NifResult<Term<'a>> {
    let artifact_v = decode_json_binary(artifact)?;
    let opts_v = decode_json_opts(opts);
    let req = GradeArtifactRequest {
        artifact: artifact_v,
        rubric: opts_v
            .get("rubric")
            .and_then(|v| v.as_str())
            .map(str::to_string),
        signals: opts_v.get("signals").cloned(),
    };
    let result = grade_artifact_inner(req);
    encode_json_binary(env, &grade_artifact_to_json(&result))
}

/// `CompanyOsNative.dynamic_workflow_plan(goal, opts_json)`
#[rustler::nif]
fn dynamic_workflow_plan<'a>(env: Env<'a>, goal: String, opts: Term) -> NifResult<Term<'a>> {
    let opts_v = decode_json_opts(opts);
    let items = opts_v
        .get("items")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let plan = dynamic_workflow_plan_inner(DynamicWorkflowPlanRequest {
        goal,
        pattern: opts_v
            .get("pattern")
            .and_then(|v| v.as_str())
            .map(str::to_string),
        items,
        adversarial: opts_v
            .get("adversarial")
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
        quarantine: opts_v
            .get("quarantine")
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
        token_budget: opts_v
            .get("token_budget")
            .and_then(|v| v.as_u64())
            .map(|n| n as u32),
        agent_budget: opts_v
            .get("agent_budget")
            .and_then(|v| v.as_u64())
            .map(|n| n as u32),
        iteration_budget: opts_v
            .get("iteration_budget")
            .and_then(|v| v.as_u64())
            .map(|n| n as u32),
        dri: opts_v
            .get("dri")
            .and_then(|v| v.as_str())
            .map(str::to_string),
    });
    encode_json_binary(env, &plan)
}

/// `CompanyOsNative.open_region(label)` -> opaque Rustler resource.
#[rustler::nif]
fn open_region(label: String) -> ResourceArc<RegionResource> {
    ResourceArc::new(RegionResource {
        inner: Mutex::new(native_open_region(&label)),
    })
}

/// `CompanyOsNative.region_info(region)` -> JSON binary.
#[rustler::nif]
fn region_info<'a>(env: Env<'a>, region: ResourceArc<RegionResource>) -> NifResult<Term<'a>> {
    encode_json_binary(env, &region_json(&region)?)
}

/// `CompanyOsNative.cancel_region(region)` -> JSON binary.
#[rustler::nif]
fn cancel_region<'a>(env: Env<'a>, region: ResourceArc<RegionResource>) -> NifResult<Term<'a>> {
    {
        let mut guard = region
            .inner
            .lock()
            .map_err(|_| rustler::Error::Term(Box::new("region lock poisoned".to_string())))?;
        guard.cancel();
    }
    encode_json_binary(env, &region_json(&region)?)
}

/// `CompanyOsNative.snapshot_envelope(snapshot_json)` -> JSON binary.
#[rustler::nif]
fn snapshot_envelope<'a>(env: Env<'a>, snapshot: Term) -> NifResult<Term<'a>> {
    let snapshot = decode_json_binary(snapshot)?;
    encode_json_binary(env, &snapshot_envelope_inner(snapshot))
}

/// `CompanyOsNative.runtime_status()` -> JSON binary.
#[rustler::nif]
fn runtime_status<'a>(env: Env<'a>) -> NifResult<Term<'a>> {
    encode_json_binary(env, &native_api::runtime_status_json())
}

/// `CompanyOsNative.gepa_status()` -> JSON binary.
///
/// GEPA/DSPy stays out-of-process by default. PyO3 embedding remains a separate
/// feature gate on the main crate, not an unconditional BEAM scheduler risk.
#[rustler::nif]
fn gepa_status<'a>(env: Env<'a>) -> NifResult<Term<'a>> {
    let service_url = std::env::var("HSM_GEPA_SERVICE_URL").ok();
    encode_json_binary(
        env,
        &json!({
            "status": if service_url.is_some() { "http_service_configured" } else { "not_configured" },
            "default": "http_service",
            "pyo3_embed": "optional_feature_gate",
            "service_url": service_url,
        }),
    )
}

rustler::init!("Elixir.CompanyOsNative");
