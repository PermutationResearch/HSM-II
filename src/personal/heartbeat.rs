//! Heartbeat System - Scheduled checks and cron jobs
//!
//! Like Hermes' HEARTBEAT.md - periodic tasks that keep the agent aware.

use anyhow::{Context, Result};
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use tokio::time::interval;

use super::heartbeat_state::{ActionRunRecord, HeartbeatRunState};
use super::HeartbeatResult;
use crate::tools::{ToolCall, ToolRegistry};

struct ActionExecution {
    success: bool,
    message: String,
    call_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ScheduledToolCall {
    tool: String,
    parameters: serde_json::Map<String, serde_json::Value>,
}

/// Heartbeat system for periodic tasks
#[derive(Clone, Debug)]
pub struct Heartbeat {
    /// Last heartbeat time
    pub last_beat: DateTime<Utc>,
    /// Beat interval
    pub interval: Duration,
    /// Checklist items
    pub checklist: Vec<CheckItem>,
    /// Cron jobs
    pub cron_jobs: Vec<CronJob>,
    /// Higher-level maintenance routines
    pub routines: Vec<Routine>,
}

impl Heartbeat {
    /// Load from HEARTBEAT.md
    pub async fn load(base_path: &Path) -> Result<Self> {
        let heartbeat_path = base_path.join("HEARTBEAT.md");

        let mut heartbeat = if heartbeat_path.exists() {
            let content = tokio::fs::read_to_string(&heartbeat_path).await?;
            Self::parse(&content)?
        } else {
            let mut heartbeat = Self::default();
            if super::ops_config::resolve_ops_config_path(base_path).is_file() {
                heartbeat.checklist.insert(0, CheckItem::ReviewTasks);
            }
            heartbeat
        };
        let state = HeartbeatRunState::load(base_path)?;
        if let Some(last_beat) = state.last_beat {
            heartbeat.last_beat = last_beat;
        }
        for job in &mut heartbeat.cron_jobs {
            if let Some(record) = state.actions.get(&format!("job:{}", job.name)) {
                job.last_run = record.last_success;
            }
        }
        for routine in &mut heartbeat.routines {
            if let Some(record) = state.actions.get(&format!("routine:{}", routine.name)) {
                routine.last_run = record.last_success;
            }
        }
        Ok(heartbeat)
    }

