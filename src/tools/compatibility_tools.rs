//! Small ergonomic aliases for common coding-harness tool names.
//!
//! These names are intentionally adapters, not a second execution system. Each
//! implementation delegates to an existing governed Company OS or workspace
//! tool; the outer `ToolRegistry` still owns admission, effects, permissions,
//! approvals, receipts, budgets, and tenant scope.

use std::collections::BTreeSet;
use std::path::Path;

use serde_json::{json, Value};

use super::company_os_tools::{inject_company_tool_defaults, CompanyOcrExtractTool};
use super::{
    CompanyPlanMaterializeTool, CompanyTaskRequiresHumanTool, CompanyWebExtractTool, FindTool,
    Tool, ToolOutput,
};

const MAX_COMPAT_PATH_CHARS: usize = 2_000;
const MAX_COMPAT_PATTERN_CHARS: usize = 2_000;
const MAX_PRESENT_FILES: usize = 20;
const MAX_PRESENT_FILE_BYTES: u64 = 256 * 1024 * 1024;
const MAX_TODO_ITEMS: usize = 50;
const MAX_QUESTIONS: usize = 3;

fn required_string(params: &Value, key: &str, tool_name: &str) -> Result<String, String> {
    params
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .ok_or_else(|| format!("{tool_name}: {key} is required"))
}

fn bounded_string(
    params: &Value,
    key: &str,
    tool_name: &str,
    max_chars: usize,
) -> Result<Option<String>, String> {
    let Some(value) = params
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        return Ok(None);
    };
    if value.chars().count() > max_chars {
        return Err(format!("{tool_name}: {key} exceeds {max_chars} characters"));
    }
    Ok(Some(value.to_string()))
}

fn with_compatibility_metadata(
    mut output: ToolOutput,
    alias: &str,
    canonical_tool: &str,
) -> ToolOutput {
    let compatibility = json!({
        "schema": "hsm.company_os.compatibility_alias.v1",
        "alias": alias,
        "canonical_tool": canonical_tool,
    });
    output.metadata = Some(match output.metadata.take() {
        Some(Value::Object(mut metadata)) => {
            metadata.insert("compatibility".into(), compatibility);
            Value::Object(metadata)
        }
        Some(metadata) => json!({
            "tool_metadata": metadata,
            "compatibility": compatibility,
        }),
        None => json!({"compatibility": compatibility}),
    });
    output
}

// ── glob ─────────────────────────────────────────────────────────────────────

/// Coding-harness `glob` alias backed by the bounded, workspace-aware `find`
/// tool. `find` only supports a name pattern, so a common `dir/**/*.ext` form
/// is reduced to a literal directory prefix plus a basename pattern. Directory
/// wildcards other than `**` are rejected rather than over-returning files.
pub struct GlobTool {
    inner: FindTool,
}

impl GlobTool {
    pub fn new() -> Self {
        Self {
            inner: FindTool::new(),
        }
    }

