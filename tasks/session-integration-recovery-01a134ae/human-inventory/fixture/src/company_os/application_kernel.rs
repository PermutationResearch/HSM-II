//! Executable application definitions in the existing token-scoped state store.
//! No filesystem, network, provider, or arbitrary code execution is available.

use company_os_core::application_functions::{execute, migrate_state, validate, Expr, Program};
use company_os_core::application_models::{validate_schema_update, validate_state};
use hsm_api_contract::extension::CapabilityToken;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

use super::application_workflows::{self, Event, RecordTrigger, Schedule, WorkflowState};
use super::extension_host_dispatch::{
    dispatch_state_get_with_token, dispatch_state_put_cas_with_token,
};
use super::extension_trust::CapabilityTokenContext;

const WORLD_SCHEMA: &str = "hsm.company_os.application_world.v1";
const MAX_REVISIONS: usize = 32;

#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum ApplicationAction {
    Inspect,
    Event {
        event: Event,
    },
    Schedule {
        schedule: Schedule,
    },
    Tick,
    Trigger {
        trigger: RecordTrigger,
    },
    RemoveTrigger {
        id: String,
    },
    Install {
        program: Program,
        #[serde(default)]
        initial_state: Option<Value>,
        checks: Vec<ApplicationCheck>,
        #[serde(default)]
        migration: Option<Expr>,
    },
    Preview {
        #[serde(default)]
        initial_state: Option<Value>,
        program: Program,
        checks: Vec<ApplicationCheck>,
        #[serde(default)]
        migration: Option<Expr>,
    },
    Checkpoint {
        name: String,
    },
    Restore {
        name: String,
    },
    Fork {
        target_application_id: String,
    },
    Call {
        function: String,
        input: Value,
    },
    Rollback,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApplicationCheck {
    function: String,
    input: Value,
    state: Value,
    expected_output: Value,
    expected_state: Value,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Revision {
    program: Program,
    predecessor: Option<usize>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct World {
    schema: String,
    revisions: Vec<Revision>,
    active: usize,
    state: Value,
    #[serde(default)]
    checkpoints: Vec<Checkpoint>,
    #[serde(default)]
    workflows: WorkflowState,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Checkpoint {
    name: String,
    revision: usize,
    state: Value,
    #[serde(default)]
    workflows: WorkflowState,
}

impl World {
    fn validate(&self) -> Result<(), String> {
        if self.schema != WORLD_SCHEMA
            || self.revisions.is_empty()
            || self.revisions.len() > MAX_REVISIONS
            || self.active >= self.revisions.len()
        {
            return Err("invalid stored application world".into());
        }
        for (index, revision) in self.revisions.iter().enumerate() {
            if revision
                .predecessor
                .is_some_and(|previous| previous >= index)
            {
                return Err("invalid stored application predecessor".into());
            }
            validate(&revision.program)?;
        }
        validate_state(&self.revisions[self.active].program, &self.state)?;
        application_workflows::validate_workflows(
            &self.revisions[self.active].program,
            &self.workflows,
        )?;
        if self.checkpoints.len() > 4
            || self
                .checkpoints
                .iter()
                .any(|item| item.revision >= self.revisions.len())
        {
            return Err("invalid application checkpoints".into());
        }
        Ok(())
    }
}

fn candidate_state(
    program: &Program,
    previous: Option<&World>,
    initial: Option<Value>,
    migration: Option<&Expr>,
) -> Result<Value, String> {
    if previous.is_some() && initial.is_some() {
        return Err("initial_state is creation-only".into());
    }
    let state = previous
        .map(|world| world.state.clone())
        .unwrap_or_else(|| initial.unwrap_or(Value::Null));
    if let Some(expression) = migration {
        migrate_state(program, expression, &state)
    } else {
        if let Some(world) = previous {
            validate_schema_update(&world.revisions[world.active].program, program)?;
        }
        validate_state(program, &state)?;
        Ok(state)
    }
}

fn check_candidate(program: &Program, checks: &[ApplicationCheck]) -> Result<(), String> {
    validate(program)?;
    if checks.is_empty() || checks.len() > 128 {
        return Err("installation requires 1..128 outcome checks".into());
    }
    for name in program.functions.keys() {
        if !checks.iter().any(|check| &check.function == name) {
            return Err(format!("missing outcome check for function {name}"));
        }
    }
    for check in checks {
        let (output, state) = execute(program, &check.function, &check.input, &check.state)?;
        if output != check.expected_output || state != check.expected_state {
            return Err(format!(
                "candidate outcome check failed for {}",
                check.function
            ));
        }
    }
    Ok(())
}

/// All accepted mutations atomically persist code, active revision, state and a
/// state-store governance receipt. Failed evaluation never publishes partial state.
pub async fn dispatch(
    pool: &PgPool,
    context: CapabilityTokenContext,
    extension_row_id: Uuid,
    token: &CapabilityToken,
    namespace: &str,
    application_id: &str,
    expected_version: Option<i64>,
    action: ApplicationAction,
) -> Result<Value, String> {
    let result = dispatch_inner(
        pool,
        context,
        extension_row_id,
        token,
        namespace,
        application_id,
        expected_version,
        action,
    )
    .await;
    if result.is_err() {
        // Persist the refusal outside a rolled-back state transaction. No input,
        // program, application data, or token material is copied into the receipt.
        if let Some(task_id) = context.task_id {
            super::execution_log::append_fire_and_forget(pool, task_id, context.company_id,
                "dispatch_refused", "company-os-admission",
                json!({"reason_code":"extension_application_refused","runtime_surface":"application_kernel"})).await;
        } else {
            let _ = sqlx::query("INSERT INTO governance_events(company_id,actor,action,subject_type,subject_id,payload) VALUES($1,$2,'extension_application_refused','company_extension',$3,$4)")
            .bind(context.company_id).bind(context.principal_id.to_string())
            .bind(extension_row_id.to_string())
            .bind(sqlx::types::Json(json!({"reason_code":"extension_application_refused"})))
            .execute(pool).await;
        }
    }
    result
}

async fn dispatch_inner(
    pool: &PgPool,
    context: CapabilityTokenContext,
    extension_row_id: Uuid,
    token: &CapabilityToken,
    namespace: &str,
    application_id: &str,
    expected_version: Option<i64>,
    action: ApplicationAction,
) -> Result<Value, String> {
    if namespace.contains('/') || application_id.contains('/') {
        return Err("application namespace and ID must be flat identifiers without slashes".into());
    }
    let entry = dispatch_state_get_with_token(
        pool,
        context,
        extension_row_id,
        token,
        namespace,
        application_id,
    )
    .await
    .map_err(|error| error.to_string())?;
    if matches!(action, ApplicationAction::Inspect) {
        return Ok(json!({"applicationId":application_id,"entry":entry}));
    }
    let current_version = entry.as_ref().map(|entry| entry.value_version);
    let mut world = entry
        .map(|entry| serde_json::from_value::<World>(entry.value))
        .transpose()
        .map_err(|error| error.to_string())?;
    if let Some(world) = &world {
        world.validate()?;
    }
    if let (ApplicationAction::Event { event }, Some(world)) = (&action, &world) {
        if let Some(output) = application_workflows::lookup_event(&world.workflows, event)? {
            return Ok(
                json!({"output":output,"valueVersion":current_version,"replayed":true,"mutated":false}),
            );
        }
    }
    if current_version != expected_version {
        return Err("application CAS conflict; inspect and use the current valueVersion".into());
    }
    let mut output = Value::Null;
    match action {
        ApplicationAction::Inspect => unreachable!(),
        ApplicationAction::Install {
            program,
            initial_state,
            checks,
            migration,
        } => {
            check_candidate(&program, &checks)?;
            if initial_state.as_ref().is_some_and(|state| {
                serde_json::to_vec(state).map_or(true, |bytes| bytes.len() > 64 * 1024)
            }) {
                return Err("initial application state exceeds 64 KiB".into());
            }
            let state = candidate_state(
                &program,
                world.as_ref(),
                initial_state.clone(),
                migration.as_ref(),
            )?;
            if let Some(world) = &mut world {
                if initial_state.is_some() {
                    return Err(
                        "updates retain application state; initial_state is creation-only".into(),
                    );
                }
                if world.revisions.len() >= MAX_REVISIONS {
                    return Err("application revision limit reached; retained history cannot be overwritten".into());
                }
                world.state = state;
                world.revisions.push(Revision {
                    program,
                    predecessor: Some(world.active),
                });
                world.active = world.revisions.len() - 1;
            } else {
                world = Some(World {
                    schema: WORLD_SCHEMA.into(),
                    revisions: vec![Revision {
                        program,
                        predecessor: None,
                    }],
                    active: 0,
                    state,
                    checkpoints: Vec::new(),
                    workflows: WorkflowState::default(),
                });
            }
        }
        ApplicationAction::Preview {
            program,
            checks,
            migration,
            initial_state,
        } => {
            check_candidate(&program, &checks)?;
            let state =
                candidate_state(&program, world.as_ref(), initial_state, migration.as_ref())?;
            if let Some(previous) = &world {
                application_workflows::validate_workflows(&program, &previous.workflows)?;
            }
            return Ok(
                json!({"accepted":true,"checksPassed":checks.len(),"candidateState":state,"valueVersion":expected_version,"mutated":false}),
            );
        }
        ApplicationAction::Checkpoint { name } => {
            let world = world.as_mut().ok_or("application is not installed")?;
            if name.is_empty()
                || name.len() > 128
                || world.checkpoints.len() >= 4
                || world.checkpoints.iter().any(|item| item.name == name)
            {
                return Err(
                    "checkpoint requires a unique name and space within the four-checkpoint limit"
                        .into(),
                );
            }
            world.checkpoints.push(Checkpoint {
                name,
                revision: world.active,
                state: world.state.clone(),
                workflows: world.workflows.clone(),
            });
        }
        ApplicationAction::Restore { name } => {
            let world = world.as_mut().ok_or("application is not installed")?;
            let checkpoint = world
                .checkpoints
                .iter()
                .find(|item| item.name == name)
                .ok_or("checkpoint not found")?;
            world.active = checkpoint.revision;
            world.state = checkpoint.state.clone();
            world.workflows = checkpoint.workflows.clone();
        }
        ApplicationAction::Fork {
            target_application_id,
        } => {
            if target_application_id == application_id || target_application_id.contains('/') {
                return Err("fork requires a different flat application ID".into());
            }
            let world = world.ok_or("application is not installed")?;
            let entry = dispatch_state_put_cas_with_token(
                pool,
                context,
                extension_row_id,
                token,
                namespace,
                &target_application_id,
                None,
                serde_json::to_value(world).map_err(|error| error.to_string())?,
            )
            .await
            .map_err(|error| error.to_string())?;
            return Ok(json!({"applicationId":target_application_id,"entry":entry,"mutated":true}));
        }
        ApplicationAction::Trigger { trigger } => {
            let world = world.as_mut().ok_or("application is not installed")?;
            application_workflows::upsert_trigger(
                &world.revisions[world.active].program,
                &mut world.workflows,
                trigger,
            )?;
        }
        ApplicationAction::RemoveTrigger { id } => {
            let world = world.as_mut().ok_or("application is not installed")?;
            application_workflows::remove_trigger(&mut world.workflows, &id)?;
        }
        ApplicationAction::Schedule { schedule } => {
            let world = world.as_mut().ok_or("application is not installed")?;
            application_workflows::upsert_schedule(
                &world.revisions[world.active].program,
                &mut world.workflows,
                schedule,
            )?;
        }
        ApplicationAction::Event { event } => {
            let world = world.as_mut().ok_or("application is not installed")?;
            let (value, state) = execute(
                &world.revisions[world.active].program,
                &event.function,
                &event.input,
                &world.state,
            )?;
            application_workflows::remember_event(&mut world.workflows, &event, value.clone())?;
            world.state = state;
            output = value;
        }
        ApplicationAction::Tick => {
            let world = world.as_mut().ok_or("application is not installed")?;
            let now = u64::try_from(chrono::Utc::now().timestamp_millis())
                .map_err(|_| "invalid controller clock")?;
            let due = application_workflows::due_events(&world.workflows, now);
            if due.is_empty() {
                return Ok(json!({"executed":[],"valueVersion":expected_version,"mutated":false}));
            }
            let mut results = Vec::new();
            for event in due {
                let (value, state) = execute(
                    &world.revisions[world.active].program,
                    &event.function,
                    &event.input,
                    &world.state,
                )?;
                application_workflows::complete_schedule(
                    &mut world.workflows,
                    &event.event_id,
                    now,
                )?;
                world.state = state;
                results.push(json!({"eventId":event.event_id,"output":value}));
            }
            output = Value::Array(results);
        }
        ApplicationAction::Call { function, input } => {
            let world = world.as_mut().ok_or("application is not installed")?;
            let (value, state) = execute(
                &world.revisions[world.active].program,
                &function,
                &input,
                &world.state,
            )?;
            output = value;
            if world.revisions[world.active].program.functions[&function]
                .next_state
                .is_none()
            {
                return Ok(json!({"output":output,"activeRevision":world.active + 1,
                    "valueVersion":expected_version,"state":world.state,"mutated":false}));
            }
            let events = application_workflows::changed_record_events(
                &world.revisions[world.active].program,
                &world.workflows,
                &world.state,
                &state,
            )?;
            world.state = state;
            for event in events {
                let (_, triggered_state) = execute(
                    &world.revisions[world.active].program,
                    &event.function,
                    &event.input,
                    &world.state,
                )?;
                world.state = triggered_state;
            }
        }
        ApplicationAction::Rollback => {
            let world = world.as_mut().ok_or("application is not installed")?;
            world.active = world.revisions[world.active]
                .predecessor
                .ok_or("application has no recorded predecessor")?;
        }
    }
    let world = world.ok_or("application is not installed")?;
    world.validate()?;
    let active = world.active + 1;
    let value = serde_json::to_value(world).map_err(|error| error.to_string())?;
    let entry = dispatch_state_put_cas_with_token(
        pool,
        context,
        extension_row_id,
        token,
        namespace,
        application_id,
        expected_version,
        value,
    )
    .await
    .map_err(|error| error.to_string())?;
    Ok(json!({"output":output,"activeRevision":active,"entry":entry,"mutated":true}))
}