    /// Parse HEARTBEAT.md
    pub fn parse(content: &str) -> Result<Self> {
        let mut checklist = Vec::new();
        let mut cron_jobs = Vec::new();
        let mut routines = Vec::new();
        let mut last_beat = Utc::now();

        // Simple parsing - production would be more robust
        for line in content.lines() {
            let trimmed = line.trim();

            // Parse checklist items
            if trimmed.starts_with("- [ ]") || trimmed.starts_with("- [x]") {
                let item_text = trimmed[5..].trim();
                if let Some(item) = CheckItem::from_text(item_text) {
                    checklist.push(item);
                }
            }

            if let Some(job) = trimmed.strip_prefix("- job: ") {
                if job.starts_with('{') {
                    cron_jobs.push(serde_json::from_str::<CronJob>(job)?);
                } else {
                    let parts: Vec<&str> = job.splitn(3, '|').map(str::trim).collect();
                    if parts.len() != 3 {
                        anyhow::bail!("heartbeat job must be 'name | schedule | tool-call JSON'");
                    }
                    let (task, enabled) = match parts[2].strip_suffix(" | disabled") {
                        Some(task) => (task.trim(), false),
                        None => (parts[2], true),
                    };
                    let schedule = match parse_cron(parts[1]) {
                        Ok(schedule) => schedule,
                        Err(_) if !enabled => CronSchedule {
                            raw: parts[1].to_string(),
                            interval: Duration::days(1),
                        },
                        Err(error) => return Err(error),
                    };
                    cron_jobs.push(CronJob {
                        name: parts[0].to_string(),
                        schedule,
                        task: task.to_string(),
                        last_run: None,
                        enabled,
                    });
                }
                continue;
            }

            // Older HEARTBEAT.md files displayed jobs but did not persist their
            // task or run state. Recover what is present and disable incomplete
            // or unsupported entries instead of silently dropping them.
            if let Some(job) = trimmed.strip_prefix("- **") {
                if let Some((name, rest)) = job.split_once("**: `") {
                    if let Some((schedule, tail)) = rest.split_once('`') {
                        let task = tail.trim().strip_prefix("- ").unwrap_or("").trim();
                        let parsed = parse_cron(schedule);
                        let enabled = parsed.is_ok()
                            && valid_scheduled_task(task)
                            && !task.ends_with("(disabled)");
                        cron_jobs.push(CronJob {
                            name: name.to_string(),
                            schedule: parsed.unwrap_or(CronSchedule {
                                raw: schedule.to_string(),
                                interval: Duration::days(1),
                            }),
                            task: task.trim_end_matches("(disabled)").trim().to_string(),
                            last_run: None,
                            enabled,
                        });
                    }
                }
                continue;
            }

            if let Some(routine) = trimmed.strip_prefix("- routine-json: ") {
                routines.push(serde_json::from_str::<Routine>(routine)?);
                continue;
            }

            if let Some(body) = trimmed.strip_prefix("- routine:") {
                let parts: Vec<&str> = body.split('|').map(|part| part.trim()).collect();
                if parts.len() >= 3 {
                    let trigger = parse_routine_trigger(parts[1]);
                    let action = RoutineAction::from_text(parts[2]);
                    routines.push(Routine {
                        id: parts
                            .iter()
                            .skip(3)
                            .find_map(|part| part.strip_prefix("id="))
                            .map(str::to_string)
                            .unwrap_or_else(|| format!("routine-{}", routines.len())),
                        name: parts[0].to_string(),
                        trigger,
                        action,
                        last_run: None,
                        enabled: !parts.iter().skip(3).any(|part| *part == "disabled")
                            && !parts[2].ends_with("(disabled)"),
                    });
                }
            }

            if let Some(raw) = trimmed.strip_prefix("Last run: ") {
                if let Ok(parsed) = DateTime::parse_from_rfc3339(raw) {
                    last_beat = parsed.with_timezone(&Utc);
                }
            }
        }

        let heartbeat = Self {
            last_beat,
            interval: Duration::minutes(30),
            checklist,
            cron_jobs,
            routines,
        };
        let mut names = std::collections::HashSet::new();
        for job in &heartbeat.cron_jobs {
            if job.name.trim().is_empty() || !names.insert(job.name.as_str()) {
                anyhow::bail!("heartbeat jobs need unique non-empty names");
            }
        }
        names.clear();
        for routine in &heartbeat.routines {
            if routine.name.trim().is_empty() || !names.insert(routine.name.as_str()) {
                anyhow::bail!("heartbeat routines need unique non-empty names");
            }
        }
        Ok(heartbeat)
    }

    /// Execute heartbeat tick
    pub async fn tick(&mut self, base_path: &Path) -> Result<Vec<HeartbeatResult>> {
        self.tick_inner(base_path, None).await
    }

    /// Execute a tick with the personal agent's governed tool registry.
    pub async fn tick_with_registry(
        &mut self,
        base_path: &Path,
        registry: &mut ToolRegistry,
    ) -> Result<Vec<HeartbeatResult>> {
        self.tick_inner(base_path, Some(registry)).await
    }