    fn find_params(params: &Value) -> Result<Value, String> {
        let pattern = required_string(params, "pattern", "glob")?;
        if pattern.chars().count() > MAX_COMPAT_PATTERN_CHARS {
            return Err(format!(
                "glob: pattern exceeds {MAX_COMPAT_PATTERN_CHARS} characters"
            ));
        }
        if Path::new(&pattern).is_absolute() {
            return Err(
                "glob: absolute patterns are refused; use path as the workspace root".into(),
            );
        }

        if let Some(path) = params.get("path") {
            if !path.is_string() {
                return Err("glob: path must be a string when provided".into());
            }
        }

        let root = params
            .get("path")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or(".");
        if root.chars().count() > MAX_COMPAT_PATH_CHARS {
            return Err(format!(
                "glob: path exceeds {MAX_COMPAT_PATH_CHARS} characters"
            ));
        }

        let components: Vec<&str> = pattern.split('/').filter(|part| !part.is_empty()).collect();
        let (search_path, name) = if components.len() <= 1 {
            (root.to_string(), pattern)
        } else {
            let name = components
                .last()
                .copied()
                .filter(|value| !value.is_empty() && *value != "**")
                .ok_or_else(|| "glob: pattern must end with a file name pattern".to_string())?;
            let directory_components = &components[..components.len() - 1];
            let first_wildcard = directory_components
                .iter()
                .position(|component| contains_glob_meta(component));
            if let Some(index) = first_wildcard {
                if directory_components[index..]
                    .iter()
                    .any(|component| *component != "**")
                {
                    return Err(
                        "glob: directory wildcards must use **; pass a narrower path for exact directory matching"
                            .into(),
                    );
                }
                (
                    join_path_components(root, &directory_components[..index]),
                    name.to_string(),
                )
            } else {
                (
                    join_path_components(root, directory_components),
                    name.to_string(),
                )
            }
        };

        Ok(json!({"path": search_path, "name": name, "type": "f"}))
    }
}

impl Default for GlobTool {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait::async_trait]
impl Tool for GlobTool {
    fn name(&self) -> &str {
        "glob"
    }

    fn description(&self) -> &str {
        "Find workspace files matching a bounded glob pattern. Delegates to Company OS's governed find surface; directory wildcards must use **."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "pattern": { "type": "string", "description": "Relative glob pattern, for example **/*.rs or notes/*.md." },
                "path": { "type": "string", "description": "Optional workspace-relative search root." },
            },
            "required": ["pattern"]
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let find_params = match Self::find_params(&params) {
            Ok(params) => params,
            Err(error) => return ToolOutput::error(error),
        };
        with_compatibility_metadata(self.inner.execute(find_params).await, "glob", "find")
    }
}

fn contains_glob_meta(value: &str) -> bool {
    value
        .chars()
        .any(|character| matches!(character, '*' | '?' | '['))
}

fn join_path_components(root: &str, components: &[&str]) -> String {
    if components.is_empty() {
        return root.to_string();
    }
    let suffix = components.join("/");
    if root == "." {
        suffix
    } else {
        format!("{root}/{suffix}")
    }
}

// ── web_fetch ────────────────────────────────────────────────────────────────

/// `web_fetch` alias backed by bounded Company OS extraction. Only the small
/// read-oriented option set is copied into the canonical request; callers cannot
/// use this alias to select an ungoverned HTTP client or a mutation method.
pub struct WebFetchTool {
    inner: CompanyWebExtractTool,
}

impl WebFetchTool {
    pub fn new() -> Self {
        Self {
            inner: CompanyWebExtractTool::new(),
        }
    }

    fn extract_params(params: &Value) -> Result<Value, String> {
        let url = required_string(params, "url", "web_fetch")?;
        if url.chars().count() > MAX_COMPAT_PATH_CHARS {
            return Err(format!(
                "web_fetch: url exceeds {MAX_COMPAT_PATH_CHARS} characters"
            ));
        }
        let mode = params
            .get("mode")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or("full");
        if !matches!(mode, "full" | "filtered") {
            return Err("web_fetch: mode must be full or filtered".into());
        }
        let mut extract = json!({"url": url, "mode": mode});
        for key in ["max_chars", "keywords", "fresh"] {
            if let Some(value) = params.get(key) {
                extract[key] = value.clone();
            }
        }
        Ok(extract)
    }
}

impl Default for WebFetchTool {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait::async_trait]
impl Tool for WebFetchTool {
    fn name(&self) -> &str {
        "web_fetch"
    }

