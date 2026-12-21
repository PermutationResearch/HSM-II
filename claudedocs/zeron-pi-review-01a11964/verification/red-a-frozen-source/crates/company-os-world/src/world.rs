//! The world: accepted definitions, the checks a proposal must pass, and calls.

use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use serde::{Deserialize, Deserializer, Serialize};
use sha2::{Digest, Sha256};

use crate::builtins::{self, BuiltinEffect};
use crate::eval::{parse_params, thread_forms, CallOptions, CompiledDef, DefinitionSource, Env, Interp, SPECIAL_FORMS};
use crate::reader::{read_all, read_one};
use crate::state::{StateTxn, StateWrite};
use crate::value::Value;
use crate::{ErrorKind, WorldError};

/// Longest definition name.
pub const MAX_NAME_LEN: usize = 64;
/// Largest definition source, in bytes.
pub const MAX_SOURCE_BYTES: usize = 64 * 1024;
/// Most examples a definition may carry.
pub const MAX_EXAMPLES: usize = 32;
/// Fuel for each example run during a check.
pub const EXAMPLE_FUEL: u64 = 200_000;

/// What a definition may touch, including everything it calls.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Effect {
    /// Computes from its arguments only.
    Pure,
    /// Reads world state.
    ReadsState,
    /// Writes world state.
    WritesState,
}

impl From<BuiltinEffect> for Effect {
    fn from(e: BuiltinEffect) -> Self {
        match e {
            BuiltinEffect::Pure => Effect::Pure,
            BuiltinEffect::ReadsState => Effect::ReadsState,
            BuiltinEffect::WritesState => Effect::WritesState,
        }
    }
}

impl Effect {
    pub fn as_str(self) -> &'static str {
        match self {
            Effect::Pure => "pure",
            Effect::ReadsState => "reads_state",
            Effect::WritesState => "writes_state",
        }
    }
}

fn present<'de, D: Deserializer<'de>>(d: D) -> Result<Option<serde_json::Value>, D::Error> {
    serde_json::Value::deserialize(d).map(Some)
}

/// A worked example: call the definition with `args` and expect `expect`, or
/// an error whose message contains `expect_error`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Example {
    #[serde(default)]
    pub args: Vec<serde_json::Value>,
    /// Expected result. Present-but-null means the call returns nil.
    #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    pub expect: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expect_error: Option<String>,
    /// World state before the call (the example runs in a sandbox).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub state: BTreeMap<String, serde_json::Value>,
    /// Expected state writes, when the definition writes state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expect_writes: Option<Vec<StateWrite>>,
    /// Clock value for `now-ms`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub now_ms: Option<i64>,
}

/// A definition read from source.
#[derive(Clone, Debug)]
pub struct ParsedDefinition {
    pub compiled: Rc<CompiledDef>,
    pub source: String,
    /// Definitions referenced by the body (other than builtins).
    pub calls: BTreeSet<String>,
    /// The strongest builtin effect the body uses directly.
    pub own_effect: Effect,
    /// Names the body references that resolve to nothing.
    pub unknown: BTreeSet<String>,
}

#[derive(Clone)]
struct Entry {
    def: ParsedDefinition,
    examples: Vec<Example>,
}

/// The accepted definitions of one company.
#[derive(Clone, Default)]
pub struct World {
    entries: BTreeMap<String, Entry>,
}

impl DefinitionSource for World {
    fn lookup(&self, name: &str) -> Option<Rc<CompiledDef>> {
        self.entries.get(name).map(|e| e.def.compiled.clone())
    }
}

/// One problem found by a check.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CheckIssue {
    /// `parse`, `name`, `unknown_names`, `examples`, `example_failed`, `regression`, `limit`.
    pub code: String,
    pub message: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ExampleResult {
    pub index: usize,
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<WorldError>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub writes: Vec<StateWrite>,
    pub fuel_used: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mismatch: Option<String>,
}

/// A dependent definition's example that the proposal would break.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RegressionResult {
    pub definition: String,
    pub example: ExampleResult,
}