    async fn tick_inner(
        &mut self,
        base_path: &Path,
        mut registry: Option<&mut ToolRegistry>,
    ) -> Result<Vec<HeartbeatResult>> {
        let mut results = Vec::new();
        let state_path = HeartbeatRunState::path(base_path);
        if let Some(parent) = state_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        #[cfg(unix)]
        let state_guard = crate::tools::file_revision::PublicationGuard::acquire(&state_path)
            .map_err(anyhow::Error::new)?;
        let mut run_state = HeartbeatRunState::load(base_path)?;
        for job in &mut self.cron_jobs {
            if let Some(record) = run_state.actions.get(&format!("job:{}", job.name)) {
                job.last_run = record.last_success;
            }
            if let Some(last_run) = job.last_run {
                run_state
                    .actions
                    .entry(format!("job:{}", job.name))
                    .or_insert(ActionRunRecord {
                        attempted_at: last_run,
                        last_success: Some(last_run),
                        success: true,
                        tool_call_id: None,
                        summary: "migrated from HEARTBEAT.md".to_string(),
                    });
            }
        }
        for routine in &mut self.routines {
            if let Some(record) = run_state.actions.get(&format!("routine:{}", routine.name)) {
                routine.last_run = record.last_success;
            }
            if let Some(last_run) = routine.last_run {
                run_state
                    .actions
                    .entry(format!("routine:{}", routine.name))
                    .or_insert(ActionRunRecord {
                        attempted_at: last_run,
                        last_success: Some(last_run),
                        success: true,
                        tool_call_id: None,
                        summary: "migrated from HEARTBEAT.md".to_string(),
                    });
            }
        }

        tracing::info!("Running heartbeat...");
        match super::kb_manifest::load_kb_manifest_report(base_path) {
            Ok(Some(report)) => {
                let ok = report.missing_files.is_empty();
                let mut message = report.status_line();
                if !ok {
                    message.push_str(&format!("; missing={}", report.missing_files.join(", ")));
                }
                tracing::info!("{}", message);
                results.push(HeartbeatResult {
                    action: "KB Manifest".to_string(),
                    success: ok,
                    message,
                });
            }
            Ok(None) => {}
            Err(e) => {
                results.push(HeartbeatResult {
                    action: "KB Manifest".to_string(),
                    success: false,
                    message: format!("kb manifest load failed: {}", e),
                });
            }
        }

        // Run checklist items
        for item in &self.checklist {
            let action = format!("{:?}", item);
            let outcome = self.execute_check(item, base_path).await;
            let summary = outcome
                .as_ref()
                .map_or_else(|error| error.to_string(), Clone::clone);
            run_state.record(format!("check:{action}"), outcome.is_ok(), None, &summary);
            match outcome {
                Ok(msg) => results.push(HeartbeatResult {
                    action: action.clone(),
                    success: true,
                    message: msg,
                }),
                Err(e) => results.push(HeartbeatResult {
                    action,
                    success: false,
                    message: e.to_string(),
                }),
            }
        }

        // Run due cron jobs
        // Collect jobs that need to run with their data
        let jobs_to_run: Vec<(String, String)> = self
            .cron_jobs
            .iter()
            .filter(|job| job.should_run())
            .map(|job| (job.name.clone(), job.task.clone()))
            .collect();

        // Execute each job
        for (name, task) in jobs_to_run {
            let outcome = self
                .execute_cron(&name, &task, registry.as_deref_mut())
                .await;
            run_state.record(
                format!("job:{name}"),
                outcome.success,
                outcome.call_id.clone(),
                &outcome.message,
            );
            results.push(HeartbeatResult {
                action: format!("Cron: {name}"),
                success: outcome.success,
                message: outcome.message,
            });
            if outcome.success {
                if let Some(job) = self.cron_jobs.iter_mut().find(|j| j.name == name) {
                    job.last_run = Some(Utc::now());
                }
            }
        }

        let due_routines: Vec<String> = self
            .routines
            .iter()
            .filter(|routine| routine.should_run())
            .map(|routine| routine.id.clone())
            .collect();
        for routine_id in due_routines {
            if let Some(idx) = self
                .routines
                .iter()
                .position(|routine| routine.id == routine_id)
            {
                let routine = self.routines[idx].clone();
                let outcome = self.execute_routine(&routine, base_path).await;
                let completed = outcome.is_ok();
                let summary = outcome
                    .as_ref()
                    .map_or_else(|error| error.to_string(), Clone::clone);
                run_state.record(
                    format!("routine:{}", routine.name),
                    completed,
                    None,
                    &summary,
                );
                match outcome {
                    Ok(msg) => results.push(HeartbeatResult {
                        action: format!("Routine: {}", routine.name),
                        success: true,
                        message: msg,
                    }),
                    Err(e) => results.push(HeartbeatResult {
                        action: format!("Routine: {}", routine.name),
                        success: false,
                        message: e.to_string(),
                    }),
                }
                if completed {
                    self.routines[idx].last_run = Some(Utc::now());
                }
            }
        }

        self.last_beat = Utc::now();

        run_state.last_beat = Some(self.last_beat);
        #[cfg(unix)]
        state_guard.verify_path().map_err(anyhow::Error::new)?;
        run_state.save(base_path)?;
        migrate_inline_run_state(base_path)?;

        Ok(results)
    }