    fn description(&self) -> &str {
        "Fetch readable content from one absolute HTTP(S) URL through Company OS's bounded, outbound-validated web extractor. External content remains untrusted data."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "url": { "type": "string", "description": "Absolute HTTP(S) URL." },
                "mode": { "type": "string", "enum": ["full", "filtered"], "description": "Optional bounded extraction mode." },
                "max_chars": { "type": "integer", "description": "Maximum extracted characters, capped by Company OS." },
                "keywords": { "type": "array", "items": {"type": "string"}, "description": "Terms for filtered extraction." },
                "fresh": { "type": "boolean", "description": "Bypass the bounded extractor cache." }
            },
            "required": ["url"]
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let extract_params = match Self::extract_params(&params) {
            Ok(params) => params,
            Err(error) => return ToolOutput::error(error),
        };
        with_compatibility_metadata(
            self.inner.execute(extract_params).await,
            "web_fetch",
            "company_web_extract",
        )
    }
}

// ── todo_write ───────────────────────────────────────────────────────────────

/// `todo_write` alias that turns a harness list into a durable Company OS plan
/// and task graph. It deliberately does not maintain a process-local todo list.
pub struct TodoWriteTool {
    inner: CompanyPlanMaterializeTool,
}

impl TodoWriteTool {
    pub fn new() -> Self {
        Self {
            inner: CompanyPlanMaterializeTool::new(),
        }
    }

    fn plan_params(mut params: Value) -> Result<Value, String> {
        inject_company_tool_defaults(&mut params);
        let todos = params
            .get("todos")
            .or_else(|| params.get("items"))
            .and_then(Value::as_array)
            .ok_or_else(|| "todo_write: todos[] is required".to_string())?;
        if todos.is_empty() || todos.len() > MAX_TODO_ITEMS {
            return Err(format!(
                "todo_write: todos must contain 1..={MAX_TODO_ITEMS} entries; an empty list cannot be represented by append-only plan materialization"
            ));
        }

        let goal_title = params
            .get("goal_title")
            .or_else(|| params.get("title"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or("Todo list");
        let mut atoms = Vec::with_capacity(todos.len());
        for (index, todo) in todos.iter().enumerate() {
            atoms.push(todo_atom(todo, index)?);
        }

        let mut plan = json!({
            "company_id": params.get("company_id").cloned().unwrap_or(Value::Null),
            "principal_token": params.get("principal_token").cloned().unwrap_or(Value::Null),
            "goal_title": goal_title,
            "goal_description": params.get("goal_description").cloned().unwrap_or(Value::Null),
            "atoms": atoms,
        });
        if let Some(value) = params.get("actor") {
            plan["actor"] = value.clone();
        }
        Ok(plan)
    }
}

impl Default for TodoWriteTool {
    fn default() -> Self {
        Self::new()
    }
}

fn todo_atom(todo: &Value, index: usize) -> Result<Value, String> {
    if let Some(content) = todo
        .as_str()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        return Ok(json!({
            "key": format!("todo-{}", index + 1),
            "title": content,
        }));
    }
    let object = todo
        .as_object()
        .ok_or_else(|| format!("todo_write: todos[{index}] must be a string or object"))?;
    let title = ["content", "title", "text", "name"]
        .into_iter()
        .find_map(|key| object.get(key).and_then(Value::as_str))
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| format!("todo_write: todos[{index}] needs content or title"))?;
    let key = ["id", "key"]
        .into_iter()
        .find_map(|field| object.get(field).and_then(Value::as_str))
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| format!("todo-{}", index + 1));

    let status = object
        .get("status")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("pending")
        .to_ascii_lowercase();
    if !matches!(status.as_str(), "pending" | "todo" | "open") {
        return Err(format!(
            "todo_write: todos[{index}] status `{status}` cannot be represented by a new plan task; use company_update_task for lifecycle changes"
        ));
    }

    let mut atom = json!({"key": key, "title": title});
    for (source, target) in [
        ("description", "specification"),
        ("specification", "specification"),
        ("owner", "owner"),
        ("owner_persona", "owner"),
        ("depends_on", "depends_on"),
        ("requires_human", "requires_human"),
        ("priority", "priority"),
    ] {
        if let Some(value) = object.get(source) {
            atom[target] = value.clone();
        }
    }
    Ok(atom)
}

