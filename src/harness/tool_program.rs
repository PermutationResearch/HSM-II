//! Executable Tool Programs — composable, effect-tracked tool chains.
//!
//! Based on ToolPro (2606.19992): represent tool intent as executable
//! programs with effect types. Programs compose multiple tool calls
//! with loops, conditionals, joins, and retries.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;

// ── Tool Program Types ─────────────────────────────────────────────────

/// An executable tool program — a sequence of tool calls with effects.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ToolProgram {
    /// Program identifier.
    pub id: String,
    /// Human-readable name.
    pub name: String,
    /// Steps in the program.
    pub steps: Vec<ProgramStep>,
    /// Input parameters for the program.
    pub inputs: Vec<ProgramInput>,
    /// Expected output schema.
    pub output_schema: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ProgramStep {
    /// Step identifier.
    pub id: String,
    /// Tool to call.
    pub tool: String,
    /// Arguments (may reference inputs or previous outputs).
    pub args: HashMap<String, String>,
    /// Effect of this step (what changes).
    pub effect: EffectType,
    /// Conditions for this step to execute.
    pub conditions: Vec<StepCondition>,
    /// Maximum retries for this step.
    pub max_retries: u32,
    /// Timeout in seconds.
    pub timeout_secs: u64,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum EffectType {
    /// No side effects (read-only).
    ReadOnly,
    /// Modifies files in workspace.
    FileModification,
    /// Makes network requests.
    NetworkRequest,
    /// Executes code (bash, subprocess).
    CodeExecution,
    /// Database mutation.
    DatabaseMutation,
    /// User notification.
    Notification,
}

/// Precedence rank used to compute a program's `total_effect`: the
/// highest-ranked (most impactful/irreversible) effect seen across all
/// steps, so a later step's effect is never masked by an earlier, less
/// severe one. `CodeExecution` and `DatabaseMutation` rank above
/// `FileModification` to match `rollback_available` treating them as
/// irreversible; `NetworkRequest`/`Notification` rank lowest above
/// `ReadOnly` since they don't gate rollback availability.
fn effect_rank(effect: &EffectType) -> u8 {
    match effect {
        EffectType::ReadOnly => 0,
        EffectType::Notification => 1,
        EffectType::NetworkRequest => 2,
        EffectType::FileModification => 3,
        EffectType::DatabaseMutation => 4,
        EffectType::CodeExecution => 5,
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StepCondition {
    /// Key to check in program state.
    pub key: String,
    /// Expected value.
    pub value: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ProgramInput {
    pub name: String,
    pub description: String,
    pub required: bool,
    pub default: Option<String>,
}

/// Result of executing a program step.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StepResult {
    pub step_id: String,
    pub success: bool,
    pub output: String,
    pub effect: EffectType,
    pub rollback_available: bool,
}

impl StepResult {
    /// Returns this step's optional structured output.
    ///
    /// Backward compatibility is intentional: existing executors still return
    /// the string-shaped `output`, while a valid JSON value in that string is
    /// also made available to program composition as structured data.
    pub fn structured_data(&self) -> Option<Value> {
        serde_json::from_str(&self.output).ok()
    }
}

/// Backward-compatible executor return type for steps that have structured
/// data independent from their human-readable output.
#[derive(Clone, Debug)]
pub struct StepExecutionResult {
    pub result: StepResult,
    pub data: Option<Value>,
}

impl StepExecutionResult {
    pub fn new(result: StepResult) -> Self {
        Self { result, data: None }
    }

    pub fn with_data(mut self, data: Value) -> Self {
        self.data = Some(data);
        self
    }
}

impl From<StepResult> for StepExecutionResult {
    fn from(result: StepResult) -> Self {
        Self::new(result)
    }
}

/// Result of executing a complete program.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ProgramResult {
    pub program_id: String,
    pub success: bool,
    pub step_results: Vec<StepResult>,
    pub total_effect: EffectType,
    pub rollback_available: bool,
    pub total_time_ms: u64,
    /// Structured output from the last successful step, when that step emitted
    /// valid JSON. This is additive to the legacy string step outputs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
    /// Structured data keyed by the declared program step ID. This sidecar
    /// keeps `StepResult` source-compatible for existing struct literals.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub step_data: HashMap<String, Value>,
}

// ── Program Executor ───────────────────────────────────────────────────

/// Executes tool programs with effect tracking and rollback support.
pub struct ProgramExecutor {
    /// Maximum steps per program.
    max_steps: u32,
    /// Default timeout per step (seconds).
    default_timeout_secs: u64,
}

impl Default for ProgramExecutor {
    fn default() -> Self {
        Self::new()
    }
}

impl ProgramExecutor {
    pub fn new() -> Self {
        Self {
            max_steps: 20,
            default_timeout_secs: 30,
        }
    }

    pub fn default_timeout_secs(&self) -> u64 {
        self.default_timeout_secs
    }

    /// Execute a tool program.
    pub async fn execute(
        &self,
        program: &ToolProgram,
        inputs: &HashMap<String, String>,
        step_executor: impl Fn(&ProgramStep, &HashMap<String, String>) -> StepResult,
    ) -> ProgramResult {
        self.execute_structured(program, inputs, |step, state| {
            StepExecutionResult::from(step_executor(step, state))
        })
        .await
    }

    /// Execute a program with optional structured data independent of each
    /// step's human-readable `output`.
    pub async fn execute_structured(
        &self,
        program: &ToolProgram,
        inputs: &HashMap<String, String>,
        step_executor: impl Fn(&ProgramStep, &HashMap<String, String>) -> StepExecutionResult,
    ) -> ProgramResult {
        let start = std::time::Instant::now();
        let mut step_results = Vec::new();
        let mut step_data = HashMap::new();
        let mut last_data = None;
        let mut state = inputs.clone();
        for (name, value) in inputs {
            state.insert(format!("inputs.{name}"), value.clone());
        }
        let mut total_effect = EffectType::ReadOnly;
        let mut rollback_available = true;

        for step in &program.steps {
            // Check conditions
            if !self.check_conditions(&step.conditions, &state) {
                step_results.push(StepResult {
                    step_id: step.id.clone(),
                    success: true, // Skipped, not failed
                    output: "Skipped: conditions not met".into(),
                    effect: EffectType::ReadOnly,
                    rollback_available: false,
                });
                continue;
            }

            // Check step limit
            if step_results.len() as u32 >= self.max_steps {
                step_results.push(StepResult {
                    step_id: step.id.clone(),
                    success: false,
                    output: "Program step limit reached".into(),
                    effect: EffectType::ReadOnly,
                    rollback_available: false,
                });
                rollback_available = false;
                break;
            }

            // Resolve references before execution. The executor receives a
            // cloned step so the declared program remains immutable.
            let resolved_step = match self.resolve_step(step, &state) {
                Ok(step) => step,
                Err(error) => {
                    step_results.push(StepResult {
                        step_id: step.id.clone(),
                        success: false,
                        output: format!("Reference resolution failed: {error}"),
                        effect: EffectType::ReadOnly,
                        rollback_available: false,
                    });
                    rollback_available = false;
                    break;
                }
            };

            // Execute step with retries
            let mut last_result = None;
            for attempt in 0..=step.max_retries {
                let mut execution = step_executor(&resolved_step, &state);
                if execution.result.step_id != step.id {
                    let returned_id = execution.result.step_id;
                    execution = StepExecutionResult::new(StepResult {
                        step_id: step.id.clone(),
                        success: false,
                        output: format!(
                            "Step executor returned mismatched step_id `{returned_id}`; expected `{}`",
                            step.id
                        ),
                        effect: EffectType::ReadOnly,
                        rollback_available: false,
                    });
                }
                if execution.result.success {
                    last_result = Some(execution);
                    break;
                }
                last_result = Some(execution);
                if attempt < step.max_retries {
                    // Wait before retry
                    tokio::time::sleep(std::time::Duration::from_millis(
                        500 * (attempt as u64 + 1),
                    ))
                    .await;
                }
            }

            let execution = last_result.unwrap_or_else(|| {
                StepExecutionResult::new(StepResult {
                    step_id: step.id.clone(),
                    success: false,
                    output: "Max retries exceeded".into(),
                    effect: EffectType::ReadOnly,
                    rollback_available: false,
                })
            });
            let result = execution.result;
            let structured_data = execution.data.or_else(|| result.structured_data());

            // Track effects
            if result.effect != EffectType::ReadOnly {
                // Escalate to whichever effect ranks higher, so an earlier
                // less-impactful effect (e.g. FileModification) never masks a
                // later more-impactful/irreversible one (e.g. DatabaseMutation).
                if effect_rank(&result.effect) > effect_rank(&total_effect) {
                    total_effect = result.effect;
                }
                if result.effect == EffectType::CodeExecution
                    || result.effect == EffectType::DatabaseMutation
                {
                    rollback_available = false;
                }
            }

            if result.success {
                self.insert_step_state(&mut state, &step.id, &result, structured_data.as_ref());
                if let Some(data) = &structured_data {
                    step_data.insert(step.id.clone(), data.clone());
                }
                last_data = structured_data;
            }
            step_results.push(result);

            if !step_results.last().map(|r| r.success).unwrap_or(true) {
                break;
            }
        }

        let mut all_success = step_results.iter().all(|r| r.success);
        let data = last_data;

        if all_success {
            if let Some(schema_text) = &program.output_schema {
                let validation = serde_json::from_str::<Value>(schema_text)
                    .map_err(|error| format!("invalid output schema JSON: {error}"))
                    .and_then(|schema| {
                        let output = data.as_ref().ok_or_else(|| {
                            "declared output schema requires final structured JSON output"
                                .to_string()
                        })?;
                        validate_schema_subset(output, &schema, "$", "$schema")
                    });
                if let Err(error) = validation {
                    all_success = false;
                    rollback_available = false;
                    step_results.push(StepResult {
                        step_id: "_output_validation".into(),
                        success: false,
                        output: format!("Program output schema validation failed: {error}"),
                        effect: EffectType::ReadOnly,
                        rollback_available: false,
                    });
                }
            }
        }

        ProgramResult {
            program_id: program.id.clone(),
            success: all_success,
            step_results,
            total_effect,
            rollback_available,
            total_time_ms: start.elapsed().as_millis() as u64,
            data,
            step_data,
        }
    }

    fn resolve_step(
        &self,
        step: &ProgramStep,
        state: &HashMap<String, String>,
    ) -> Result<ProgramStep, String> {
        let mut resolved = step.clone();
        for (name, value) in &mut resolved.args {
            *value = resolve_references(value, state)
                .map_err(|error| format!("argument `{name}`: {error}"))?;
        }
        Ok(resolved)
    }

    fn insert_step_state(
        &self,
        state: &mut HashMap<String, String>,
        declared_step_id: &str,
        result: &StepResult,
        data: Option<&Value>,
    ) {
        state.insert(
            format!("steps.{declared_step_id}.output"),
            result.output.clone(),
        );
        if let Some(data) = data {
            insert_json_paths(state, &format!("steps.{declared_step_id}.data"), data);
        }
    }

    fn check_conditions(
        &self,
        conditions: &[StepCondition],
        state: &HashMap<String, String>,
    ) -> bool {
        conditions
            .iter()
            .all(|c| state.get(&c.key).map(|v| v == &c.value).unwrap_or(false))
    }
}

fn resolve_references(value: &str, state: &HashMap<String, String>) -> Result<String, String> {
    let mut resolved = String::with_capacity(value.len());
    let mut remainder = value;
    while let Some(start) = remainder.find("${") {
        resolved.push_str(&remainder[..start]);
        let reference = &remainder[start + 2..];
        let end = reference
            .find('}')
            .ok_or_else(|| format!("unterminated reference in `{value}`"))?;
        let key = &reference[..end];
        if key.is_empty() {
            return Err("empty reference".into());
        }
        let replacement = state
            .get(key)
            .ok_or_else(|| format!("unknown reference `{key}`"))?;
        resolved.push_str(replacement);
        remainder = &reference[end + 1..];
    }
    resolved.push_str(remainder);
    Ok(resolved)
}

fn insert_json_paths(state: &mut HashMap<String, String>, prefix: &str, value: &Value) {
    let rendered = match value {
        Value::String(value) => value.clone(),
        other => other.to_string(),
    };
    state.insert(prefix.to_string(), rendered);
    match value {
        Value::Object(values) => {
            for (key, value) in values {
                insert_json_paths(state, &format!("{prefix}.{key}"), value);
            }
        }
        Value::Array(values) => {
            for (index, value) in values.iter().enumerate() {
                insert_json_paths(state, &format!("{prefix}.{index}"), value);
            }
        }
        _ => {}
    }
}

/// Validate the deliberately bounded JSON-Schema subset used by tool programs.
///
/// Supported keywords are `type` (single string), `required`, `properties`,
/// `items`, `enum`, and boolean `additionalProperties`. Annotation keywords
/// (`$schema`, `$id`, `title`, `description`, `default`, and `examples`) are
/// accepted but do not affect validation. Unsupported assertion keywords fail
/// closed so a declared schema is never silently under-validated.
fn validate_schema_subset(
    value: &Value,
    schema: &Value,
    value_path: &str,
    schema_path: &str,
) -> Result<(), String> {
    let schema = schema
        .as_object()
        .ok_or_else(|| format!("{schema_path} must be an object"))?;
    const SUPPORTED: &[&str] = &[
        "type",
        "required",
        "properties",
        "items",
        "enum",
        "additionalProperties",
        "$schema",
        "$id",
        "title",
        "description",
        "default",
        "examples",
    ];
    if let Some(keyword) = schema.keys().find(|key| !SUPPORTED.contains(&key.as_str())) {
        return Err(format!(
            "unsupported schema keyword `{keyword}` at {schema_path}"
        ));
    }

    if let Some(expected) = schema.get("type") {
        let expected = expected
            .as_str()
            .ok_or_else(|| format!("{schema_path}.type must be a string"))?;
        let matches = match expected {
            "null" => value.is_null(),
            "boolean" => value.is_boolean(),
            "number" => value.is_number(),
            "integer" => value.as_i64().is_some() || value.as_u64().is_some(),
            "string" => value.is_string(),
            "array" => value.is_array(),
            "object" => value.is_object(),
            other => return Err(format!("unsupported type `{other}` at {schema_path}.type")),
        };
        if !matches {
            return Err(format!("{value_path} must be of type {expected}"));
        }
    }

    if let Some(choices) = schema.get("enum") {
        let choices = choices
            .as_array()
            .ok_or_else(|| format!("{schema_path}.enum must be an array"))?;
        if !choices.contains(value) {
            return Err(format!(
                "{value_path} is not one of the allowed enum values"
            ));
        }
    }

    if let Some(required) = schema.get("required") {
        let object = value
            .as_object()
            .ok_or_else(|| format!("{value_path} must be an object for `required`"))?;
        for name in required
            .as_array()
            .ok_or_else(|| format!("{schema_path}.required must be an array"))?
        {
            let name = name
                .as_str()
                .ok_or_else(|| format!("{schema_path}.required entries must be strings"))?;
            if !object.contains_key(name) {
                return Err(format!(
                    "{value_path} is missing required property `{name}`"
                ));
            }
        }
    }

    if let Some(properties) = schema.get("properties") {
        let properties = properties
            .as_object()
            .ok_or_else(|| format!("{schema_path}.properties must be an object"))?;
        let object = value
            .as_object()
            .ok_or_else(|| format!("{value_path} must be an object for `properties`"))?;
        for (name, property_schema) in properties {
            if let Some(property) = object.get(name) {
                validate_schema_subset(
                    property,
                    property_schema,
                    &format!("{value_path}.{name}"),
                    &format!("{schema_path}.properties.{name}"),
                )?;
            }
        }
    }

    if let Some(item_schema) = schema.get("items") {
        let items = value
            .as_array()
            .ok_or_else(|| format!("{value_path} must be an array for `items`"))?;
        for (index, item) in items.iter().enumerate() {
            validate_schema_subset(
                item,
                item_schema,
                &format!("{value_path}[{index}]"),
                &format!("{schema_path}.items"),
            )?;
        }
    }

    if let Some(additional) = schema.get("additionalProperties") {
        if !additional.is_boolean() {
            return Err(format!(
                "{schema_path}.additionalProperties must be boolean"
            ));
        }
        if additional == &Value::Bool(false) {
            let object = value.as_object().ok_or_else(|| {
                format!("{value_path} must be an object for `additionalProperties`")
            })?;
            let declared = schema.get("properties").and_then(Value::as_object);
            if let Some(name) = object.keys().find(|name| {
                declared
                    .map(|properties| !properties.contains_key(*name))
                    .unwrap_or(true)
            }) {
                return Err(format!(
                    "{value_path} contains additional property `{name}`"
                ));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn program_execution_basic() {
        let program = ToolProgram {
            id: "p1".into(),
            name: "Test Program".into(),
            steps: vec![ProgramStep {
                id: "s1".into(),
                tool: "read".into(),
                args: HashMap::new(),
                effect: EffectType::ReadOnly,
                conditions: vec![],
                max_retries: 0,
                timeout_secs: 10,
            }],
            inputs: vec![],
            output_schema: None,
        };

        let executor = ProgramExecutor::new();
        let inputs = HashMap::new();
        let result = tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(
                executor.execute(&program, &inputs, |_step, _state| StepResult {
                    step_id: "s1".into(),
                    success: true,
                    output: "read ok".into(),
                    effect: EffectType::ReadOnly,
                    rollback_available: false,
                }),
            );

        assert!(result.success);
        assert_eq!(result.step_results.len(), 1);
        assert_eq!(result.total_effect, EffectType::ReadOnly);
    }

    #[test]
    fn program_step_failure_stops() {
        let program = ToolProgram {
            id: "p1".into(),
            name: "Test".into(),
            steps: vec![
                ProgramStep {
                    id: "s1".into(),
                    tool: "write".into(),
                    args: HashMap::new(),
                    effect: EffectType::FileModification,
                    conditions: vec![],
                    max_retries: 0,
                    timeout_secs: 10,
                },
                ProgramStep {
                    id: "s2".into(),
                    tool: "read".into(),
                    args: HashMap::new(),
                    effect: EffectType::ReadOnly,
                    conditions: vec![],
                    max_retries: 0,
                    timeout_secs: 10,
                },
            ],
            inputs: vec![],
            output_schema: None,
        };

        let executor = ProgramExecutor::new();
        let inputs = HashMap::new();
        let result = tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(executor.execute(&program, &inputs, |step, _state| {
                if step.id == "s1" {
                    StepResult {
                        step_id: "s1".into(),
                        success: false,
                        output: "write failed".into(),
                        effect: EffectType::FileModification,
                        rollback_available: true,
                    }
                } else {
                    StepResult {
                        step_id: "s2".into(),
                        success: true,
                        output: "read ok".into(),
                        effect: EffectType::ReadOnly,
                        rollback_available: false,
                    }
                }
            }));

        assert!(!result.success);
        assert_eq!(result.step_results.len(), 1); // s2 not executed
    }

    #[test]
    fn program_condition_skips_step() {
        let program = ToolProgram {
            id: "p1".into(),
            name: "Conditional".into(),
            steps: vec![ProgramStep {
                id: "s1".into(),
                tool: "read".into(),
                args: HashMap::new(),
                effect: EffectType::ReadOnly,
                conditions: vec![StepCondition {
                    key: "mode".into(),
                    value: "advanced".into(),
                }],
                max_retries: 0,
                timeout_secs: 10,
            }],
            inputs: vec![],
            output_schema: None,
        };

        let executor = ProgramExecutor::new();
        let mut inputs = HashMap::new();
        inputs.insert("mode".into(), "basic".into()); // Doesn't match

        let result = tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(
                executor.execute(&program, &inputs, |_step, _state| StepResult {
                    step_id: "s1".into(),
                    success: true,
                    output: "should not run".into(),
                    effect: EffectType::ReadOnly,
                    rollback_available: false,
                }),
            );

        assert!(result.success);
        assert_eq!(result.step_results[0].output, "Skipped: conditions not met");
    }

    #[test]
    fn effect_tracking() {
        let program = ToolProgram {
            id: "p1".into(),
            name: "Effects".into(),
            steps: vec![
                ProgramStep {
                    id: "s1".into(),
                    tool: "read".into(),
                    args: HashMap::new(),
                    effect: EffectType::ReadOnly,
                    conditions: vec![],
                    max_retries: 0,
                    timeout_secs: 10,
                },
                ProgramStep {
                    id: "s2".into(),
                    tool: "write".into(),
                    args: HashMap::new(),
                    effect: EffectType::FileModification,
                    conditions: vec![],
                    max_retries: 0,
                    timeout_secs: 10,
                },
                ProgramStep {
                    id: "s3".into(),
                    tool: "bash".into(),
                    args: HashMap::new(),
                    effect: EffectType::CodeExecution,
                    conditions: vec![],
                    max_retries: 0,
                    timeout_secs: 10,
                },
            ],
            inputs: vec![],
            output_schema: None,
        };

        let executor = ProgramExecutor::new();
        let inputs = HashMap::new();
        let result = tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(executor.execute(&program, &inputs, |step, _state| {
                let effect = match step.id.as_str() {
                    "s1" => EffectType::ReadOnly,
                    "s2" => EffectType::FileModification,
                    "s3" => EffectType::CodeExecution,
                    _ => EffectType::ReadOnly,
                };
                StepResult {
                    step_id: step.id.clone(),
                    success: true,
                    output: "ok".into(),
                    effect,
                    rollback_available: effect != EffectType::CodeExecution,
                }
            }));

        // Total effect should be CodeExecution (most impactful)
        assert_eq!(result.total_effect, EffectType::CodeExecution);
        // Rollback not available after code execution
        assert!(!result.rollback_available);
    }

    #[test]
    fn resolves_input_and_structured_step_references_before_execution() {
        let program = ToolProgram {
            id: "compose".into(),
            name: "Compose".into(),
            steps: vec![
                ProgramStep {
                    id: "discover".into(),
                    tool: "discover".into(),
                    args: HashMap::from([("query".into(), "${inputs.query}".into())]),
                    effect: EffectType::ReadOnly,
                    conditions: vec![],
                    max_retries: 0,
                    timeout_secs: 10,
                },
                ProgramStep {
                    id: "inspect".into(),
                    tool: "inspect".into(),
                    args: HashMap::from([(
                        "tool_key".into(),
                        "${steps.discover.data.matches.0.tool_key}".into(),
                    )]),
                    effect: EffectType::ReadOnly,
                    conditions: vec![],
                    max_retries: 0,
                    timeout_secs: 10,
                },
            ],
            inputs: vec![],
            output_schema: None,
        };
        let inputs = HashMap::from([("query".into(), "calendar".into())]);

        let result =
            tokio::runtime::Runtime::new()
                .unwrap()
                .block_on(
                    ProgramExecutor::new().execute(&program, &inputs, |step, _state| {
                        if step.id == "discover" {
                            assert_eq!(step.args["query"], "calendar");
                            StepResult {
                                step_id: step.id.clone(),
                                success: true,
                                output: r#"{"matches":[{"tool_key":"calendar.list"}]}"#.into(),
                                effect: EffectType::ReadOnly,
                                rollback_available: false,
                            }
                        } else {
                            assert_eq!(step.args["tool_key"], "calendar.list");
                            StepResult {
                                step_id: step.id.clone(),
                                success: true,
                                output: r#"{"accepted":true}"#.into(),
                                effect: EffectType::ReadOnly,
                                rollback_available: false,
                            }
                        }
                    }),
                );

        assert!(result.success);
        assert_eq!(result.data, Some(serde_json::json!({"accepted": true})));
        assert_eq!(
            result.step_results[0].structured_data(),
            Some(serde_json::json!({
                "matches": [{"tool_key": "calendar.list"}]
            }))
        );
    }

    #[test]
    fn missing_reference_fails_before_step_execution() {
        let program = ToolProgram {
            id: "missing".into(),
            name: "Missing".into(),
            steps: vec![ProgramStep {
                id: "call".into(),
                tool: "call".into(),
                args: HashMap::from([("id".into(), "${steps.unknown.data.id}".into())]),
                effect: EffectType::ReadOnly,
                conditions: vec![],
                max_retries: 0,
                timeout_secs: 10,
            }],
            inputs: vec![],
            output_schema: None,
        };
        let calls = std::cell::Cell::new(0);

        let result =
            tokio::runtime::Runtime::new()
                .unwrap()
                .block_on(ProgramExecutor::new().execute(
                    &program,
                    &HashMap::new(),
                    |_step, _state| {
                        calls.set(calls.get() + 1);
                        unreachable!("invalid references must fail before execution")
                    },
                ));

        assert!(!result.success);
        assert_eq!(calls.get(), 0);
        assert!(result.step_results[0].output.contains("unknown"));
    }

    #[test]
    fn conditions_can_inspect_structured_step_paths() {
        let program = ToolProgram {
            id: "conditions".into(),
            name: "Conditions".into(),
            steps: vec![
                ProgramStep {
                    id: "first".into(),
                    tool: "first".into(),
                    args: HashMap::new(),
                    effect: EffectType::ReadOnly,
                    conditions: vec![],
                    max_retries: 0,
                    timeout_secs: 10,
                },
                ProgramStep {
                    id: "second".into(),
                    tool: "second".into(),
                    args: HashMap::new(),
                    effect: EffectType::ReadOnly,
                    conditions: vec![StepCondition {
                        key: "steps.first.data.ready".into(),
                        value: "true".into(),
                    }],
                    max_retries: 0,
                    timeout_secs: 10,
                },
            ],
            inputs: vec![],
            output_schema: None,
        };
        let calls = std::cell::Cell::new(0);
        let result =
            tokio::runtime::Runtime::new()
                .unwrap()
                .block_on(ProgramExecutor::new().execute(
                    &program,
                    &HashMap::new(),
                    |step, _state| {
                        calls.set(calls.get() + 1);
                        StepResult {
                            step_id: step.id.clone(),
                            success: true,
                            output: if step.id == "first" {
                                r#"{"ready":true}"#
                            } else {
                                r#"{"done":true}"#
                            }
                            .into(),
                            effect: EffectType::ReadOnly,
                            rollback_available: false,
                        }
                    },
                ));
        assert!(result.success);
        assert_eq!(calls.get(), 2);
    }

    #[test]
    fn declared_output_schema_rejects_invalid_final_structured_output() {
        let program = ToolProgram {
            id: "schema".into(),
            name: "Schema".into(),
            steps: vec![ProgramStep {
                id: "final".into(),
                tool: "final".into(),
                args: HashMap::new(),
                effect: EffectType::ReadOnly,
                conditions: vec![],
                max_retries: 0,
                timeout_secs: 10,
            }],
            inputs: vec![],
            output_schema: Some(
                r#"{"type":"object","required":["id"],"properties":{"id":{"type":"string"}}}"#
                    .into(),
            ),
        };
        let result =
            tokio::runtime::Runtime::new()
                .unwrap()
                .block_on(ProgramExecutor::new().execute(
                    &program,
                    &HashMap::new(),
                    |step, _state| StepResult {
                        step_id: step.id.clone(),
                        success: true,
                        output: r#"{"id":42}"#.into(),
                        effect: EffectType::ReadOnly,
                        rollback_available: false,
                    },
                ));
        assert!(!result.success);
        assert!(result
            .step_results
            .last()
            .unwrap()
            .output
            .contains("output schema"));
    }

    fn one_step_program(args: HashMap<String, String>, output_schema: Option<&str>) -> ToolProgram {
        ToolProgram {
            id: "focused".into(),
            name: "Focused".into(),
            steps: vec![ProgramStep {
                id: "declared".into(),
                tool: "tool".into(),
                args,
                effect: EffectType::ReadOnly,
                conditions: vec![],
                max_retries: 0,
                timeout_secs: 10,
            }],
            inputs: vec![],
            output_schema: output_schema.map(str::to_owned),
        }
    }

    #[test]
    fn explicit_step_data_is_independent_of_human_output_and_serialized() {
        let program = one_step_program(HashMap::new(), None);
        let result = tokio::runtime::Runtime::new().unwrap().block_on(
            ProgramExecutor::new().execute_structured(&program, &HashMap::new(), |step, _state| {
                StepExecutionResult::new(StepResult {
                    step_id: step.id.clone(),
                    success: true,
                    output: "Found the customer".into(),
                    effect: EffectType::ReadOnly,
                    rollback_available: false,
                })
                .with_data(serde_json::json!({"customer_id": 42}))
            }),
        );

        assert!(result.success);
        assert_eq!(result.step_results[0].output, "Found the customer");
        assert_eq!(result.data, Some(serde_json::json!({"customer_id": 42})));
        assert_eq!(
            result.step_data["declared"],
            serde_json::json!({"customer_id": 42})
        );
        assert_eq!(
            serde_json::to_value(&result).unwrap()["step_data"]["declared"],
            serde_json::json!({"customer_id": 42})
        );
    }

    #[test]
    fn mismatched_callback_step_id_is_rejected_and_not_added_to_state() {
        let program = one_step_program(HashMap::new(), None);
        let result =
            tokio::runtime::Runtime::new()
                .unwrap()
                .block_on(ProgramExecutor::new().execute(
                    &program,
                    &HashMap::new(),
                    |_step, _state| StepResult {
                        step_id: "spoofed".into(),
                        success: true,
                        output: r#"{"id":1}"#.into(),
                        effect: EffectType::ReadOnly,
                        rollback_available: false,
                    },
                ));

        assert!(!result.success);
        assert_eq!(result.step_results[0].step_id, "declared");
        assert!(result.step_results[0].output.contains("spoofed"));
        assert!(result.step_data.is_empty());
    }

    #[test]
    fn unterminated_reference_fails_before_execution() {
        let program = one_step_program(HashMap::from([("id".into(), "${inputs.id".into())]), None);
        let calls = std::cell::Cell::new(0);
        let result =
            tokio::runtime::Runtime::new()
                .unwrap()
                .block_on(ProgramExecutor::new().execute(
                    &program,
                    &HashMap::new(),
                    |_step, _state| {
                        calls.set(calls.get() + 1);
                        unreachable!()
                    },
                ));
        assert!(!result.success);
        assert_eq!(calls.get(), 0);
        assert!(result.step_results[0].output.contains("unterminated"));
    }

    #[test]
    fn empty_reference_fails_before_execution() {
        let program = one_step_program(HashMap::from([("id".into(), "${}".into())]), None);
        let calls = std::cell::Cell::new(0);
        let result =
            tokio::runtime::Runtime::new()
                .unwrap()
                .block_on(ProgramExecutor::new().execute(
                    &program,
                    &HashMap::new(),
                    |_step, _state| {
                        calls.set(calls.get() + 1);
                        unreachable!()
                    },
                ));
        assert!(!result.success);
        assert_eq!(calls.get(), 0);
        assert!(result.step_results[0].output.contains("empty reference"));
    }

    fn schema_result(schema: &str, output: &str) -> ProgramResult {
        let program = one_step_program(HashMap::new(), Some(schema));
        tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(
                ProgramExecutor::new().execute(&program, &HashMap::new(), |step, _state| {
                    StepResult {
                        step_id: step.id.clone(),
                        success: true,
                        output: output.into(),
                        effect: EffectType::ReadOnly,
                        rollback_available: false,
                    }
                }),
            )
    }

    #[test]
    fn array_items_schema_accepts_valid_final_output() {
        let result = schema_result(r#"{"type":"array","items":{"type":"integer"}}"#, "[1,2,3]");
        assert!(result.success, "{:?}", result.step_results);
    }

    #[test]
    fn valid_object_schema_succeeds() {
        let result = schema_result(
            r#"{"type":"object","required":["id"],"properties":{"id":{"type":"string"}}}"#,
            r#"{"id":"customer-1"}"#,
        );
        assert!(result.success, "{:?}", result.step_results);
    }

    #[test]
    fn unsupported_schema_keyword_fails_closed() {
        let result = schema_result(r#"{"type":"string","minLength":2}"#, r#""ok""#);
        assert!(!result.success);
        assert!(result
            .step_results
            .last()
            .unwrap()
            .output
            .contains("minLength"));
    }

    #[test]
    fn declared_schema_rejects_non_json_final_output() {
        let result = schema_result(r#"{"type":"string"}"#, "human-only output");
        assert!(!result.success);
        assert!(result
            .step_results
            .last()
            .unwrap()
            .output
            .contains("structured JSON"));
    }

    #[test]
    fn additional_properties_false_without_properties_rejects_every_key() {
        let result = schema_result(
            r#"{"type":"object","additionalProperties":false}"#,
            r#"{"unexpected":true}"#,
        );
        assert!(!result.success);
        assert!(result
            .step_results
            .last()
            .unwrap()
            .output
            .contains("unexpected"));
    }
}