    /// Execute a checklist item
    async fn execute_check(&self, item: &CheckItem, base_path: &Path) -> Result<String> {
        match item {
            CheckItem::RunCron => Ok("Scheduled jobs are evaluated separately".to_string()),
            CheckItem::ReviewTasks => review_tasks(base_path),
            _ => anyhow::bail!("heartbeat check {item:?} has no executor"),
        }
    }

    /// Execute a structured tool call through the agent's governed registry.
    async fn execute_cron(
        &self,
        name: &str,
        task: &str,
        registry: Option<&mut ToolRegistry>,
    ) -> ActionExecution {
        let Some(registry) = registry else {
            return ActionExecution {
                success: false,
                message: format!("scheduled job {name} has no governed tool registry"),
                call_id: None,
            };
        };
        let spec: ScheduledToolCall = match serde_json::from_str::<ScheduledToolCall>(task) {
            Ok(spec) if !spec.tool.trim().is_empty() => spec,
            _ => {
                return ActionExecution {
                    success: false,
                    message: format!(
                        "scheduled job {name} requires {{\"tool\":...,\"parameters\":{{...}}}}"
                    ),
                    call_id: None,
                }
            }
        };
        let call_id = uuid::Uuid::new_v4().to_string();
        let result = registry
            .execute(ToolCall {
                name: spec.tool.clone(),
                parameters: serde_json::Value::Object(spec.parameters),
                call_id: call_id.clone(),
                harness_run: None,
                idempotency_key: None,
            })
            .await;
        let (success, _) = result.output.completion_telemetry();
        let message = if success {
            format!("tool {} completed (call {call_id})", spec.tool)
        } else {
            let reason = result
                .output
                .error
                .as_deref()
                .unwrap_or("tool execution failed");
            let redacted = crate::harness::redact_secrets(reason);
            format!(
                "tool {} failed (call {call_id}): {}",
                spec.tool,
                redacted.chars().take(200).collect::<String>()
            )
        };
        ActionExecution {
            success,
            message,
            call_id: Some(call_id),
        }
    }

    async fn execute_routine(&self, routine: &Routine, base_path: &Path) -> Result<String> {
        match &routine.action {
            RoutineAction::ReviewTasks => review_tasks(base_path),
            _ => anyhow::bail!("routine {} has no executor", routine.name),
        }
    }

    /// Add a new cron job
    pub fn schedule(
        &mut self,
        name: impl Into<String>,
        schedule: &str,
        task: impl Into<String>,
    ) -> Result<()> {
        let name = name.into();
        let task = task.into();
        if name.trim().is_empty() || name.contains('|') || name.contains('\n') {
            anyhow::bail!("heartbeat job name must be non-empty and contain no pipe or newline");
        }
        if self.cron_jobs.iter().any(|job| job.name == name) {
            anyhow::bail!("heartbeat job name already exists: {name}");
        }
        if !valid_scheduled_task(&task) {
            anyhow::bail!("heartbeat task must be structured tool-call JSON with a non-empty tool");
        }
        let cron = parse_cron(schedule)?;

        self.cron_jobs.push(CronJob {
            name,
            schedule: cron,
            task,
            last_run: None,
            enabled: true,
        });

        Ok(())
    }