#[async_trait::async_trait]
impl Tool for TodoWriteTool {
    fn name(&self) -> &str {
        "todo_write"
    }

    fn description(&self) -> &str {
        "Persist a bounded todo list as a durable Company OS goal and task graph. This compatibility alias uses company_plan_materialize, so identity, delegation, approvals, receipts, and budgets still apply; use company_update_task for later lifecycle changes."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "company_id": { "type": "string", "description": "Company UUID, or the admitted Company OS scope." },
                "principal_token": { "type": "string", "description": "Scoped Company OS principal token when the runtime requires one." },
                "goal_title": { "type": "string", "description": "Durable goal title; defaults to Todo list." },
                "goal_description": { "type": "string" },
                "title": { "type": "string", "description": "Compatibility alias for goal_title." },
                "actor": { "type": "string" },
                "todos": {
                    "type": "array",
                    "minItems": 1,
                    "maxItems": 50,
                    "description": "Todo strings or objects with content/title, optional id, description, owner, depends_on, priority, and requires_human. Pending/open items are materialized as durable tasks.",
                    "items": { "oneOf": [
                        {"type": "string"},
                        {"type": "object"}
                    ]}
                },
                "items": { "type": "array", "description": "Compatibility alias for todos." }
            },
            "required": ["todos"]
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let plan_params = match Self::plan_params(params) {
            Ok(params) => params,
            Err(error) => return ToolOutput::error(error),
        };
        with_compatibility_metadata(
            self.inner.execute(plan_params).await,
            "todo_write",
            "company_plan_materialize",
        )
    }
}

// ── ask_user_question ────────────────────────────────────────────────────────

/// Durable question/elicitation alias. The task human gate is set before the
/// structured waiting envelope is returned, so a caller cannot create a purely
/// cosmetic pause that is invisible to Company OS.
pub struct AskUserQuestionTool {
    human_gate: CompanyTaskRequiresHumanTool,
}

impl AskUserQuestionTool {
    pub fn new() -> Self {
        Self {
            human_gate: CompanyTaskRequiresHumanTool::new(),
        }
    }
}

impl Default for AskUserQuestionTool {
    fn default() -> Self {
        Self::new()
    }
}

