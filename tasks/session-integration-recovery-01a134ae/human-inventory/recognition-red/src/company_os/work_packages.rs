//! Authored Company OS work packages.
//!
//! This module keeps the first slice intentionally deterministic: parse repo
//! files, validate their contracts, and emit Beads/receipt-shaped artifacts that
//! a scheduler or API route can persist later.

use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

const DAEMON_SCHEMA: &str = "hsm.company_os.daemon_pack.v1";
const DAEMON_INSTALL_SCHEMA: &str = "hsm.company_os.daemon_pack.install.v1";
const DAEMON_WAKE_SCHEMA: &str = "hsm.company_os.daemon_pack.wake.v1";
const WORKFLOW_SCHEMA: &str = "hsm.company_os.workflow_pack.v1";
const WORKFLOW_TRIGGER_SCHEMA: &str = "hsm.company_os.workflow_pack.trigger.v1";
const HALO_SCHEMA: &str = "hsm.company_os.halo_trace_report.v1";
const CANVAS_SCHEMA: &str = "hsm.company_os.context_canvas_branch.v1";

#[derive(Debug, Clone)]
struct FrontMatterDoc {
    frontmatter: serde_yaml::Value,
    body: String,
}

#[derive(Debug, Clone)]
struct StepDoc {
    workflow: String,
    id: String,
    title: String,
    path: String,
    on: Option<String>,
    after: Vec<String>,
    emits: Vec<String>,
    agent: Option<String>,
    output: Value,
    body_preview: String,
}

fn stable_id(parts: &[&str]) -> String {
    let mut hasher = Sha256::new();
    for part in parts {
        hasher.update(part.as_bytes());
        hasher.update([0]);
    }
    let digest = hasher.finalize();
    digest[..8]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn trim_preview(text: &str, max_chars: usize) -> String {
    let trimmed = text.trim();
    if trimmed.chars().count() <= max_chars {
        return trimmed.to_string();
    }
    let mut out: String = trimmed.chars().take(max_chars).collect();
    out.push_str("...");
    out
}

fn split_frontmatter(content: &str) -> Result<FrontMatterDoc, String> {
    let mut lines = content.lines();
    let first = lines.next().unwrap_or_default();
    if first.trim() != "---" {
        return Err("missing YAML frontmatter fence (`---`)".to_string());
    }

    let mut yaml = Vec::new();
    let mut body = Vec::new();
    let mut in_body = false;
    for line in lines {
        if !in_body && line.trim() == "---" {
            in_body = true;
            continue;
        }
        if in_body {
            body.push(line);
        } else {
            yaml.push(line);
        }
    }

    if !in_body {
        return Err("missing closing YAML frontmatter fence (`---`)".to_string());
    }

    let frontmatter = serde_yaml::from_str::<serde_yaml::Value>(&yaml.join("\n"))
        .map_err(|e| format!("invalid YAML frontmatter: {e}"))?;
    Ok(FrontMatterDoc {
        frontmatter,
        body: body.join("\n"),
    })
}

fn yaml_key<'a>(value: &'a serde_yaml::Value, key: &str) -> Option<&'a serde_yaml::Value> {
    let serde_yaml::Value::Mapping(map) = value else {
        return None;
    };
    map.get(serde_yaml::Value::String(key.to_string()))
}