/// The outcome of checking a proposed definition.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CheckReport {
    pub ok: bool,
    pub name: Option<String>,
    pub doc: String,
    pub params: Vec<String>,
    pub rest_param: Option<String>,
    pub effect: Effect,
    pub calls: Vec<String>,
    /// Whether an accepted definition with this name already exists.
    pub replaces_existing: bool,
    /// Accepted definitions that call this one, directly or not.
    pub dependents: Vec<String>,
    pub issues: Vec<CheckIssue>,
    pub examples: Vec<ExampleResult>,
    pub regressions: Vec<RegressionResult>,
    pub source_sha256: String,
}

/// The outcome of a call. On failure `writes` is empty: nothing is committed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CallOutcome {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<WorldError>,
    pub writes: Vec<StateWrite>,
    pub fuel_used: u64,
    pub effect: Effect,
}

/// An accepted definition, as listed by `inspect`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DefinitionSummary {
    pub name: String,
    pub doc: String,
    pub params: Vec<String>,
    pub rest_param: Option<String>,
    pub effect: Effect,
    pub calls: Vec<String>,
    pub called_by: Vec<String>,
    pub example_count: usize,
}

pub fn sha256_hex(text: &str) -> String {
    let digest = Sha256::digest(text.as_bytes());
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

/// Checks a definition name: lowercase words joined by `-`, optionally ending
/// in `?` or `!`, not shadowing a builtin or special form.
pub fn validate_name(name: &str) -> Result<(), WorldError> {
    let body = name.strip_suffix('?').or_else(|| name.strip_suffix('!')).unwrap_or(name);
    let well_formed = !body.is_empty()
        && name.len() <= MAX_NAME_LEN
        && body.starts_with(|c: char| c.is_ascii_lowercase())
        && body.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        && !body.ends_with('-')
        && !body.contains("--");
    if !well_formed {
        return Err(WorldError::new(
            ErrorKind::Syntax,
            format!(
                "'{name}' is not a valid name: use lowercase words joined by '-', up to {MAX_NAME_LEN} characters, optionally ending in ? or !"
            ),
        ));
    }
    if builtins::lookup(name).is_some() || SPECIAL_FORMS.contains(&name) {
        return Err(WorldError::new(
            ErrorKind::Syntax,
            format!("'{name}' is a builtin; choose another name"),
        ));
    }
    Ok(())
}

/// Reads `(defn name "doc"? [params] body...)` and analyses its references
/// against `world` (the definition may call itself).
pub fn parse_definition(source: &str, world: &World) -> Result<ParsedDefinition, WorldError> {
    if source.len() > MAX_SOURCE_BYTES {
        return Err(WorldError::new(
            ErrorKind::Limit,
            format!("definitions are limited to {MAX_SOURCE_BYTES} bytes of source"),
        ));
    }
    let forms = read_all(source)?;
    let [Value::List(items)] = forms.as_slice() else {
        return Err(WorldError::syntax(
            "a definition is exactly one (defn name \"doc\" [params] body...) form",
        ));
    };
    let mut parts = items.iter();
    match parts.next() {
        Some(Value::Symbol(head)) if &**head == "defn" => {}
        _ => return Err(WorldError::syntax("a definition must start with defn")),
    }
    let Some(Value::Symbol(name)) = parts.next() else {
        return Err(WorldError::syntax("defn needs a name"));
    };
    validate_name(name)?;
    let mut next = parts.next();
    let mut doc = String::new();
    if let Some(Value::Str(text)) = next {
        doc = text.to_string();
        next = parts.next();
    }
    let Some(Value::Vector(params)) = next else {
        return Err(WorldError::syntax("defn needs a parameter vector after the name"));
    };
    let (params, rest) = parse_params(params)?;
    let body: Vec<Value> = parts.cloned().collect();
    if body.is_empty() {
        return Err(WorldError::syntax("defn needs a body"));
    }

    let mut analysis = Analysis {
        world,
        self_name: name.to_string(),
        calls: BTreeSet::new(),
        unknown: BTreeSet::new(),
        effect: Effect::Pure,
    };
    let mut scope: Vec<Rc<str>> = params.clone();
    scope.extend(rest.clone());
    for form in &body {
        analysis.walk(form, &mut scope);
    }
    Ok(ParsedDefinition {
        compiled: Rc::new(CompiledDef {
            name: name.clone(),
            doc,
            params,
            rest,
            body: Rc::new(body),
        }),
        source: source.to_string(),
        calls: analysis.calls,
        own_effect: analysis.effect,
        unknown: analysis.unknown,
    })
}

struct Analysis<'a> {
    world: &'a World,
    self_name: String,
    calls: BTreeSet<String>,
    unknown: BTreeSet<String>,
    effect: Effect,
}

