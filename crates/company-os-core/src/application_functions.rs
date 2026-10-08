//! Bounded, deterministic application functions. Evaluation has no effects.
use crate::application_models::{self, Model, Screen};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

pub const PROGRAM_SCHEMA: &str = "hsm.company_os.application.v1";
pub const MAX_VALUE_BYTES: usize = 64 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Expr {
    Records {
        model: String,
    },
    RecordUpsert {
        model: String,
        record: Box<Expr>,
    },
    RecordDelete {
        model: String,
        id: Box<Expr>,
    },
    Literal {
        value: Value,
    },
    Input {
        pointer: String,
    },
    State {
        pointer: String,
    },
    Add {
        left: Box<Expr>,
        right: Box<Expr>,
    },
    Concat {
        items: Vec<Expr>,
    },
    Object {
        fields: BTreeMap<String, Expr>,
    },
    Array {
        items: Vec<Expr>,
    },
    If {
        condition: Box<Expr>,
        then: Box<Expr>,
        otherwise: Box<Expr>,
    },
    Equal {
        left: Box<Expr>,
        right: Box<Expr>,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Function {
    pub output: Expr,
    #[serde(default)]
    pub next_state: Option<Expr>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Program {
    pub schema: String,
    pub functions: BTreeMap<String, Function>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub models: BTreeMap<String, Model>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub screens: Vec<Screen>,
}

fn bounded(value: &Value) -> Result<(), String> {
    if serde_json::to_vec(value).map_err(|e| e.to_string())?.len() > MAX_VALUE_BYTES {
        return Err("application value exceeds 64 KiB".into());
    }
    Ok(())
}

fn valid_pointer(pointer: &str) -> bool {
    (pointer.is_empty() || pointer.starts_with('/'))
        && pointer
            .split('~')
            .skip(1)
            .all(|part| part.starts_with('0') || part.starts_with('1'))
}

fn validate_expr(expr: &Expr, depth: usize, nodes: &mut usize) -> Result<(), String> {
    *nodes += 1;
    if depth > 32 || *nodes > 1024 {
        return Err("application expression exceeds depth 32 or node budget 1024".into());
    }
    match expr {
        Expr::Records { model } => validate_model_name(model)?,
        Expr::RecordUpsert { model, record } => {
            validate_model_name(model)?;
            validate_expr(record, depth + 1, nodes)?;
        }
        Expr::RecordDelete { model, id } => {
            validate_model_name(model)?;
            validate_expr(id, depth + 1, nodes)?;
        }
        Expr::Literal { value } => bounded(value)?,
        Expr::Input { pointer } | Expr::State { pointer } => {
            if !valid_pointer(pointer) || pointer.len() > MAX_VALUE_BYTES {
                return Err("invalid or oversized JSON pointer".into());
            }
        }
        Expr::Add { left, right } | Expr::Equal { left, right } => {
            validate_expr(left, depth + 1, nodes)?;
            validate_expr(right, depth + 1, nodes)?;
        }
        Expr::Concat { items } | Expr::Array { items } => {
            for item in items {
                validate_expr(item, depth + 1, nodes)?;
            }
        }
        Expr::Object { fields } => {
            for (key, expr) in fields {
                if key.len() > MAX_VALUE_BYTES {
                    return Err("oversized object key".into());
                }
                validate_expr(expr, depth + 1, nodes)?;
            }
        }
        Expr::If {
            condition,
            then,
            otherwise,
        } => {
            for expr in [condition, then, otherwise] {
                validate_expr(expr, depth + 1, nodes)?;
            }
        }
    }
    Ok(())
}

fn validate_model_name(model: &str) -> Result<(), String> {
    if model.is_empty()
        || model.len() > 128
        || !model
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
    {
        return Err("invalid record model name".into());
    }
    Ok(())
}

fn validate_model_bindings(expr: &Expr, program: &Program) -> Result<(), String> {
    match expr {
        Expr::Records { model } => {
            if !program.models.contains_key(model) {
                return Err("record expression model missing".into());
            }
        }
        Expr::RecordUpsert { model, record } => {
            if !program.models.contains_key(model) {
                return Err("record expression model missing".into());
            }
            validate_model_bindings(record, program)?;
        }
        Expr::RecordDelete { model, id } => {
            if !program.models.contains_key(model) {
                return Err("record expression model missing".into());
            }
            validate_model_bindings(id, program)?;
        }
        Expr::Add { left, right } | Expr::Equal { left, right } => {
            validate_model_bindings(left, program)?;
            validate_model_bindings(right, program)?;
        }
        Expr::Concat { items } | Expr::Array { items } => {
            for item in items {
                validate_model_bindings(item, program)?;
            }
        }
        Expr::Object { fields } => {
            for item in fields.values() {
                validate_model_bindings(item, program)?;
            }
        }
        Expr::If {
            condition,
            then,
            otherwise,
        } => {
            for item in [condition, then, otherwise] {
                validate_model_bindings(item, program)?;
            }
        }
        _ => {}
    }
    Ok(())
}

pub fn validate(program: &Program) -> Result<(), String> {
    if program.schema != PROGRAM_SCHEMA
        || program.functions.is_empty()
        || program.functions.len() > 64
    {
        return Err("application requires the supported schema and 1..64 functions".into());
    }
    application_models::validate_models(program)?;
    let mut nodes = 0;
    for (name, function) in &program.functions {
        if name.is_empty() || name.len() > 128 {
            return Err("invalid function name".into());
        }
        validate_expr(&function.output, 1, &mut nodes)?;
        validate_model_bindings(&function.output, program)?;
        if let Some(expr) = &function.next_state {
            validate_expr(expr, 1, &mut nodes)?;
            validate_model_bindings(expr, program)?;
        }
    }
    Ok(())
}

fn evaluate(expr: &Expr, input: &Value, state: &Value) -> Result<Value, String> {
    let eval = |expr: &Expr| evaluate(expr, input, state);
    let value = match expr {
        Expr::Records { model } => application_models::records(state, model)?,
        Expr::RecordUpsert { model, record } => {
            application_models::upsert(state, model, eval(record)?)?
        }
        Expr::RecordDelete { model, id } => application_models::delete(state, model, eval(id)?)?,
        Expr::Literal { value } => value.clone(),
        Expr::Input { pointer } => input
            .pointer(pointer)
            .cloned()
            .ok_or_else(|| format!("input pointer missing: {pointer}"))?,
        Expr::State { pointer } => state
            .pointer(pointer)
            .cloned()
            .ok_or_else(|| format!("state pointer missing: {pointer}"))?,
        Expr::Add { left, right } => {
            let left = eval(left)?;
            let right = eval(right)?;
            if let (Some(a), Some(b)) = (left.as_i64(), right.as_i64()) {
                Value::from(a.checked_add(b).ok_or("integer addition overflow")?)
            } else if let (Some(a), Some(b)) = (left.as_u64(), right.as_u64()) {
                Value::from(a.checked_add(b).ok_or("integer addition overflow")?)
            } else if left.is_f64() || right.is_f64() {
                let a = left.as_f64().ok_or("add requires numbers")?;
                let b = right.as_f64().ok_or("add requires numbers")?;
                Value::Number(serde_json::Number::from_f64(a + b).ok_or("non-finite addition")?)
            } else {
                return Err("add requires compatible numbers".into());
            }
        }
        Expr::Equal { left, right } => Value::Bool(eval(left)? == eval(right)?),
        Expr::Concat { items } => {
            let mut result = String::new();
            for item in items {
                let value = eval(item)?;
                result.push_str(value.as_str().ok_or("concat requires strings")?);
                if result.len() > MAX_VALUE_BYTES {
                    return Err("concat exceeds 64 KiB".into());
                }
            }
            Value::String(result)
        }
        Expr::Array { items } => {
            let mut values = Vec::new();
            for item in items {
                values.push(eval(item)?);
                bounded(&Value::Array(values.clone()))?;
            }
            Value::Array(values)
        }
        Expr::Object { fields } => {
            let mut values = serde_json::Map::new();
            for (key, expr) in fields {
                values.insert(key.clone(), eval(expr)?);
                bounded(&Value::Object(values.clone()))?;
            }
            Value::Object(values)
        }
        Expr::If {
            condition,
            then,
            otherwise,
        } => {
            if eval(condition)?
                .as_bool()
                .ok_or("if requires boolean condition")?
            {
                eval(then)?
            } else {
                eval(otherwise)?
            }
        }
    };
    bounded(&value)?;
    Ok(value)
}

/// Both expressions observe the old state; errors return no partial state.
pub fn execute(
    program: &Program,
    name: &str,
    input: &Value,
    state: &Value,
) -> Result<(Value, Value), String> {
    validate(program)?;
    bounded(input)?;
    bounded(state)?;
    application_models::validate_state(program, state)?;
    let function = program
        .functions
        .get(name)
        .ok_or("application function not found")?;
    let output = evaluate(&function.output, input, state)?;
    let next_state = function
        .next_state
        .as_ref()
        .map(|expr| evaluate(expr, input, state))
        .transpose()?
        .unwrap_or_else(|| state.clone());
    application_models::validate_state(program, &next_state)?;
    Ok((output, next_state))
}

/// Evaluate an explicit bounded migration before publishing a new schema.
pub fn migrate_state(program: &Program, expression: &Expr, state: &Value) -> Result<Value, String> {
    validate(program)?;
    bounded(state)?;
    validate_expr(expression, 1, &mut 0)?;
    validate_model_bindings(expression, program)?;
    let next = evaluate(expression, &Value::Null, state)?;
    application_models::validate_state(program, &next)?;
    Ok(next)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn program(function: Value) -> Program {
        serde_json::from_value(json!({"schema": PROGRAM_SCHEMA, "functions": {"run": function}}))
            .unwrap()
    }
    #[test]
    fn application_functions_preserve_state_and_extend_behavior() {
        let increment = json!({"op":"add","left":{"op":"state","pointer":""},"right":{"op":"input","pointer":"/amount"}});
        let first = program(json!({"output":increment,"next_state":increment}));
        let (output, state) = execute(&first, "run", &json!({"amount":2}), &json!(3)).unwrap();
        assert_eq!((output, state.clone()), (json!(5), json!(5)));
        let extended = program(
            json!({"output":{"op":"object","fields":{"total":{"op":"state","pointer":""}}}}),
        );
        assert_eq!(
            execute(&extended, "run", &Value::Null, &state).unwrap(),
            (json!({"total":5}), json!(5))
        );
    }
    #[test]
    fn application_functions_overflow_cannot_produce_a_state_update() {
        let p = program(
            json!({"output":{"op":"add","left":{"op":"literal","value":i64::MAX},"right":{"op":"literal","value":1}},"next_state":{"op":"literal","value":"changed"}}),
        );
        assert!(execute(&p, "run", &Value::Null, &json!("original"))
            .unwrap_err()
            .contains("overflow"));
    }
    #[test]
    fn application_functions_reject_unknown_operations_and_bounds() {
        assert!(serde_json::from_value::<Expr>(json!({"op":"execute_shell"})).is_err());
        let p = program(json!({"output":{"op":"input","pointer":""}}));
        assert!(execute(&p, "run", &json!("x".repeat(MAX_VALUE_BYTES)), &Value::Null).is_err());
        let mut deep = Expr::Literal { value: Value::Null };
        for _ in 0..32 {
            deep = Expr::Array { items: vec![deep] };
        }
        let p = Program {
            schema: PROGRAM_SCHEMA.into(),
            models: BTreeMap::new(),
            screens: Vec::new(),
            functions: BTreeMap::from([(
                "run".into(),
                Function {
                    output: deep,
                    next_state: None,
                },
            )]),
        };
        assert!(validate(&p).is_err());
        let p = program(
            json!({"output":{"op":"array","items":vec![json!({"op":"literal","value":null});1024]}}),
        );
        assert!(validate(&p).is_err());
    }
    #[test]
    fn application_functions_conditionals_only_evaluate_selected_branch() {
        let p = program(
            json!({"output":{"op":"if","condition":{"op":"equal","left":{"op":"input","pointer":""},"right":{"op":"literal","value":true}},"then":{"op":"concat","items":[{"op":"literal","value":"a"},{"op":"literal","value":"b"}]},"otherwise":{"op":"state","pointer":"/missing"}}}),
        );
        assert_eq!(
            execute(&p, "run", &json!(true), &Value::Null).unwrap().0,
            json!("ab")
        );
    }
    #[test]
    fn application_functions_refuse_nonfinite_numbers_and_oversized_results() {
        let p = program(
            json!({"output":{"op":"add","left":{"op":"input","pointer":""},"right":{"op":"input","pointer":""}}}),
        );
        assert!(execute(&p, "run", &json!(f64::MAX), &Value::Null)
            .unwrap_err()
            .contains("non-finite"));
        let p = program(
            json!({"output":{"op":"concat","items":[{"op":"input","pointer":""},{"op":"input","pointer":""}]}}),
        );
        assert!(execute(
            &p,
            "run",
            &json!("x".repeat(MAX_VALUE_BYTES / 2)),
            &Value::Null
        )
        .is_err());
        let p = program(json!({"output":{"op":"input","pointer":"/bad~2escape"}}));
        assert!(validate(&p).is_err());
    }
}