fn normalized_questions(params: &Value) -> Result<Vec<Value>, String> {
    let questions = params
        .get("questions")
        .and_then(Value::as_array)
        .ok_or_else(|| "ask_user_question: questions[] is required".to_string())?;
    if questions.is_empty() || questions.len() > MAX_QUESTIONS {
        return Err(format!(
            "ask_user_question: questions must contain 1..={MAX_QUESTIONS} entries"
        ));
    }
    questions
        .iter()
        .enumerate()
        .map(|(index, question)| {
            let object = question.as_object().ok_or_else(|| {
                format!("ask_user_question: questions[{index}] must be an object")
            })?;
            let id = object
                .get("id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .ok_or_else(|| format!("ask_user_question: questions[{index}].id is required"))?;
            let text = object
                .get("question")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .ok_or_else(|| {
                    format!("ask_user_question: questions[{index}].question is required")
                })?;
            if id.chars().count() > 128 || text.chars().count() > 2_000 {
                return Err(format!(
                    "ask_user_question: questions[{index}] id or question is too long"
                ));
            }
            let mut normalized = json!({"id": id, "question": text});
            if let Some(header) = object.get("header") {
                let header = header.as_str().map(str::trim).filter(|value| !value.is_empty()).ok_or_else(|| {
                    format!("ask_user_question: questions[{index}].header must be a non-empty string")
                })?;
                if header.chars().count() > 128 {
                    return Err(format!(
                        "ask_user_question: questions[{index}].header is too long"
                    ));
                }
                normalized["header"] = json!(header);
            }
            if let Some(options) = object.get("options") {
                let options = options.as_array().ok_or_else(|| {
                    format!("ask_user_question: questions[{index}].options must be an array")
                })?;
                if options.len() > 20 {
                    return Err(format!(
                        "ask_user_question: questions[{index}] has too many options"
                    ));
                }
                let mut normalized_options = Vec::with_capacity(options.len());
                for (option_index, option) in options.iter().enumerate() {
                    match option {
                        Value::String(label)
                            if !label.trim().is_empty() && label.chars().count() <= 512 =>
                        {
                            normalized_options.push(json!(label.trim()));
                        }
                        Value::Object(option) => {
                            let label = option
                                .get("label")
                                .and_then(Value::as_str)
                                .map(str::trim)
                                .filter(|value| !value.is_empty())
                                .ok_or_else(|| {
                                    format!(
                                        "ask_user_question: questions[{index}].options[{option_index}].label is required"
                                    )
                                })?;
                            if label.chars().count() > 512 {
                                return Err(format!(
                                    "ask_user_question: questions[{index}].options[{option_index}].label is too long"
                                ));
                            }
                            let mut normalized_option = json!({"label": label});
                            if let Some(description) = option.get("description") {
                                let description = description
                                    .as_str()
                                    .map(str::trim)
                                    .ok_or_else(|| {
                                        format!(
                                            "ask_user_question: questions[{index}].options[{option_index}].description must be a string"
                                        )
                                    })?;
                                if description.chars().count() > 2_000 {
                                    return Err(format!(
                                        "ask_user_question: questions[{index}].options[{option_index}].description is too long"
                                    ));
                                }
                                normalized_option["description"] = json!(description);
                            }
                            normalized_options.push(normalized_option);
                        }
                        _ => {
                            return Err(format!(
                                "ask_user_question: questions[{index}].options[{option_index}] must be a non-empty string or labeled object"
                            ));
                        }
                    }
                }
                normalized["options"] = Value::Array(normalized_options);
            }
            if let Some(multi_select) = object
                .get("multi_select")
                .or_else(|| object.get("multiSelect"))
            {
                if !multi_select.is_boolean() {
                    return Err(format!(
                        "ask_user_question: questions[{index}].multi_select must be boolean"
                    ));
                }
                normalized["multi_select"] = multi_select.clone();
            }
            Ok(normalized)
        })
        .collect()
}

#[async_trait::async_trait]
impl Tool for AskUserQuestionTool {
    fn name(&self) -> &str {
        "ask_user_question"
    }

    fn description(&self) -> &str {
        "Ask bounded operator questions and place the current Company OS task in the governed human inbox before returning a waiting_for_interaction envelope. Requires an admitted task scope; it never fabricates an out-of-band pause."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "task_id": { "type": "string", "description": "Current Company OS task UUID, or the admitted task scope." },
                "questions": {
                    "type": "array",
                    "minItems": 1,
                    "maxItems": 3,
                    "description": "One to three concise questions. Each item needs a stable id and question; options/header/multi_select are optional.",
                    "items": {
                        "type": "object",
                        "properties": {
                            "id": {"type": "string"},
                            "question": {"type": "string"},
                            "header": {"type": "string"},
                            "options": {"type": "array", "items": {"type": "string"}},
                            "multi_select": {"type": "boolean"}
                        },
                        "required": ["id", "question"]
                    }
                },
                "actor": { "type": "string" },
                "execution_id": { "type": "string", "description": "Optional caller execution identity echoed in the waiting envelope." }
            },
            "required": ["questions"]
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let questions = match normalized_questions(&params) {
            Ok(questions) => questions,
            Err(error) => return ToolOutput::error(error),
        };
        let mut gate_params = params.clone();
        inject_company_tool_defaults(&mut gate_params);
        let Some(task_id) = crate::tools::company_tool_http::resolve_task_id(&gate_params) else {
            return ToolOutput::error(
                "ask_user_question: task_id or an admitted HSM_COMPANY_TASK_ID is required for a durable human gate",
            );
        };
        let reason = questions
            .iter()
            .filter_map(|question| question.get("question").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join(" ");
        gate_params["requires_human"] = json!(true);
        gate_params["reason"] = json!(format!("Operator input required: {reason}"));
        let gate = self.human_gate.execute(gate_params).await;
        if !gate.success {
            return with_compatibility_metadata(
                gate,
                "ask_user_question",
                "company_task_requires_human",
            );
        }

        let mut envelope = json!({
            "status": "waiting_for_interaction",
            "interaction": {
                "mode": "question",
                "questions": questions,
            },
            "governance": {
                "task_id": task_id,
                "requires_human": true,
                "surface": "company_task_requires_human",
            }
        });
        if let Some(execution_id) =
            bounded_string(&params, "execution_id", "ask_user_question", 128)
                .ok()
                .flatten()
        {
            envelope["executionId"] = json!(execution_id);
        }
        let text = serde_json::to_string(&envelope)
            .unwrap_or_else(|_| "{\"status\":\"waiting_for_interaction\"}".to_string());
        with_compatibility_metadata(
            ToolOutput::success(text).with_data(envelope),
            "ask_user_question",
            "company_task_requires_human",
        )
    }
}

// ── read_image ───────────────────────────────────────────────────────────────

/// Local image-reading alias backed by the bounded Company OS OCR/VQA adapter.
pub struct ReadImageTool {
    inner: CompanyOcrExtractTool,
}

impl ReadImageTool {
    pub fn new() -> Self {
        Self {
            inner: CompanyOcrExtractTool::new(),
        }
    }
}

impl Default for ReadImageTool {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait::async_trait]
impl Tool for ReadImageTool {
    fn name(&self) -> &str {
        "read_image"
    }

    fn description(&self) -> &str {
        "Describe or OCR one local image through Company OS's bounded Franken OCR adapter. Paths remain workspace/temp scoped and the external binary runs under the existing code-execution policy."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": { "type": "string", "description": "Local image path under the admitted workspace or temp roots." },
                "prompt": { "type": "string", "description": "Optional bounded visual question." },
                "company_id": { "type": "string" },
                "task_id": { "type": "string" }
            },
            "required": ["path"]
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let path = match required_string(&params, "path", "read_image") {
            Ok(path) => path,
            Err(error) => return ToolOutput::error(error),
        };
        if path.chars().count() > MAX_COMPAT_PATH_CHARS {
            return ToolOutput::error(format!(
                "read_image: path exceeds {MAX_COMPAT_PATH_CHARS} characters"
            ));
        }
        let mut ocr = json!({
            "file_path": path,
            "task": "describe",
            "output": "markdown",
        });
        for key in ["prompt", "company_id", "task_id"] {
            if let Some(value) = params.get(key) {
                if key == "prompt" {
                    ocr["question"] = value.clone();
                } else {
                    ocr[key] = value.clone();
                }
            }
        }
        with_compatibility_metadata(
            self.inner.execute(ocr).await,
            "read_image",
            "company_ocr_extract",
        )
    }
}