impl Analysis<'_> {
    fn reference(&mut self, name: &str, scope: &[Rc<str>]) {
        if scope.iter().any(|s| &**s == name) {
            return;
        }
        if let Some(effect) = builtins::effect_of(name) {
            self.effect = self.effect.max(effect.into());
            return;
        }
        if name == self.self_name || self.world.entries.contains_key(name) {
            if name != self.self_name {
                self.calls.insert(name.to_string());
            }
            return;
        }
        self.unknown.insert(name.to_string());
    }

    fn walk_all(&mut self, forms: &[Value], scope: &mut Vec<Rc<str>>) {
        for form in forms {
            self.walk(form, scope);
        }
    }

    fn walk(&mut self, form: &Value, scope: &mut Vec<Rc<str>>) {
        match form {
            Value::Symbol(name) => self.reference(name, scope),
            Value::Vector(items) => self.walk_all(items, scope),
            Value::List(items) => {
                let Some((head, args)) = items.split_first() else {
                    return;
                };
                if let Value::Symbol(name) = head {
                    if !scope.iter().any(|s| s == name) && SPECIAL_FORMS.contains(&&**name) {
                        self.walk_special(name, args, scope);
                        return;
                    }
                }
                self.walk_all(items, scope);
            }
            _ => {}
        }
    }

    fn walk_special(&mut self, name: &str, args: &[Value], scope: &mut Vec<Rc<str>>) {
        let mark = scope.len();
        match name {
            "quote" => {}
            "let" => {
                if let Some((Value::Vector(bindings), body)) = args.split_first() {
                    for pair in bindings.chunks(2) {
                        if let Some(value) = pair.get(1) {
                            self.walk(value, scope);
                        }
                        if let Value::Symbol(bound) = &pair[0] {
                            scope.push(bound.clone());
                        }
                    }
                    self.walk_all(body, scope);
                }
            }
            "fn" => {
                let mut rest = args;
                if let Some((Value::Symbol(fn_name), tail)) = rest.split_first() {
                    scope.push(fn_name.clone());
                    rest = tail;
                }
                if let Some((Value::Vector(params), body)) = rest.split_first() {
                    for p in params.iter() {
                        if let Value::Symbol(p) = p {
                            scope.push(p.clone());
                        }
                    }
                    self.walk_all(body, scope);
                }
            }
            "->" | "->>" => {
                if let Ok(rewritten) = thread_forms(name == "->>", args) {
                    self.walk(&rewritten, scope);
                }
            }
            _ => self.walk_all(args, scope),
        }
        scope.truncate(mark);
    }
}

fn json_equal(a: &serde_json::Value, b: &serde_json::Value) -> bool {
    use serde_json::Value as J;
    match (a, b) {
        (J::Number(x), J::Number(y)) => match (x.as_f64(), y.as_f64()) {
            (Some(x), Some(y)) => x == y,
            _ => x == y,
        },
        (J::Array(x), J::Array(y)) => x.len() == y.len() && x.iter().zip(y).all(|(l, r)| json_equal(l, r)),
        (J::Object(x), J::Object(y)) => {
            x.len() == y.len() && x.iter().all(|(k, v)| y.get(k).is_some_and(|w| json_equal(v, w)))
        }
        _ => a == b,
    }
}

impl World {
    pub fn new() -> Self {
        World::default()
    }