    pub fn install_memory_maintenance_routines(&mut self) {
        if self.routines.is_empty() {
            self.routines.push(Routine {
                id: "routine-promise-summary".to_string(),
                name: "Promise Summary".to_string(),
                trigger: RoutineTrigger::IntervalMinutes(60),
                action: RoutineAction::SummarizePromises,
                last_run: None,
                enabled: true,
            });
            self.routines.push(Routine {
                id: "routine-delegation-audit".to_string(),
                name: "Delegation Audit".to_string(),
                trigger: RoutineTrigger::IntervalMinutes(30),
                action: RoutineAction::AuditDelegations,
                last_run: None,
                enabled: true,
            });
            self.routines.push(Routine {
                id: "routine-memory-compress".to_string(),
                name: "Memory Compression".to_string(),
                trigger: RoutineTrigger::IntervalMinutes(24 * 60),
                action: RoutineAction::CompressMemory,
                last_run: None,
                enabled: true,
            });
        }
    }

    /// Save human-edited schedule configuration to HEARTBEAT.md.
    pub async fn save(&self, base_path: &Path) -> Result<()> {
        let content = self.to_markdown();
        crate::write_atomic(&base_path.join("HEARTBEAT.md"), content.as_bytes())?;
        Ok(())
    }

    /// Convert to markdown
    pub fn to_markdown(&self) -> String {
        let mut md = String::new();

        md.push_str("# Heartbeat\n\n");
        md.push_str("*Periodic checks and scheduled tasks*\n\n");

        md.push_str("## Checklist\n\n");
        for item in &self.checklist {
            md.push_str(&format!("- [ ] {:?}\n", item));
        }
        md.push('\n');

        if !self.cron_jobs.is_empty() {
            md.push_str("## Scheduled Jobs\n\n");
            for job in &self.cron_jobs {
                md.push_str(&format_job_config(job));
                md.push('\n');
            }
        }

        if !self.routines.is_empty() {
            md.push_str("\n## Routines\n\n");
            for routine in &self.routines {
                md.push_str(&format_routine_config(routine));
                md.push('\n');
            }
        }

        md
    }