// ── present ──────────────────────────────────────────────────────────────────

/// Register existing bounded workspace files in the Company OS result envelope.
/// This intentionally does not upload, copy, or mutate a file: the session
/// filesystem remains the source of truth and the live completion projection
/// receives only the allowlisted metadata below.
pub struct PresentTool;

impl PresentTool {
    pub fn new() -> Self {
        Self
    }

    fn paths(params: &Value) -> Result<Vec<String>, String> {
        let mut values = Vec::new();
        for key in ["files", "paths"] {
            match params.get(key) {
                None => {}
                Some(Value::Array(items)) => {
                    for item in items {
                        let value = item
                            .as_str()
                            .map(str::trim)
                            .filter(|value| !value.is_empty())
                            .ok_or_else(|| {
                                format!("present: {key} must contain non-empty strings")
                            })?;
                        values.push(value.to_string());
                    }
                }
                Some(_) => return Err(format!("present: {key} must be an array")),
            }
        }
        if let Some(path) = params.get("path") {
            let path = path
                .as_str()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .ok_or_else(|| "present: path must be a non-empty string".to_string())?;
            values.push(path.to_string());
        }
        let mut seen = BTreeSet::new();
        values.retain(|value| seen.insert(value.clone()));
        if values.is_empty() {
            return Err("present: files[] (or paths[]/path) is required".into());
        }
        if values.len() > MAX_PRESENT_FILES {
            return Err(format!(
                "present: at most {MAX_PRESENT_FILES} files may be presented"
            ));
        }
        for value in &values {
            if value.chars().count() > MAX_COMPAT_PATH_CHARS {
                return Err(format!(
                    "present: file path exceeds {MAX_COMPAT_PATH_CHARS} characters"
                ));
            }
        }
        Ok(values)
    }
}