    /// Loads a company's accepted definitions as `(source, examples)` pairs,
    /// in any order, resolving references among them.
    pub fn load(defs: Vec<(String, Vec<Example>)>) -> Result<World, WorldError> {
        // First pass registers every name; second pass re-parses so that
        // `calls` and `own_effect` see the full set.
        let mut world = World::new();
        for (source, examples) in &defs {
            let parsed = parse_definition(source, &World::new())?;
            let name = parsed.compiled.name.to_string();
            world.entries.insert(
                name,
                Entry {
                    def: parsed,
                    examples: examples.clone(),
                },
            );
        }
        let names = world.clone();
        for (source, examples) in defs {
            let parsed = parse_definition(&source, &names)?;
            let name = parsed.compiled.name.to_string();
            world.entries.insert(name, Entry { def: parsed, examples });
        }
        Ok(world)
    }

    pub fn contains(&self, name: &str) -> bool {
        self.entries.contains_key(name)
    }

    pub fn names(&self) -> Vec<String> {
        self.entries.keys().cloned().collect()
    }

    /// The effect of calling `name`: the strongest effect of it and of every
    /// definition it reaches.
    pub fn effect_of(&self, name: &str) -> Effect {
        let mut seen = BTreeSet::new();
        let mut stack = vec![name.to_string()];
        let mut effect = Effect::Pure;
        while let Some(current) = stack.pop() {
            if !seen.insert(current.clone()) {
                continue;
            }
            if let Some(entry) = self.entries.get(&current) {
                effect = effect.max(entry.def.own_effect);
                stack.extend(entry.def.calls.iter().cloned());
            }
        }
        effect
    }