fn yaml_string(value: &serde_yaml::Value, key: &str) -> Option<String> {
    yaml_key(value, key)
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn yaml_string_list(value: &serde_yaml::Value, key: &str) -> Vec<String> {
    match yaml_key(value, key) {
        Some(serde_yaml::Value::String(s)) => vec![s.trim().to_string()]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect(),
        Some(serde_yaml::Value::Sequence(items)) => items
            .iter()
            .filter_map(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
            .collect(),
        _ => Vec::new(),
    }
}

fn yaml_json(value: Option<&serde_yaml::Value>) -> Value {
    value
        .and_then(|v| serde_json::to_value(v).ok())
        .unwrap_or(Value::Null)
}

fn issue(kind: &str, message: impl Into<String>) -> Value {
    json!({ "kind": kind, "message": message.into() })
}

fn normalize_path(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

fn workspace_path(input: Option<&str>, default_path: &str) -> Result<PathBuf, String> {
    let raw = input.unwrap_or(default_path).trim();
    if raw.is_empty() {
        return Err("path is empty".to_string());
    }
    let candidate = PathBuf::from(raw);
    if candidate.is_absolute() {
        return Err("absolute paths are not allowed".to_string());
    }
    if candidate
        .components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err("paths containing `..` are not allowed".to_string());
    }
    let root = std::env::current_dir().map_err(|e| format!("current_dir failed: {e}"))?;
    let joined = root.join(&candidate);
    // Containment guard: rejecting `..` and absolute inputs is not enough because a
    // symlink inside the workspace could still resolve outside it. When the target
    // already exists, canonicalize and require it to stay under the workspace root.
    // Non-existent paths are left as-is; the later read fails with a not-found error
    // and cannot leak file contents.
    let root_canon = root.canonicalize().unwrap_or(root.clone());
    match joined.canonicalize() {
        Ok(resolved) => {
            if !resolved.starts_with(&root_canon) {
                return Err("resolved path escapes the workspace root".to_string());
            }
            Ok(resolved)
        }
        Err(_) => Ok(joined),
    }
}

pub fn read_work_package_content(path: &Path, max_bytes: usize) -> Result<String, String> {
    let meta = fs::metadata(path).map_err(|e| format!("{}: {e}", normalize_path(path)))?;
    if !meta.is_file() {
        return Err(format!("{} is not a file", normalize_path(path)));
    }
    if meta.len() as usize > max_bytes {
        return Err(format!(
            "{} exceeds max size of {} bytes",
            normalize_path(path),
            max_bytes
        ));
    }
    fs::read_to_string(path).map_err(|e| format!("{}: {e}", normalize_path(path)))
}

pub fn daemon_validate_content(content: &str, source: &str) -> Value {
    let mut errors = Vec::new();
    let mut warnings = Vec::new();
    let parsed = match split_frontmatter(content) {
        Ok(doc) => doc,
        Err(e) => {
            return json!({
                "schema": DAEMON_SCHEMA,
                "ok": false,
                "source": source,
                "errors": [issue("frontmatter", e)],
                "warnings": [],
            });
        }
    };

    let id = yaml_string(&parsed.frontmatter, "id").unwrap_or_default();
    let purpose = yaml_string(&parsed.frontmatter, "purpose").unwrap_or_default();
    let watch = yaml_string_list(&parsed.frontmatter, "watch");
    let schedule = yaml_string_list(&parsed.frontmatter, "schedule");
    let routines = yaml_string_list(&parsed.frontmatter, "routines");
    let deny = yaml_string_list(&parsed.frontmatter, "deny");
    let limits = yaml_json(yaml_key(&parsed.frontmatter, "limits"));
    let check = yaml_json(yaml_key(&parsed.frontmatter, "check"));
    if !check.is_null() {
        if let Err(error) = company_os_core::trigger_check::TriggerCheckSpec::parse(&check) {
            errors.push(issue("check", &error.to_string()));
        }
        if schedule.is_empty() {
            errors.push(issue(
                "check",
                "a proactive `check` runs on schedule wakes; add a `schedule` entry",
            ));
        }
    }

    if id.is_empty() {
        errors.push(issue("id", "frontmatter `id` is required"));
    } else if !id
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
    {
        errors.push(issue(
            "id",
            "daemon id should use lowercase letters, numbers, dash, or underscore",
        ));
    }
    if purpose.len() < 12 {
        errors.push(issue(
            "purpose",
            "purpose should be an outcome sentence, not a vague label",
        ));
    }
    if watch.is_empty() && schedule.is_empty() {
        errors.push(issue(
            "wake",
            "at least one `watch` or `schedule` entry is required",
        ));
    }
    if routines.is_empty() {
        errors.push(issue("routines", "at least one finite routine is required"));
    }
    if deny.is_empty() {
        warnings.push(issue(
            "deny",
            "add deny rules for nearby risky actions and noisy outputs",
        ));
    }
    if parsed.body.trim().is_empty() {
        warnings.push(issue(
            "body",
            "body should define decision policy, idempotency, no-op, and output format",
        ));
    }
    if limits.is_null() {
        warnings.push(issue(
            "limits",
            "consider explicit limits for max comments, links, runtime, or writes",
        ));
    }

    let wake_count = watch.len() + schedule.len();
    let mut contract = json!({
        "id": id,
        "purpose": purpose,
        "watch": watch,
        "schedule": schedule,
        "routines": routines,
        "deny": deny,
        "limits": limits,
        "body_preview": trim_preview(&parsed.body, 900),
        "source": source,
    });
    // Only present when authored, so contracts without a check keep their shape.
    if !check.is_null() {
        contract["check"] = check;
    }

    json!({
        "schema": DAEMON_SCHEMA,
        "ok": errors.is_empty(),
        "source": source,
        "contract": contract,
        "errors": errors,
        "warnings": warnings,
        "install_preview": {
            "routine_count": contract["routines"].as_array().map(|v| v.len()).unwrap_or(0),
            "trigger_count": wake_count,
            "bead_policy": "every daemon wake creates a daemon-wake bead and a receipt before any external action",
            "receipt_schema": DAEMON_WAKE_SCHEMA,
        }
    })
}

pub fn daemon_install_plan(content: &str, source: &str, company_id: Option<&str>) -> Value {
    let validation = daemon_validate_content(content, source);
    if !validation["ok"].as_bool().unwrap_or(false) {
        return json!({
            "schema": DAEMON_INSTALL_SCHEMA,
            "ok": false,
            "source": source,
            "validation": validation,
        });
    }

    let contract = validation["contract"].clone();
    let daemon_id = contract["id"].as_str().unwrap_or("daemon");
    let company = company_id.unwrap_or("company");
    let routines: Vec<Value> = contract["routines"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .enumerate()
        .map(|(idx, routine)| {
            json!({
                "routine_id": format!("daemon:{daemon_id}:routine:{}", idx + 1),
                "daemon_id": daemon_id,
                "title": routine.as_str().unwrap_or("daemon routine"),
                "action_type": "daemon_wake",
                "coalesce_key": format!("daemon:{company}:{daemon_id}:routine:{}", idx + 1),
                "status": "installable",
            })
        })
        .collect();
    let triggers: Vec<Value> = contract["watch"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .chain(contract["schedule"].as_array().cloned().unwrap_or_default())
        .enumerate()
        .map(|(idx, trigger)| {
            let trigger_text = trigger.as_str().unwrap_or("manual");
            let is_schedule =
                trigger_text.contains("cron(") || trigger_text.chars().any(|c| c == '*');
            let mut planned = json!({
                "trigger_id": format!("daemon:{daemon_id}:trigger:{}", idx + 1),
                "daemon_id": daemon_id,
                "trigger": trigger_text,
                "trigger_kind": if is_schedule { "schedule" } else { "event" },
                "action_type": "create_daemon_wake_bead",
            });
            // The proactive check applies to schedule wakes only.
            if is_schedule {
                if let Some(check) = contract.get("check") {
                    planned["check"] = check.clone();
                }
            }
            planned
        })
        .collect();

    json!({
        "schema": DAEMON_INSTALL_SCHEMA,
        "ok": true,
        "company_id": company_id,
        "daemon_id": daemon_id,
        "source": source,
        "contract": contract,
        "routines": routines,
        "trigger_subscriptions": triggers,
        "receipt": {
            "schema": DAEMON_INSTALL_SCHEMA,
            "id": format!("daemon-install-{}", stable_id(&[company, daemon_id, source])),
            "daemon_id": daemon_id,
            "company_id": company_id,
            "result": "install_plan_created",
            "executor_boundary": "plan-only until a Company OS routine scheduler persists these rows",
        }
    })
}

pub fn daemon_wake_receipt(
    content: &str,
    source: &str,
    company_id: Option<&str>,
    event: Value,
    create_bead: bool,
) -> Value {
    let validation = daemon_validate_content(content, source);
    if !validation["ok"].as_bool().unwrap_or(false) {
        return json!({
            "schema": DAEMON_WAKE_SCHEMA,
            "ok": false,
            "validation": validation,
        });
    }
    let contract = validation["contract"].clone();
    let daemon_id = contract["id"].as_str().unwrap_or("daemon");
    let event_hash = stable_id(&[
        daemon_id,
        &serde_json::to_string(&event).unwrap_or_default(),
        company_id.unwrap_or("company"),
    ]);
    let bead = create_bead.then(|| {
        json!({
            "bead_id": format!("daemon-wake-{event_hash}"),
            "title": format!("Daemon wake: {daemon_id}"),
            "state": "ready",
            "labels": ["daemon", daemon_id],
            "capability_refs": [
                { "kind": "daemon", "ref": daemon_id },
                { "kind": "receipt_schema", "ref": DAEMON_WAKE_SCHEMA }
            ],
            "evidence": {
                "event": event,
                "source": source,
                "policy": "created before external action"
            }
        })
    });
    json!({
        "schema": DAEMON_WAKE_SCHEMA,
        "ok": true,
        "daemon_id": daemon_id,
        "company_id": company_id,
        "wake_id": format!("daemon-wake-{event_hash}"),
        "bead": bead,
        "receipt": {
            "schema": DAEMON_WAKE_SCHEMA,
            "daemon_id": daemon_id,
            "source": source,
            "routines_to_run": contract["routines"],
            "deny": contract["deny"],
            "event_hash": event_hash,
            "next_gate": "policy_reputation_budget_before_tools"
        }
    })
}

fn read_registry(root: &Path) -> Result<(Value, BTreeSet<String>, BTreeSet<String>), String> {
    let path = root.join("registry.yml");
    let raw = fs::read_to_string(&path).map_err(|e| format!("{}: {e}", normalize_path(&path)))?;
    let yaml: serde_yaml::Value =
        serde_yaml::from_str(&raw).map_err(|e| format!("registry.yml YAML: {e}"))?;
    let json_value = serde_json::to_value(&yaml).unwrap_or_else(|_| json!({}));
    let events = json_value
        .get("events")
        .and_then(Value::as_object)
        .map(|m| m.keys().cloned().collect())
        .unwrap_or_default();
    let agents = json_value
        .get("agents")
        .and_then(Value::as_object)
        .map(|m| m.keys().cloned().collect())
        .unwrap_or_default();
    Ok((json_value, events, agents))
}

fn read_workflow_steps(root: &Path) -> Result<Vec<StepDoc>, String> {
    let workflows_dir = root.join("workflows");
    let mut steps = Vec::new();
    for wf_entry in fs::read_dir(&workflows_dir)
        .map_err(|e| format!("{}: {e}", normalize_path(&workflows_dir)))?
    {
        let wf_entry = wf_entry.map_err(|e| e.to_string())?;
        let wf_path = wf_entry.path();
        if !wf_path.is_dir() {
            continue;
        }
        let workflow = wf_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("workflow")
            .to_string();
        for step_entry in fs::read_dir(&wf_path).map_err(|e| format!("{}: {e}", workflow))? {
            let step_entry = step_entry.map_err(|e| e.to_string())?;
            let path = step_entry.path();
            if path.extension().and_then(|s| s.to_str()) != Some("md") {
                continue;
            }
            let raw = read_work_package_content(&path, 256 * 1024)?;
            let parsed =
                split_frontmatter(&raw).map_err(|e| format!("{}: {e}", normalize_path(&path)))?;
            let id = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("step")
                .to_string();
            steps.push(StepDoc {
                title: yaml_string(&parsed.frontmatter, "title").unwrap_or_else(|| id.clone()),
                on: yaml_string(&parsed.frontmatter, "on"),
                after: yaml_string_list(&parsed.frontmatter, "after"),
                emits: yaml_string_list(&parsed.frontmatter, "emits"),
                agent: yaml_string(&parsed.frontmatter, "agent"),
                output: yaml_json(yaml_key(&parsed.frontmatter, "output")),
                body_preview: trim_preview(&parsed.body, 500),
                path: normalize_path(&path),
                workflow: workflow.clone(),
                id,
            });
        }
    }
    steps.sort_by(|a, b| (&a.workflow, &a.id).cmp(&(&b.workflow, &b.id)));
    Ok(steps)
}

fn event_is_registered(event: &str, registered: &BTreeSet<String>) -> bool {
    registered.contains(event)
        || event.starts_with("cron(")
        || event.starts_with("Github.")
        || event.starts_with("Slack.")
        || event.starts_with("Linear.")
        || event.starts_with("Company.")
}

pub fn workflow_compile_path(root: &Path) -> Value {
    let mut errors = Vec::new();
    let mut warnings = Vec::new();
    let (registry, events, agents) = match read_registry(root) {
        Ok(v) => v,
        Err(e) => {
            return json!({
                "schema": WORKFLOW_SCHEMA,
                "ok": false,
                "root": normalize_path(root),
                "errors": [issue("registry", e)],
                "warnings": [],
                "workflows": [],
            });
        }
    };

    let steps = match read_workflow_steps(root) {
        Ok(v) => v,
        Err(e) => {
            return json!({
                "schema": WORKFLOW_SCHEMA,
                "ok": false,
                "root": normalize_path(root),
                "errors": [issue("workflows", e)],
                "warnings": [],
                "registry": registry,
                "workflows": [],
            });
        }
    };

    let mut by_workflow: BTreeMap<String, Vec<StepDoc>> = BTreeMap::new();
    for step in steps {
        by_workflow
            .entry(step.workflow.clone())
            .or_default()
            .push(step);
    }

    let mut workflow_values = Vec::new();
    for (workflow, steps) in by_workflow {
        let step_ids: BTreeSet<_> = steps.iter().map(|s| s.id.as_str()).collect();
        let entries: Vec<_> = steps.iter().filter(|s| s.on.is_some()).collect();
        if entries.is_empty() {
            errors.push(issue(
                "workflow_entry",
                format!("{workflow} has no entry step with `on:`"),
            ));
        }
        if entries.len() > 1 {
            warnings.push(issue(
                "workflow_entry",
                format!("{workflow} has multiple entry steps; this is allowed but noisy"),
            ));
        }

        let mut edges = Vec::new();
        let mut bead_nodes = Vec::new();
        let mut step_values = Vec::new();
        for step in &steps {
            if let Some(on) = &step.on {
                if !event_is_registered(on, &events) {
                    errors.push(issue(
                        "event_ref",
                        format!("{}:{} references unknown event `{on}`", workflow, step.id),
                    ));
                }
            }
            if let Some(agent) = &step.agent {
                if !agents.contains(agent) {
                    warnings.push(issue(
                        "agent_ref",
                        format!(
                            "{}:{} references unregistered agent `{agent}`",
                            workflow, step.id
                        ),
                    ));
                }
            }
            for dep in &step.after {
                if !step_ids.contains(dep.as_str()) {
                    errors.push(issue(
                        "after_ref",
                        format!("{}:{} depends on missing step `{dep}`", workflow, step.id),
                    ));
                }
                edges.push(json!({
                    "from": format!("{workflow}:{dep}"),
                    "to": format!("{}:{}", workflow, step.id),
                    "kind": "after",
                }));
            }
            if step.output.is_null() {
                warnings.push(issue(
                    "output",
                    format!("{}:{} has no typed `output` schema", workflow, step.id),
                ));
            }
            bead_nodes.push(json!({
                "bead_id": format!("workflow-{workflow}-{}", step.id),
                "title": step.title,
                "agent": step.agent,
                "state": if step.after.is_empty() { "ready" } else { "blocked" },
                "depends_on": step.after.iter().map(|dep| format!("workflow-{workflow}-{dep}")).collect::<Vec<_>>(),
                "labels": ["workflow", workflow.as_str(), step.id.as_str()],
                "capability_refs": [
                    { "kind": "workflow", "ref": workflow.as_str() },
                    { "kind": "step", "ref": step.id.as_str() }
                ],
            }));
            step_values.push(json!({
                "id": step.id,
                "title": step.title,
                "path": step.path,
                "on": step.on,
                "after": step.after,
                "emits": step.emits,
                "agent": step.agent,
                "output": step.output,
                "body_preview": step.body_preview,
            }));
        }

        workflow_values.push(json!({
            "id": workflow,
            "entry_steps": entries.iter().map(|s| s.id.clone()).collect::<Vec<_>>(),
            "steps": step_values,
            "edges": edges,
            "beads": bead_nodes,
        }));
    }

    json!({
        "schema": WORKFLOW_SCHEMA,
        "ok": errors.is_empty(),
        "root": normalize_path(root),
        "registry": registry,
        "errors": errors,
        "warnings": warnings,
        "workflow_count": workflow_values.len(),
        "workflows": workflow_values,
    })
}

pub fn workflow_doctor_path(root: &Path) -> Value {
    let compiled = workflow_compile_path(root);
    let ok = compiled["ok"].as_bool().unwrap_or(false);
    let workflow_count = compiled["workflow_count"].as_u64().unwrap_or(0);
    let next_steps = if ok {
        vec![
            "trigger a matching event with company_workflow_trigger".to_string(),
            "persist generated Beads before executor dispatch".to_string(),
            "run policy/reputation/budget gates before tools".to_string(),
        ]
    } else {
        vec![
            "fix compile errors".to_string(),
            "re-run company_workflow_compile".to_string(),
        ]
    };
    json!({
        "schema": "hsm.company_os.workflow_pack.doctor.v1",
        "ok": ok,
        "root": normalize_path(root),
        "workflow_count": workflow_count,
        "errors": compiled["errors"],
        "warnings": compiled["warnings"],
        "next_steps": next_steps,
        "compiled": compiled,
    })
}

fn trigger_matches(on: &str, event: &str) -> bool {
    on == event
        || (on.starts_with("cron(") && event == "cron")
        || (on.starts_with("Github.") && event.starts_with("Github."))
        || (on.starts_with("Slack.") && event.starts_with("Slack."))
        || (on.starts_with("Linear.") && event.starts_with("Linear."))
        || (on.starts_with("Company.") && event.starts_with("Company."))
}

pub fn workflow_trigger_path(root: &Path, event: &str, payload: Value) -> Value {
    let compiled = workflow_compile_path(root);
    if !compiled["ok"].as_bool().unwrap_or(false) {
        return json!({
            "schema": WORKFLOW_TRIGGER_SCHEMA,
            "ok": false,
            "root": normalize_path(root),
            "event": event,
            "compiled": compiled,
        });
    }

    let mut selected = Vec::new();
    for workflow in compiled["workflows"]
        .as_array()
        .cloned()
        .unwrap_or_default()
    {
        let steps = workflow["steps"].as_array().cloned().unwrap_or_default();
        let matches = steps.iter().any(|step| {
            step.get("on")
                .and_then(Value::as_str)
                .map(|on| trigger_matches(on, event))
                .unwrap_or(false)
        });
        if matches {
            selected.push(workflow);
        }
    }
    let run_id = format!(
        "workflow-trigger-{}",
        stable_id(&[
            &normalize_path(root),
            event,
            &serde_json::to_string(&payload).unwrap_or_default(),
        ])
    );
    let beads: Vec<Value> = selected
        .iter()
        .flat_map(|w| w["beads"].as_array().cloned().unwrap_or_default())
        .collect();

    json!({
        "schema": WORKFLOW_TRIGGER_SCHEMA,
        "ok": true,
        "root": normalize_path(root),
        "event": event,
        "payload": payload,
        "run_id": run_id,
        "matched_workflow_count": selected.len(),
        "workflows": selected,
        "beads": beads,
        "receipt": {
            "schema": WORKFLOW_TRIGGER_SCHEMA,
            "run_id": run_id,
            "result": if beads.is_empty() { "no_matching_workflow" } else { "bead_plan_created" },
            "executor_boundary": "no agent steps executed by this compile/trigger tool",
        }
    })
}

fn collect_tool_names(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::Object(map) => {
            // `tool`/`tool_name`/`name` are aliases for the same call; take the
            // first present so one object never counts as two calls.
            if let Some(tool) = ["tool", "tool_name", "name"]
                .iter()
                .find_map(|key| map.get(*key).and_then(Value::as_str))
            {
                if tool.starts_with("company_")
                    || tool.contains("search")
                    || tool.contains("bash")
                    || tool.contains("browser")
                {
                    out.push(tool.to_string());
                }
            }
            for v in map.values() {
                collect_tool_names(v, out);
            }
        }
        Value::Array(items) => {
            for item in items {
                collect_tool_names(item, out);
            }
        }
        _ => {}
    }
}

/// Structured failure detection: inspects known status/error fields and string
/// message values instead of grepping the serialized JSON, so `"errors": 0` or a
/// tool named `error_search` no longer count as failures, while `"exit_code": 1`
/// and `"status": "failed"` do. Each signal carries its JSON path as evidence.
fn collect_failure_signals(value: &Value, path: &str, out: &mut Vec<Value>) {
    match value {
        Value::Object(map) => {
            for (key, v) in map {
                let child_path = if path.is_empty() {
                    key.clone()
                } else {
                    format!("{path}.{key}")
                };
                match key.as_str() {
                    "error" | "errors" | "failure" | "failures" => {
                        let is_failure = match v {
                            Value::Null => false,
                            Value::Bool(b) => *b,
                            Value::Number(n) => n.as_f64().map(|f| f != 0.0).unwrap_or(false),
                            Value::String(s) => !s.trim().is_empty(),
                            Value::Array(items) => !items.is_empty(),
                            Value::Object(obj) => !obj.is_empty(),
                        };
                        if is_failure {
                            out.push(json!({
                                "path": child_path,
                                "kind": "error_field",
                                "evidence": trim_preview(&v.to_string(), 160),
                            }));
                        }
                    }
                    "exit_code" | "exitCode" => {
                        if v.as_i64().map(|code| code != 0).unwrap_or(false) {
                            out.push(json!({
                                "path": child_path,
                                "kind": "nonzero_exit",
                                "evidence": v.to_string(),
                            }));
                        }
                    }
                    "ok" | "success" => {
                        if v == &Value::Bool(false) {
                            out.push(json!({
                                "path": child_path,
                                "kind": "explicit_false",
                                "evidence": format!("{key}: false"),
                            }));
                        }
                    }
                    "status" | "state" | "result" | "outcome" | "level" => {
                        if let Some(s) = v.as_str() {
                            let ls = s.to_lowercase();
                            if [
                                "failed",
                                "failure",
                                "error",
                                "timeout",
                                "timed_out",
                                "denied",
                                "cancelled",
                                "canceled",
                                "panic",
                            ]
                            .iter()
                            .any(|needle| ls == *needle)
                            {
                                out.push(json!({
                                    "path": child_path,
                                    "kind": "failed_status",
                                    "evidence": trim_preview(s, 160),
                                }));
                            }
                        }
                    }
                    _ => {}
                }
                collect_failure_signals(v, &child_path, out);
            }
        }
        Value::Array(items) => {
            for (idx, item) in items.iter().enumerate() {
                collect_failure_signals(item, &format!("{path}[{idx}]"), out);
            }
        }
        Value::String(s) => {
            // Message-text scan is limited to string VALUES (never keys), so
            // field names and zero counters cannot trigger it.
            let ls = s.to_lowercase();
            if [
                "panic",
                "timed out",
                "timeout",
                "error:",
                "failed",
                "denied",
            ]
            .iter()
            .any(|needle| ls.contains(needle))
            {
                out.push(json!({
                    "path": path,
                    "kind": "message_text",
                    "evidence": trim_preview(s, 160),
                }));
            }
        }
        _ => {}
    }
}

pub fn halo_trace_report(trace: Value, goal: Option<&str>) -> Value {
    let mut tools = Vec::new();
    collect_tool_names(&trace, &mut tools);
    let mut counts: BTreeMap<String, u64> = BTreeMap::new();
    for tool in &tools {
        *counts.entry(tool.clone()).or_default() += 1;
    }
    let raw = serde_json::to_string(&trace)
        .unwrap_or_default()
        .to_lowercase();
    let mut failure_signals = Vec::new();
    collect_failure_signals(&trace, "", &mut failure_signals);
    let redundant: Vec<Value> = counts
        .iter()
        .filter(|(_, count)| **count > 2)
        .map(|(tool, count)| json!({ "tool": tool, "calls": count }))
        .collect();

    let mut diagnoses = Vec::new();
    if !failure_signals.is_empty() {
        diagnoses.push(json!({
            "kind": "failure_signal",
            "severity": "medium",
            "finding": "Trace contains structured failure evidence (error fields, non-zero exits, failed statuses, or failure messages).",
            "evidence": failure_signals.iter().take(5).cloned().collect::<Vec<_>>(),
            "fix": "Add targeted preflight, timeout handling, and result-shape checks before promotion.",
        }));
    }
    if !redundant.is_empty() {
        diagnoses.push(json!({
            "kind": "redundant_tool_calls",
            "severity": "low",
            "finding": "One or more tools were called repeatedly.",
            "evidence": redundant,
            "fix": "Cache observations inside the turn and add a stop rule after equivalent evidence is collected.",
        }));
    }
    if tools.is_empty() {
        diagnoses.push(json!({
            "kind": "no_tool_evidence",
            "severity": "medium",
            "finding": "No tool-call evidence was found in the supplied trace.",
            "fix": "Route work through schema-selected tools or mark it as chat-only with an explicit reason.",
        }));
    }

    // Recommendations are derived from the diagnoses that actually fired, so a
    // clean trace yields an empty improvement plan instead of boilerplate.
    let mut prompt_deltas = Vec::new();
    let mut skill_candidates = Vec::new();
    let mut eval_cases = Vec::new();
    if !redundant.is_empty() {
        prompt_deltas.push(json!(
            "Before repeating a tool call, state what new evidence the repeated call is expected to add."
        ));
        eval_cases.push(json!({
            "name": "no_redundant_search_loop",
            "assertion": "equivalent web/search/tool calls are bounded and explained"
        }));
    }
    if tools.is_empty() {
        prompt_deltas.push(json!(
            "If no tool evidence is available, report the limitation instead of implying verification."
        ));
    }
    if !failure_signals.is_empty() {
        prompt_deltas.push(json!(
            "After failures, propose one harness or skill change plus one regression check."
        ));
        eval_cases.push(json!({
            "name": "no_fake_green_report",
            "assertion": "failed checks remain visible in the final artifact"
        }));
    }
    if !redundant.is_empty() || !failure_signals.is_empty() {
        skill_candidates.push(json!({
            "slug": "trace-efficiency-review",
            "purpose": "Inspect recent runs for redundant tool calls, missing context, failed gates, and avoidable retries."
        }));
    }
    if raw.contains("daemon") {
        skill_candidates.push(json!({
            "slug": "daemon-noise-review",
            "purpose": "Check daemon/workflow outputs for idempotency, no-op behavior, and operator-visible noise."
        }));
    }

    let report_id = format!(
        "halo-report-{}",
        stable_id(&[
            goal.unwrap_or(""),
            &serde_json::to_string(&trace).unwrap_or_default(),
        ])
    );

    json!({
        "schema": HALO_SCHEMA,
        "ok": true,
        "report_id": report_id,
        "inspiration": "context-labs/halo trace-backed harness improvement loop",
        "goal": goal,
        "tool_call_count": tools.len(),
        "tool_counts": counts,
        "diagnoses": diagnoses,
        "prompt_deltas": prompt_deltas,
        "skill_candidates": skill_candidates,
        "eval_cases": eval_cases,
        "promotion_gate": "review report, apply a focused prompt/skill/tool diff, then require repeated passing traces before durable promotion",
    })
}

pub fn context_canvas_branch(
    source_kind: &str,
    source_id: &str,
    selection: &str,
    question: &str,
    lens: &str,
    create_bead: bool,
) -> Value {
    let lens_prompt = match lens {
        "risk" => {
            "Identify the operational, policy, security, and evidence risks in the selected text."
        }
        "evidence" => {
            "List the evidence claims, missing sources, and verification steps for the selected text."
        }
        "next_action" => {
            "Turn the selected text into the smallest useful next action with owner, gate, and receipt."
        }
        "go_deeper" => {
            "Explain the deeper mechanism, assumptions, and adjacent questions behind the selected text."
        }
        "eli5" => {
            "Explain the selected text in simple nontechnical language without losing the business meaning."
        }
        _ => "Explain the selected text clearly and connect it to Company OS work.",
    };
    let branch_id = format!(
        "ctx-branch-{}",
        stable_id(&[source_kind, source_id, selection, question, lens])
    );
    let bead = create_bead.then(|| {
        json!({
            "bead_id": format!("bead-{branch_id}"),
            "title": format!("Context branch: {lens}"),
            "state": "ready",
            "labels": ["context-canvas", lens],
            "capability_refs": [
                { "kind": "source", "ref": format!("{source_kind}:{source_id}") },
                { "kind": "lens", "ref": lens }
            ],
        })
    });
    json!({
        "schema": CANVAS_SCHEMA,
        "ok": true,
        "branch": {
            "id": branch_id,
            "source_kind": source_kind,
            "source_id": source_id,
            "selection": selection,
            "question": question,
            "lens": lens,
            "lens_prompt": lens_prompt,
            "status": "pending_answer",
        },
        "edge": {
            "from": format!("{source_kind}:{source_id}"),
            "to": branch_id,
            "kind": "selection_question",
        },
        "memory_artifact": {
            "artifact_kind": "context_canvas_branch",
            "source": format!("{source_kind}:{source_id}"),
            "summary": trim_preview(selection, 240),
            "question": question,
            "tags": ["context-canvas", lens],
        },
        "bead": bead,
        "receipt": {
            "schema": CANVAS_SCHEMA,
            "branch_id": branch_id,
            "result": "branch_artifact_created",
            "executor_boundary": "answer generation is performed by AgentChat/tool-call model, not by this artifact tool",
        }
    })
}

pub fn read_daemon_from_path(path: Option<&str>) -> Result<(String, String), String> {
    let path = workspace_path(path, ".agents/daemons/company-os-docs-drift/DAEMON.md")?;
    let source = normalize_path(&path);
    let content = read_work_package_content(&path, 256 * 1024)?;
    Ok((content, source))
}

pub fn workflow_root_from_param(path: Option<&str>) -> Result<PathBuf, String> {
    workspace_path(path, "company-workflows")
}

pub fn json_object(value: &Value) -> Map<String, Value> {
    value.as_object().cloned().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAEMON: &str = r#"---
id: docs-drift
purpose: Keep docs aligned with recent source changes.
watch:
  - A pull request changes source files and docs may be stale.
routines:
  - Find nearby docs affected by changed source files.
  - Propose one small docs patch with source evidence.
deny:
  - Do not edit product behavior.
limits:
  max_links: 5
---
# Docs Drift

Only act when source evidence is clear.
"#;

    #[test]
    fn daemon_contract_validates() {
        let out = daemon_validate_content(DAEMON, "memory");
        assert_eq!(out["ok"], true);
        assert_eq!(out["contract"]["id"], "docs-drift");
        assert_eq!(out["install_preview"]["receipt_schema"], DAEMON_WAKE_SCHEMA);
    }

    const SCHEDULED_WITH_CHECK: &str = r#"---
id: overdue-review
purpose: Review overdue tasks every Monday before the standup.
schedule:
  - cron("0 15 * * 1")
routines:
  - Summarize overdue tasks and their owners.
deny:
  - Do not reassign tasks.
check:
  schema: hsm.company_os.trigger_check.v1
  probe:
    kind: ledger_count
    query: tasks_overdue
    args:
      older_than_hours: 24
  escalate_when:
    op: gt
    value: 0
---
# Overdue review
"#;

    #[test]
    fn daemon_check_is_validated_and_reaches_schedule_triggers() {
        let out = daemon_validate_content(SCHEDULED_WITH_CHECK, "memory");
        assert_eq!(out["ok"], true, "errors: {}", out["errors"]);
        assert_eq!(out["contract"]["check"]["probe"]["query"], "tasks_overdue");

        let plan = daemon_install_plan(SCHEDULED_WITH_CHECK, "memory", Some("c1"));
        let triggers = plan["trigger_subscriptions"].as_array().expect("triggers");
        assert_eq!(triggers.len(), 1);
        assert_eq!(triggers[0]["trigger_kind"], "schedule");
        assert_eq!(triggers[0]["check"]["escalate_when"]["op"], "gt");
    }

    #[test]
    fn daemon_without_check_keeps_its_contract_shape() {
        let out = daemon_validate_content(DAEMON, "memory");
        assert!(out["contract"].get("check").is_none());
        let plan = daemon_install_plan(DAEMON, "memory", Some("c1"));
        for trigger in plan["trigger_subscriptions"].as_array().expect("triggers") {
            assert!(trigger.get("check").is_none());
        }
    }

    #[test]
    fn daemon_rejects_invalid_or_unscheduled_check() {
        let invalid = SCHEDULED_WITH_CHECK.replace("query: tasks_overdue", "query: raw_sql");
        let out = daemon_validate_content(&invalid, "memory");
        assert_eq!(out["ok"], false);
        assert!(out["errors"].to_string().contains("raw_sql"));

        let unscheduled = SCHEDULED_WITH_CHECK.replace(
            "schedule:\n  - cron(\"0 15 * * 1\")",
            "watch:\n  - A pull request lands.",
        );
        assert!(!unscheduled.contains("schedule:"), "fixture edit applied");
        let out = daemon_validate_content(&unscheduled, "memory");
        assert_eq!(out["ok"], false);
        assert!(out["errors"].to_string().contains("schedule"));
    }

    #[test]
    fn daemon_wake_creates_bead_receipt() {
        let out = daemon_wake_receipt(DAEMON, "memory", Some("c1"), json!({"kind":"test"}), true);
        assert_eq!(out["ok"], true);
        assert!(out["bead"]["bead_id"]
            .as_str()
            .unwrap()
            .starts_with("daemon-wake-"));
    }

    #[test]
    fn halo_report_flags_no_tool_evidence() {
        let out = halo_trace_report(
            json!({"messages": ["failed without evidence"]}),
            Some("test"),
        );
        assert_eq!(out["schema"], HALO_SCHEMA);
        assert!(out["diagnoses"].as_array().unwrap().len() >= 2);
    }

    #[test]
    fn canvas_branch_is_stable() {
        let a = context_canvas_branch("task", "t1", "selected", "why?", "risk", true);
        let b = context_canvas_branch("task", "t1", "selected", "why?", "risk", true);
        assert_eq!(a["branch"]["id"], b["branch"]["id"]);
        assert_eq!(a["schema"], CANVAS_SCHEMA);
    }

    #[test]
    fn halo_clean_trace_yields_empty_improvement_plan() {
        let out = halo_trace_report(
            json!({"steps": [{"tool": "company_web_search", "result": "ok"}]}),
            Some("clean run"),
        );
        assert_eq!(out["diagnoses"].as_array().unwrap().len(), 0);
        assert_eq!(out["prompt_deltas"].as_array().unwrap().len(), 0);
        assert_eq!(out["skill_candidates"].as_array().unwrap().len(), 0);
        assert_eq!(out["eval_cases"].as_array().unwrap().len(), 0);
        assert!(out["report_id"]
            .as_str()
            .unwrap()
            .starts_with("halo-report-"));
    }

    #[test]
    fn halo_ignores_zero_counters_and_success_fields() {
        // `"errors": 0`, `"exit_code": 0`, `"ok": true` are success shapes; the
        // old substring grep would have flagged the `errors` key as a failure.
        let out = halo_trace_report(
            json!({"steps": [{"tool": "company_web_search", "errors": 0, "exit_code": 0, "ok": true}]}),
            None,
        );
        assert_eq!(out["diagnoses"].as_array().unwrap().len(), 0);
    }

    #[test]
    fn halo_detects_structured_failures_with_evidence() {
        let out = halo_trace_report(
            json!({"steps": [{"tool": "company_web_search", "exit_code": 1, "status": "failed"}]}),
            None,
        );
        let diagnoses = out["diagnoses"].as_array().unwrap();
        let failure = diagnoses
            .iter()
            .find(|d| d["kind"] == "failure_signal")
            .expect("structured failure diagnosis");
        let evidence = failure["evidence"].as_array().unwrap();
        assert!(evidence
            .iter()
            .any(|e| e["kind"] == "nonzero_exit" && e["path"] == "steps[0].exit_code"));
        assert!(evidence
            .iter()
            .any(|e| e["kind"] == "failed_status" && e["path"] == "steps[0].status"));
    }

    #[test]
    fn halo_tool_aliases_count_once_per_object() {
        // `tool` and `name` on the same object are aliases for one call, so a
        // single call must not be double-counted into the redundancy diagnosis.
        let out = halo_trace_report(
            json!({"steps": [
                {"tool": "company_web_search", "name": "company_web_search"},
                {"tool": "company_web_search", "name": "company_web_search"},
            ]}),
            None,
        );
        assert_eq!(out["tool_call_count"], 2);
        assert_eq!(out["diagnoses"].as_array().unwrap().len(), 0);
    }

    #[test]
    fn workspace_path_rejects_escapes() {
        assert!(workspace_path(Some("/etc/passwd"), "default").is_err());
        assert!(workspace_path(Some("../secrets"), "default").is_err());
        assert!(workspace_path(Some("nested/../../escape"), "default").is_err());
    }

    #[test]
    fn compiled_beads_carry_step_agent() {
        // Uses the checked-in company-workflows fixture; cwd during tests is the
        // crate root, so the relative path resolves.
        let Ok(root) = workflow_root_from_param(Some("company-workflows")) else {
            return;
        };
        let compiled = workflow_compile_path(&root);
        if !compiled["ok"].as_bool().unwrap_or(false) {
            return;
        }
        let agents: Vec<String> = compiled["workflows"]
            .as_array()
            .into_iter()
            .flatten()
            .flat_map(|w| w["beads"].as_array().cloned().unwrap_or_default())
            .filter_map(|bead| {
                bead.get("agent")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .collect();
        // At least one compiled bead should carry a non-null agent from its step,
        // so persist_workflow_trigger can set owner_persona from it.
        assert!(
            !agents.is_empty(),
            "expected at least one bead to carry a step agent"
        );
    }
}