impl Default for PresentTool {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait::async_trait]
impl Tool for PresentTool {
    fn name(&self) -> &str {
        "present"
    }

    fn description(&self) -> &str {
        "Declare existing workspace files as bounded Company OS deliverables in the versioned result envelope. This is a read-only presentation projection; it does not upload or mutate files."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "files": { "type": "array", "items": {"type": "string"}, "description": "Existing workspace-relative file paths." },
                "paths": { "type": "array", "items": {"type": "string"}, "description": "Compatibility alias for files." },
                "path": { "type": "string", "description": "Compatibility alias for one file." }
            },
            "anyOf": [
                {"required": ["files"]},
                {"required": ["paths"]},
                {"required": ["path"]}
            ]
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let raw_paths = match Self::paths(&params) {
            Ok(paths) => paths,
            Err(error) => return ToolOutput::error(error),
        };
        let mut artifacts = Vec::with_capacity(raw_paths.len());
        for raw_path in raw_paths {
            let resolved = match crate::harness::resolve_tool_fs_path(&raw_path) {
                Ok(path) => path,
                Err(error) => return ToolOutput::error(format!("present: {error}")),
            };
            let metadata = match std::fs::metadata(&resolved) {
                Ok(metadata) => metadata,
                Err(error) => {
                    return ToolOutput::error(format!(
                        "present: cannot inspect {}: {error}",
                        resolved.display()
                    ));
                }
            };
            if !metadata.is_file() {
                return ToolOutput::error(format!(
                    "present: only regular files may be presented: {}",
                    resolved.display()
                ));
            }
            if metadata.len() > MAX_PRESENT_FILE_BYTES {
                return ToolOutput::error(format!(
                    "present: {} exceeds the {} byte presentation bound",
                    resolved.display(),
                    MAX_PRESENT_FILE_BYTES
                ));
            }
            artifacts.push(json!({
                "path": raw_path,
                "bytes": metadata.len(),
                "content_type": content_type_for_path(&resolved),
            }));
        }
        let envelope = json!({
            "schema": "hsm.company_os.result.v1",
            "kind": "presentation",
            "status": "presented",
            "artifacts": artifacts,
        });
        let text = serde_json::to_string(&envelope)
            .unwrap_or_else(|_| "{\"schema\":\"hsm.company_os.result.v1\"}".to_string());
        with_compatibility_metadata(
            ToolOutput::success(text).with_data(envelope),
            "present",
            "company_os.result_projection",
        )
    }
}