    /// Definitions that call `name`, directly or transitively.
    pub fn dependents(&self, name: &str) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        let mut frontier = vec![name.to_string()];
        while let Some(target) = frontier.pop() {
            for (caller, entry) in &self.entries {
                if entry.def.calls.contains(&target) && caller != name && out.insert(caller.clone()) {
                    frontier.push(caller.clone());
                }
            }
        }
        out
    }

    /// Lists the accepted definitions.
    pub fn inspect(&self) -> Vec<DefinitionSummary> {
        self.entries
            .iter()
            .map(|(name, entry)| {
                let def = &entry.def.compiled;
                let called_by = self
                    .entries
                    .iter()
                    .filter(|(_, e)| e.def.calls.contains(name))
                    .map(|(n, _)| n.clone())
                    .collect();
                DefinitionSummary {
                    name: name.clone(),
                    doc: def.doc.clone(),
                    params: def.params.iter().map(|p| p.to_string()).collect(),
                    rest_param: def.rest.as_ref().map(|r| r.to_string()),
                    effect: self.effect_of(name),
                    calls: entry.def.calls.iter().cloned().collect(),
                    called_by,
                    example_count: entry.examples.len(),
                }
            })
            .collect()
    }

    /// Calls the accepted definition `name` with JSON arguments against a
    /// snapshot of world state.
    pub fn call(
        &self,
        name: &str,
        args: &[serde_json::Value],
        state: BTreeMap<String, serde_json::Value>,
        options: &CallOptions,
    ) -> CallOutcome {
        let effect = self.effect_of(name);
        let Some(def) = self.lookup(name) else {
            return CallOutcome {
                ok: false,
                value: None,
                error: Some(WorldError::new(ErrorKind::NotFound, format!("no accepted definition named '{name}'"))),
                writes: Vec::new(),
                fuel_used: 0,
                effect,
            };
        };
        let mut txn = StateTxn::new(state);
        let (result, fuel_used) = {
            let mut interp = Interp::new(self, &mut txn, options);
            let args = args.iter().map(Value::from_json).collect();
            let result = interp.call_definition(&def, args);
            (result, interp.fuel_used())
        };
        finish(result, txn, fuel_used, effect)
    }

    /// Evaluates one expression against the accepted definitions without
    /// writing state. For questions like "what is (invoice-total ...) for X?".
    pub fn eval_expression(
        &self,
        expression: &str,
        state: BTreeMap<String, serde_json::Value>,
        options: &CallOptions,
    ) -> CallOutcome {
        let options = CallOptions {
            allow_writes: false,
            ..options.clone()
        };
        let mut txn = StateTxn::new(state);
        let form = match read_one(expression) {
            Ok(form) => form,
            Err(error) => {
                return CallOutcome {
                    ok: false,
                    value: None,
                    error: Some(error),
                    writes: Vec::new(),
                    fuel_used: 0,
                    effect: Effect::ReadsState,
                }
            }
        };
        let (result, fuel_used) = {
            let mut interp = Interp::new(self, &mut txn, &options);
            let result = interp.eval(&form, &Env::root());
            (result, interp.fuel_used())
        };
        finish(result, txn, fuel_used, Effect::ReadsState)
    }

    /// Checks a proposed definition: it must parse, name only known things,
    /// carry at least one example, pass its examples, and keep every
    /// dependent's examples passing.
    pub fn check(&self, source: &str, examples: &[Example]) -> CheckReport {
        let mut report = CheckReport {
            ok: false,
            name: None,
            doc: String::new(),
            params: Vec::new(),
            rest_param: None,
            effect: Effect::Pure,
            calls: Vec::new(),
            replaces_existing: false,
            dependents: Vec::new(),
            issues: Vec::new(),
            examples: Vec::new(),
            regressions: Vec::new(),
            source_sha256: sha256_hex(source),
        };
        let parsed = match parse_definition(source, self) {
            Ok(parsed) => parsed,
            Err(error) => {
                let code = match error.kind {
                    ErrorKind::Parse => "parse",
                    ErrorKind::Limit => "limit",
                    _ => "syntax",
                };
                report.issues.push(CheckIssue {
                    code: code.into(),
                    message: error.message,
                });
                return report;
            }
        };
        let name = parsed.compiled.name.to_string();
        report.name = Some(name.clone());
        report.doc = parsed.compiled.doc.clone();
        report.params = parsed.compiled.params.iter().map(|p| p.to_string()).collect();
        report.rest_param = parsed.compiled.rest.as_ref().map(|r| r.to_string());
        report.calls = parsed.calls.iter().cloned().collect();
        report.replaces_existing = self.contains(&name);
        report.dependents = self.dependents(&name).into_iter().collect();

        if !parsed.unknown.is_empty() {
            report.issues.push(CheckIssue {
                code: "unknown_names".into(),
                message: format!(
                    "unknown names: {}. Use builtins, parameters, let bindings, or accepted definitions.",
                    parsed.unknown.iter().cloned().collect::<Vec<_>>().join(", ")
                ),
            });
        }
        if examples.is_empty() {
            report.issues.push(CheckIssue {
                code: "examples".into(),
                message: "add at least one example: {\"args\": [...], \"expect\": ...}".into(),
            });
        }
        if examples.len() > MAX_EXAMPLES {
            report.issues.push(CheckIssue {
                code: "limit".into(),
                message: format!("at most {MAX_EXAMPLES} examples"),
            });
        }
        for (index, example) in examples.iter().enumerate() {
            if example.expect.is_none() && example.expect_error.is_none() {
                report.issues.push(CheckIssue {
                    code: "examples".into(),
                    message: format!("example {index} needs \"expect\" or \"expect_error\""),
                });
            }
        }

        let mut candidate = self.clone();
        candidate.entries.insert(
            name.clone(),
            Entry {
                def: parsed,
                examples: examples.to_vec(),
            },
        );
        report.effect = candidate.effect_of(&name);

        if parsed_ok(&report) {
            for (index, example) in examples.iter().enumerate().take(MAX_EXAMPLES) {
                let result = candidate.run_example(&name, index, example);
                if !result.ok {
                    report.issues.push(CheckIssue {
                        code: "example_failed".into(),
                        message: format!(
                            "example {index} failed: {}",
                            result.mismatch.clone().unwrap_or_default()
                        ),
                    });
                }
                report.examples.push(result);
            }
            for dependent in &report.dependents {
                let Some(entry) = candidate.entries.get(dependent) else {
                    continue;
                };
                for (index, example) in entry.examples.iter().enumerate() {
                    let result = candidate.run_example(dependent, index, example);
                    if !result.ok {
                        report.issues.push(CheckIssue {
                            code: "regression".into(),
                            message: format!(
                                "{dependent} example {index} would break: {}",
                                result.mismatch.clone().unwrap_or_default()
                            ),
                        });
                        report.regressions.push(RegressionResult {
                            definition: dependent.clone(),
                            example: result,
                        });
                    }
                }
            }
        }
        report.ok = report.issues.is_empty();
        report
    }

    /// Runs one example of `name` in a sandbox.
    pub fn run_example(&self, name: &str, index: usize, example: &Example) -> ExampleResult {
        let options = CallOptions {
            fuel: EXAMPLE_FUEL,
            allow_writes: true,
            now_ms: example.now_ms.unwrap_or(0),
        };
        let outcome = self.call(name, &example.args, example.state.clone(), &options);
        let mut result = ExampleResult {
            index,
            ok: false,
            value: outcome.value.clone(),
            error: outcome.error.clone(),
            writes: outcome.writes.clone(),
            fuel_used: outcome.fuel_used,
            mismatch: None,
        };
        result.mismatch = match (&example.expect_error, &outcome.error) {
            (Some(expected), Some(error)) => {
                if error.message.contains(expected.as_str()) || error.kind.as_str() == expected {
                    None
                } else {
                    Some(format!("expected an error containing '{expected}', got: {error}"))
                }
            }
            (Some(expected), None) => Some(format!(
                "expected an error containing '{expected}', got {}",
                outcome.value.clone().unwrap_or(serde_json::Value::Null)
            )),
            (None, Some(error)) => Some(format!("raised {error}")),
            (None, None) => {
                let expected = example.expect.clone().unwrap_or(serde_json::Value::Null);
                let actual = outcome.value.clone().unwrap_or(serde_json::Value::Null);
                if !json_equal(&expected, &actual) {
                    Some(format!("expected {expected}, got {actual}"))
                } else {
                    match &example.expect_writes {
                        Some(writes) if !writes_equal(writes, &outcome.writes) => Some(format!(
                            "expected writes {}, got {}",
                            serde_json::to_string(writes).unwrap_or_default(),
                            serde_json::to_string(&outcome.writes).unwrap_or_default()
                        )),
                        _ => None,
                    }
                }
            }
        };
        result.ok = result.mismatch.is_none();
        result
    }

    /// The stored examples of an accepted definition.
    pub fn examples_of(&self, name: &str) -> Option<&[Example]> {
        self.entries.get(name).map(|e| e.examples.as_slice())
    }

    /// The source of an accepted definition.
    pub fn source_of(&self, name: &str) -> Option<&str> {
        self.entries.get(name).map(|e| e.def.source.as_str())
    }
}

fn parsed_ok(report: &CheckReport) -> bool {
    !report
        .issues
        .iter()
        .any(|i| matches!(i.code.as_str(), "parse" | "syntax" | "unknown_names" | "limit"))
}

fn writes_equal(expected: &[StateWrite], actual: &[StateWrite]) -> bool {
    let mut expected = expected.to_vec();
    expected.sort_by(|a, b| a.key.cmp(&b.key));
    expected.len() == actual.len()
        && expected.iter().zip(actual).all(|(e, a)| {
            e.key == a.key
                && match (&e.value, &a.value) {
                    (Some(x), Some(y)) => json_equal(x, y),
                    (None, None) => true,
                    _ => false,
                }
        })
}

fn finish(result: Result<Value, WorldError>, txn: StateTxn, fuel_used: u64, effect: Effect) -> CallOutcome {
    match result.and_then(|v| v.to_json()) {
        Ok(value) => CallOutcome {
            ok: true,
            value: Some(value),
            error: None,
            writes: txn.writes(),
            fuel_used,
            effect,
        },
        Err(error) => CallOutcome {
            ok: false,
            value: None,
            error: Some(error),
            writes: Vec::new(),
            fuel_used,
            effect,
        },
    }
}