    /// Run heartbeat loop (for daemon mode)
    pub async fn run_loop(mut self, base_path: PathBuf) {
        let mut ticker = interval(tokio::time::Duration::from_secs(1800)); // 30 min
        let mut registry = ToolRegistry::new();
        registry.set_audit_trail(Some(super::task_trail::TaskTrail::from_home(&base_path)));
        crate::tools::register_all_tools(&mut registry);

        loop {
            ticker.tick().await;

            match self.tick_with_registry(&base_path, &mut registry).await {
                Ok(results) => {
                    for failure in results.iter().filter(|result| !result.success) {
                        tracing::warn!(action = %failure.action, error = %failure.message, "Heartbeat action failed");
                    }
                }
                Err(e) => tracing::error!("Heartbeat error: {}", e),
            }
        }
    }
}

impl Default for Heartbeat {
    fn default() -> Self {
        Self {
            last_beat: Utc::now(),
            interval: Duration::minutes(30),
            checklist: vec![CheckItem::RunCron],
            cron_jobs: Vec::new(),
            routines: Vec::new(),
        }
    }
}

/// A checklist item
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum CheckItem {
    CheckEmail,
    ReviewTasks,
    SyncFederation,
    RunCron,
    CompressMemory,
    Custom(String),
}

impl CheckItem {
    /// Parse from text
    pub fn from_text(text: &str) -> Option<Self> {
        let lower = text.to_lowercase();

        if lower.contains("email") {
            Some(Self::CheckEmail)
        } else if lower.contains("task") {
            Some(Self::ReviewTasks)
        } else if lower.contains("sync") || lower.contains("federation") {
            Some(Self::SyncFederation)
        } else if lower.contains("cron") {
            Some(Self::RunCron)
        } else if lower.contains("compress") || lower.contains("memory") {
            Some(Self::CompressMemory)
        } else {
            Some(Self::Custom(text.to_string()))
        }
    }
}

/// A cron job
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CronJob {
    pub name: String,
    pub schedule: CronSchedule,
    pub task: String,
    pub last_run: Option<DateTime<Utc>>,
    pub enabled: bool,
}

impl CronJob {
    /// Check if job should run now
    pub fn should_run(&self) -> bool {
        if !self.enabled {
            return false;
        }

        if let Some(last) = self.last_run {
            // Simple interval check - production would use proper cron parsing
            let elapsed = Utc::now() - last;
            elapsed >= self.schedule.interval
        } else {
            true // Never run, so run now
        }
    }
}

/// Cron schedule
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CronSchedule {
    /// Raw cron expression
    pub raw: String,
    /// Parsed interval (simplified)
    pub interval: Duration,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Routine {
    pub id: String,
    pub name: String,
    pub trigger: RoutineTrigger,
    pub action: RoutineAction,
    pub last_run: Option<DateTime<Utc>>,
    pub enabled: bool,
}

impl Routine {
    pub fn should_run(&self) -> bool {
        if !self.enabled {
            return false;
        }
        match self.trigger {
            RoutineTrigger::OnHeartbeat => true,
            RoutineTrigger::IntervalMinutes(minutes) => {
                if let Some(last_run) = self.last_run {
                    Utc::now() - last_run >= Duration::minutes(minutes as i64)
                } else {
                    true
                }
            }
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum RoutineTrigger {
    OnHeartbeat,
    IntervalMinutes(u64),
}

impl RoutineTrigger {
    pub fn to_text(&self) -> String {
        match self {
            Self::OnHeartbeat => "heartbeat".to_string(),
            Self::IntervalMinutes(minutes) => format!("every-{}m", minutes),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum RoutineAction {
    SummarizePromises,
    AuditDelegations,
    CompressMemory,
    SyncFederation,
    ReviewTasks,
    Custom(String),
}

impl RoutineAction {
    pub fn from_text(text: &str) -> Self {
        let lower = text.to_ascii_lowercase();
        if lower.contains("promise") {
            Self::SummarizePromises
        } else if lower.contains("delegation") || lower.contains("audit") {
            Self::AuditDelegations
        } else if lower.contains("compress") || lower.contains("memory") {
            Self::CompressMemory
        } else if lower.contains("sync") || lower.contains("federation") {
            Self::SyncFederation
        } else if lower.contains("review") || lower.contains("task") {
            Self::ReviewTasks
        } else {
            Self::Custom(text.to_string())
        }
    }

    pub fn to_text(&self) -> String {
        match self {
            Self::SummarizePromises => "summarize-promises".to_string(),
            Self::AuditDelegations => "audit-delegations".to_string(),
            Self::CompressMemory => "compress-memory".to_string(),
            Self::SyncFederation => "sync-federation".to_string(),
            Self::ReviewTasks => "review-tasks".to_string(),
            Self::Custom(name) => name.clone(),
        }
    }
}

fn review_tasks(base_path: &Path) -> Result<String> {
    let path = super::ops_config::resolve_ops_config_path(base_path);
    let config = super::ops_config::load_ops_config(&path)?;
    config.validate()?;
    let open: Vec<_> = config
        .tickets
        .iter()
        .filter(|ticket| {
            !matches!(
                ticket.state.trim().to_ascii_lowercase().as_str(),
                "done" | "completed" | "closed" | "cancelled" | "canceled"
            )
        })
        .collect();
    let examples = open
        .iter()
        .take(5)
        .map(|ticket| ticket.id.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    Ok(format!(
        "Reviewed {} tickets in {}: {} open{}",
        config.tickets.len(),
        path.display(),
        open.len(),
        if examples.is_empty() {
            String::new()
        } else {
            format!(" ({examples})")
        }
    ))
}

fn format_job_config(job: &CronJob) -> String {
    format!(
        "- job: {} | {} | {}{}",
        job.name,
        job.schedule.raw,
        job.task,
        if job.enabled { "" } else { " | disabled" }
    )
}

fn valid_scheduled_task(task: &str) -> bool {
    serde_json::from_str::<ScheduledToolCall>(task).is_ok_and(|spec| !spec.tool.trim().is_empty())
}

fn format_routine_config(routine: &Routine) -> String {
    format!(
        "- routine: {} | {} | {} | id={}{}",
        routine.name,
        routine.trigger.to_text(),
        routine.action.to_text(),
        routine.id,
        if routine.enabled { "" } else { " | disabled" }
    )
}

fn migrate_inline_run_state(base_path: &Path) -> Result<()> {
    let path = base_path.join("HEARTBEAT.md");
    let content = match std::fs::read_to_string(&path) {
        Ok(content) => content,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error).with_context(|| format!("read {}", path.display())),
    };
    let mut changed = false;
    let mut output = String::new();
    for line in content.lines() {
        let trimmed = line.trim();
        if let Some(json) = trimmed.strip_prefix("- job: {") {
            let mut job: CronJob = serde_json::from_str(&format!("{{{json}"))?;
            if parse_cron(&job.schedule.raw).is_err() || !valid_scheduled_task(&job.task) {
                job.enabled = false;
            }
            output.push_str(&format_job_config(&job));
            changed = true;
        } else if let Some(json) = trimmed.strip_prefix("- routine-json: ") {
            let routine: Routine = serde_json::from_str(json)?;
            output.push_str(&format_routine_config(&routine));
            changed = true;
        } else if trimmed.starts_with("Last run: ") {
            changed = true;
            continue;
        } else {
            output.push_str(line);
        }
        output.push('\n');
    }
    if changed {
        crate::write_atomic(&path, output.as_bytes())
            .with_context(|| format!("migrate heartbeat config {}", path.display()))?;
    }
    Ok(())
}

/// Parse cron expression (simplified)
fn parse_cron(expr: &str) -> Result<CronSchedule> {
    // Simplified parsing - production would use a real cron library
    // "daily" = 24 hours
    // "hourly" = 1 hour
    // "30min" = 30 minutes

    let interval = if expr == "daily" || expr == "@daily" {
        Duration::days(1)
    } else if expr == "hourly" || expr == "@hourly" {
        Duration::hours(1)
    } else if expr.ends_with("min") {
        let mins: i64 = expr.trim_end_matches("min").parse()?;
        Duration::minutes(mins)
    } else if expr.ends_with("h") {
        let hours: i64 = expr.trim_end_matches("h").parse()?;
        Duration::hours(hours)
    } else if expr == "weekly" || expr == "@weekly" {
        Duration::weeks(1)
    } else {
        anyhow::bail!("unsupported heartbeat schedule: {expr}")
    };

    if interval <= Duration::zero() {
        anyhow::bail!("heartbeat schedule must have a positive interval: {expr}");
    }

    Ok(CronSchedule {
        raw: expr.to_string(),
        interval,
    })
}

fn parse_routine_trigger(expr: &str) -> RoutineTrigger {
    if expr.eq_ignore_ascii_case("heartbeat") {
        RoutineTrigger::OnHeartbeat
    } else if let Some(raw) = expr.strip_prefix("every-") {
        let minutes = raw.trim_end_matches('m').parse::<u64>().unwrap_or(60);
        RoutineTrigger::IntervalMinutes(minutes)
    } else {
        RoutineTrigger::IntervalMinutes(60)
    }
}

/// Template for new HEARTBEAT.md
pub const HEARTBEAT_TEMPLATE: &str = r#"# Heartbeat

*Periodic checks and scheduled tasks*

## Checklist

- [ ] Run pending cron jobs
- [ ] Review active tasks

Review active tasks reads `config/operations.yaml` tickets.

## Scheduled Jobs

Jobs use a structured tool call. The personal agent applies its normal tool permissions and approvals.

<!-- - job: Snapshot | daily | {"tool":"read_file","parameters":{"path":"config/operations.yaml"}} -->
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_heartbeat_contains_only_supported_actions() {
        let heartbeat = Heartbeat::default();
        assert!(heartbeat.routines.is_empty());
        assert!(matches!(
            heartbeat.checklist.as_slice(),
            [CheckItem::RunCron]
        ));
    }

    #[test]
    fn markdown_roundtrip_preserves_routines() {
        let mut heartbeat = Heartbeat::default();
        heartbeat.install_memory_maintenance_routines();
        let parsed = Heartbeat::parse(&heartbeat.to_markdown()).expect("markdown should parse");
        assert!(parsed
            .routines
            .iter()
            .any(|routine| matches!(routine.action, RoutineAction::AuditDelegations)));
        assert_eq!(parsed.routines[0].id, heartbeat.routines[0].id);
    }

    #[test]
    fn markdown_schedule_omits_runtime_state() {
        let mut heartbeat = Heartbeat::default();
        heartbeat
            .schedule(
                "Snapshot",
                "hourly",
                r#"{"tool":"read_file","parameters":{"path":"tasks/todo.md"}}"#,
            )
            .expect("valid structured job");
        heartbeat.cron_jobs[0].last_run = Some(Utc::now());

        let markdown = heartbeat.to_markdown();
        assert!(
            !markdown.contains("last_run"),
            "run state leaked into editable config"
        );
        let parsed = Heartbeat::parse(&markdown).expect("schedule should parse");
        assert_eq!(parsed.cron_jobs[0].task, heartbeat.cron_jobs[0].task);
        assert!(parsed.cron_jobs[0].last_run.is_none());
    }

    #[tokio::test]
    async fn tick_migrates_legacy_state_without_erasing_custom_prose() {
        let home = tempfile::tempdir().expect("temporary home");
        let old_run = Utc::now() - Duration::minutes(10);
        let legacy_job = CronJob {
            name: "Snapshot".to_string(),
            schedule: parse_cron("hourly").expect("hourly schedule"),
            task: "read tasks".to_string(),
            last_run: Some(old_run),
            enabled: false,
        };
        let legacy = format!(
            "# Heartbeat\n\nOperator note: keep this text.\n\n- job: {}\n\nLast run: {}\n",
            serde_json::to_string(&legacy_job).expect("serialize legacy job"),
            old_run.to_rfc3339()
        );
        std::fs::write(home.path().join("HEARTBEAT.md"), legacy).expect("legacy config");

        let mut heartbeat = Heartbeat::load(home.path())
            .await
            .expect("load legacy config");
        heartbeat.tick(home.path()).await.expect("tick");

        let config = std::fs::read_to_string(home.path().join("HEARTBEAT.md")).expect("config");
        assert!(config.contains("Operator note: keep this text."));
        assert!(!config.contains("last_run"));
        assert!(config.contains("- job: Snapshot | hourly | read tasks | disabled"));
        let state = HeartbeatRunState::load(home.path()).expect("run state");
        assert_eq!(
            state
                .actions
                .get("job:Snapshot")
                .and_then(|record| record.last_success),
            Some(old_run)
        );
    }

    #[test]
    fn task_review_reports_configured_ticket_state() {
        let home = tempfile::tempdir().expect("temporary home");
        let config_dir = home.path().join("config");
        std::fs::create_dir_all(&config_dir).expect("config dir");
        std::fs::write(
            config_dir.join("operations.yaml"),
            "schema_version: 1\ncompany_id: example\ntickets:\n  - id: open-1\n    title: Open task\n    state: in_progress\n  - id: done-1\n    title: Done task\n    state: done\n",
        )
        .expect("operations config");

        let report = review_tasks(home.path()).expect("task review");
        assert!(report.contains("2 tickets"));
        assert!(report.contains("1 open (open-1)"));
    }
}