fn content_type_for_path(path: &Path) -> &'static str {
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    match extension.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "pdf" => "application/pdf",
        "json" => "application/json",
        "csv" => "text/csv",
        "md" => "text/markdown",
        "html" | "htm" => "text/html",
        "txt" | "log" => "text/plain",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::super::{
        register_all_tools, Tool, ToolAnnotations, ToolPermissionContext, ToolRegistry,
    };
    use super::*;
    use serde_json::json;

    #[test]
    fn compatibility_aliases_are_registered_with_conservative_effects() {
        let mut registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
        register_all_tools(&mut registry);

        for name in [
            "ask_user_question",
            "glob",
            "web_fetch",
            "todo_write",
            "present",
            "read_image",
        ] {
            assert!(
                registry.get(name).is_some(),
                "missing compatibility tool {name}"
            );
        }

        for (name, effect, permission) in [
            ("ask_user_question", "database_mutation", "database:write"),
            ("glob", "read_only", "filesystem:read"),
            ("web_fetch", "network_request", "network:read"),
            ("todo_write", "database_mutation", "database:write"),
            ("present", "read_only", "filesystem:read"),
            ("read_image", "code_execution", "subprocess:execute"),
        ] {
            let annotations = ToolAnnotations::for_tool(name, &json!({}));
            assert_eq!(annotations.effect.as_deref(), Some(effect), "{name}");
            assert!(
                annotations
                    .permissions
                    .iter()
                    .any(|value| value == permission),
                "{name} must retain {permission}"
            );
        }
    }

    #[test]
    fn compatibility_schemas_preserve_the_expected_harness_shapes() {
        assert!(GlobTool::new().parameters_schema()["properties"]
            .get("pattern")
            .is_some());
        assert!(WebFetchTool::new().parameters_schema()["properties"]
            .get("url")
            .is_some());
        assert!(TodoWriteTool::new().parameters_schema()["properties"]
            .get("todos")
            .is_some());
        assert!(PresentTool::new().parameters_schema()["properties"]
            .get("files")
            .is_some());
        assert!(ReadImageTool::new().parameters_schema()["properties"]
            .get("path")
            .is_some());
        assert!(AskUserQuestionTool::new().parameters_schema()["properties"]
            .get("questions")
            .is_some());
    }

    #[tokio::test]
    async fn glob_delegates_to_the_bounded_find_surface() {
        let workspace = tempfile::tempdir().expect("workspace");
        std::fs::create_dir_all(workspace.path().join("notes")).expect("notes directory");
        std::fs::write(workspace.path().join("notes/keep.md"), "ok").expect("markdown file");
        std::fs::write(workspace.path().join("notes/skip.txt"), "no").expect("text file");

        let output =
            crate::harness::with_tool_workspace_root(workspace.path().to_path_buf(), async {
                GlobTool::new()
                    .execute(json!({"pattern": "notes/*.md"}))
                    .await
            })
            .await;

        assert!(output.success, "{output:?}");
        assert!(output.result.contains("keep.md"), "{output:?}");
        assert!(!output.result.contains("skip.txt"), "{output:?}");
    }

    #[tokio::test]
    async fn compatibility_tools_fail_closed_before_unavailable_backends() {
        let missing_fetch = WebFetchTool::new().execute(json!({})).await;
        assert!(!missing_fetch.success);

        let missing_image = ReadImageTool::new()
            .execute(json!({"path": "/definitely/missing/image.png"}))
            .await;
        assert!(!missing_image.success);

        let missing_plan_identity = TodoWriteTool::new()
            .execute(json!({"todos": [{"content": "ship"}]}))
            .await;
        assert!(!missing_plan_identity.success);
        assert!(missing_plan_identity
            .error
            .as_deref()
            .unwrap_or_default()
            .contains("company_id"));

        let missing_human_identity = AskUserQuestionTool::new()
            .execute(json!({"questions": [{"id": "choice", "question": "Pick one"}]}))
            .await;
        assert!(!missing_human_identity.success);

        let missing_present_file = PresentTool::new()
            .execute(json!({"files": ["/definitely/missing/output.md"]}))
            .await;
        assert!(!missing_present_file.success);
    }
}
