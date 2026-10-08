//! Declarative application records and screens, independent of any UI framework.
use crate::application_functions::Program;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FieldType {
    String,
    Number,
    Boolean,
    Reference,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Field {
    pub kind: FieldType,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub references: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Model {
    pub fields: BTreeMap<String, Field>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScreenKind {
    Table,
    Form,
    Dashboard,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Screen {
    pub id: String,
    pub title: String,
    pub kind: ScreenKind,
    pub model: String,
    pub fields: Vec<String>,
    #[serde(default)]
    pub submit_function: Option<String>,
    #[serde(default)]
    pub delete_function: Option<String>,
}

fn identifier(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

pub fn validate_models(program: &Program) -> Result<(), String> {
    if program.models.len() > 32 || program.screens.len() > 32 {
        return Err("application supports at most 32 models and screens".into());
    }
    for (name, model) in &program.models {
        if !identifier(name) || model.fields.len() > 64 {
            return Err("invalid model name or more than 64 fields".into());
        }
        for (name, field) in &model.fields {
            if !identifier(name) || name == "id" {
                return Err("invalid field name; id is supplied by the record contract".into());
            }
            match (&field.kind, &field.references) {
                (FieldType::Reference, Some(target)) if program.models.contains_key(target) => {}
                (FieldType::Reference, _) => {
                    return Err("reference requires an existing model".into())
                }
                (_, Some(_)) => return Err("only reference fields accept references".into()),
                _ => {}
            }
        }
    }
    let mut screens = BTreeSet::new();
    for screen in &program.screens {
        if !identifier(&screen.id)
            || !screens.insert(&screen.id)
            || screen.title.is_empty()
            || screen.title.len() > 256
            || screen.fields.len() > 64
        {
            return Err("invalid screen identity, title or field count".into());
        }
        let model = program
            .models
            .get(&screen.model)
            .ok_or("screen model missing")?;
        let mut fields = BTreeSet::new();
        for field in &screen.fields {
            if (field != "id" && !model.fields.contains_key(field)) || !fields.insert(field) {
                return Err("screen field missing or repeated".into());
            }
        }
        for function in [&screen.submit_function, &screen.delete_function]
            .into_iter()
            .flatten()
        {
            if !program.functions.contains_key(function) {
                return Err("screen function missing".into());
            }
        }
        if matches!(screen.kind, ScreenKind::Form) && screen.submit_function.is_none() {
            return Err("form requires submit_function".into());
        }
    }
    Ok(())
}

/// Adding optional fields or empty models is safe. Other changes require an
/// explicit migration evaluated by the controller before installing the program.
pub fn validate_schema_update(previous: &Program, next: &Program) -> Result<(), String> {
    for (name, model) in &previous.models {
        let updated = next
            .models
            .get(name)
            .ok_or("model removal requires migration")?;
        for (field, definition) in &model.fields {
            let compatible = updated.fields.get(field).is_some_and(|next| {
                next.kind == definition.kind
                    && next.references == definition.references
                    && (!next.required || definition.required)
            });
            if !compatible {
                return Err("field removal or alteration requires migration".into());
            }
        }
        for (field, definition) in &updated.fields {
            if !model.fields.contains_key(field) && definition.required {
                return Err("adding a required field requires migration".into());
            }
        }
    }
    Ok(())
}

/// Records are stored as {"records":{"model":[{"id":"stable-id", ...}]}}.
/// Other top-level state is preserved. Unknown models and fields are refused.
pub fn validate_state(program: &Program, state: &Value) -> Result<(), String> {
    if program.models.is_empty() {
        return Ok(());
    }
    let root = state.as_object().ok_or("model state requires an object")?;
    let Some(records) = root.get("records") else {
        return Ok(());
    };
    let records = records.as_object().ok_or("records requires an object")?;
    let mut identities: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for (name, values) in records {
        let model = program
            .models
            .get(name)
            .ok_or("state contains undeclared model")?;
        let rows = values.as_array().ok_or("model records requires an array")?;
        if rows.len() > 1024 {
            return Err("model exceeds 1024 records".into());
        }
        let mut ids = BTreeSet::new();
        for row in rows {
            let row = row.as_object().ok_or("record requires an object")?;
            let id = row
                .get("id")
                .and_then(Value::as_str)
                .ok_or("record requires string id")?;
            if id.is_empty()
                || id.len() > 128
                || !id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
                || !ids.insert(id)
            {
                return Err("invalid or duplicate record id".into());
            }
            for key in row.keys() {
                if key != "id" && !model.fields.contains_key(key) {
                    return Err(format!("undeclared record field: {name}.{key}"));
                }
            }
            for (field, definition) in &model.fields {
                let value = row.get(field).filter(|v| !v.is_null());
                if definition.required && value.is_none() {
                    return Err(format!("required field missing: {name}.{field}"));
                }
                if let Some(value) = value {
                    let valid = match definition.kind {
                        FieldType::String | FieldType::Reference => value.is_string(),
                        FieldType::Number => value.is_number(),
                        FieldType::Boolean => value.is_boolean(),
                    };
                    if !valid {
                        return Err(format!("wrong field type: {name}.{field}"));
                    }
                }
            }
        }
        identities.insert(name, ids);
    }
    for (name, values) in records {
        for row in values.as_array().ok_or("model records requires an array")? {
            for (field, definition) in &program.models[name].fields {
                if let (Some(target), Some(id)) = (
                    &definition.references,
                    row.get(field).and_then(Value::as_str),
                ) {
                    if !identities
                        .get(target.as_str())
                        .is_some_and(|ids| ids.contains(id))
                    {
                        return Err(format!("reference target missing: {name}.{field}"));
                    }
                }
            }
        }
    }
    Ok(())
}

pub(crate) fn records(state: &Value, model: &str) -> Result<Value, String> {
    Ok(state
        .get("records")
        .and_then(|v| v.get(model))
        .cloned()
        .unwrap_or_else(|| json!([])))
}

pub(crate) fn upsert(state: &Value, model: &str, record: Value) -> Result<Value, String> {
    let id = record
        .get("id")
        .and_then(Value::as_str)
        .ok_or("record requires string id")?;
    let mut rows = records(state, model)?
        .as_array()
        .ok_or("records requires array")?
        .clone();
    if let Some(index) = rows
        .iter()
        .position(|v| v.get("id").and_then(Value::as_str) == Some(id))
    {
        rows[index] = record;
    } else {
        rows.push(record);
    }
    write_records(state, model, rows)
}

pub(crate) fn delete(state: &Value, model: &str, id: Value) -> Result<Value, String> {
    let id = id.as_str().ok_or("delete requires string id")?;
    let mut rows = records(state, model)?
        .as_array()
        .ok_or("records requires array")?
        .clone();
    let before = rows.len();
    rows.retain(|v| v.get("id").and_then(Value::as_str) != Some(id));
    if rows.len() == before {
        return Err("record to delete not found".into());
    }
    write_records(state, model, rows)
}

fn write_records(state: &Value, model: &str, rows: Vec<Value>) -> Result<Value, String> {
    let mut next = state.clone();
    let root = next
        .as_object_mut()
        .ok_or("record operations require object state")?;
    let records = root
        .entry("records")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or("records requires object")?;
    records.insert(model.into(), Value::Array(rows));
    Ok(next)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application_functions::{execute, migrate_state, validate, Expr, PROGRAM_SCHEMA};

    fn tracker() -> Program {
        serde_json::from_value(json!({
            "schema":PROGRAM_SCHEMA,
            "models":{"customers":{"fields":{"name":{"kind":"string","required":true}}}},
            "screens":[{"id":"customers","title":"Customers","kind":"form","model":"customers","fields":["name"],"submit_function":"save"}],
            "functions":{
                "save":{"output":{"op":"input","pointer":""},"next_state":{"op":"record_upsert","model":"customers","record":{"op":"input","pointer":""}}},
                "list":{"output":{"op":"records","model":"customers"}},
                "delete":{"output":{"op":"input","pointer":""},"next_state":{"op":"record_delete","model":"customers","id":{"op":"input","pointer":""}}}
            }
        })).unwrap()
    }

    #[test]
    fn tracker_crud_preserves_unrelated_state_and_stable_identity() {
        let program = tracker();
        let (_, first) = execute(
            &program,
            "save",
            &json!({"id":"customer-1","name":"Ada"}),
            &json!({"settings":{"theme":"light"}}),
        )
        .unwrap();
        let (_, updated) = execute(
            &program,
            "save",
            &json!({"id":"customer-1","name":"Ada Lovelace"}),
            &first,
        )
        .unwrap();
        assert_eq!(
            execute(&program, "list", &Value::Null, &updated).unwrap().0,
            json!([{"id":"customer-1","name":"Ada Lovelace"}])
        );
        assert_eq!(updated["settings"], json!({"theme":"light"}));
        let (_, deleted) = execute(&program, "delete", &json!("customer-1"), &updated).unwrap();
        assert_eq!(
            execute(&program, "list", &Value::Null, &deleted).unwrap().0,
            json!([])
        );
        assert!(execute(&program, "delete", &json!("customer-1"), &deleted).is_err());
    }

    #[test]
    fn invalid_records_and_dangling_relationships_cannot_commit() {
        let mut program = tracker();
        for row in [
            json!({"id":"c1"}),
            json!({"id":"c1","name":12}),
            json!({"id":"c1","name":"Ada","unknown":true}),
        ] {
            assert!(
                execute(&program, "save", &row, &json!({})).is_err(),
                "invalid record accepted: {row}"
            );
        }
        program.models.insert("reminders".into(),serde_json::from_value(json!({"fields":{"customer":{"kind":"reference","references":"customers","required":true}}})).unwrap());
        let state = json!({"records":{"customers":[{"id":"c1","name":"Ada"}],"reminders":[{"id":"r1","customer":"c1"}]}});
        validate_state(&program, &state).unwrap();
        assert!(execute(&program, "delete", &json!("c1"), &state)
            .unwrap_err()
            .contains("reference target"));
        assert!(validate_state(
            &program,
            &json!({"records":{"customers":[{"id":"c1","name":"Ada"},{"id":"c1","name":"Ada"}]}})
        )
        .is_err());
    }

    #[test]
    fn extending_tracker_preserves_records_but_schema_breaks_require_migration() {
        let previous = tracker();
        let state = json!({"records":{"customers":[{"id":"c1","name":"Ada"}]}});
        let mut next = tracker();
        next.models.get_mut("customers").unwrap().fields.insert(
            "follow_up".into(),
            Field {
                kind: FieldType::String,
                required: false,
                references: None,
            },
        );
        next.models.insert(
            "reminders".into(),
            Model {
                fields: BTreeMap::new(),
            },
        );
        validate_schema_update(&previous, &next).unwrap();
        validate_state(&next, &state).unwrap();
        next.models
            .get_mut("customers")
            .unwrap()
            .fields
            .get_mut("follow_up")
            .unwrap()
            .required = true;
        assert!(validate_schema_update(&previous, &next)
            .unwrap_err()
            .contains("migration"));
        assert!(validate_state(&next, &state).is_err());
        let migration: Expr=serde_json::from_value(json!({"op":"literal","value":{"records":{"customers":[{"id":"c1","name":"Ada","follow_up":"tomorrow"}]}}})).unwrap();
        let migrated = migrate_state(&next, &migration, &state).unwrap();
        assert_eq!(migrated["records"]["customers"][0]["id"], "c1");
        next.models
            .get_mut("customers")
            .unwrap()
            .fields
            .remove("name");
        assert!(validate_schema_update(&previous, &next).is_err());
    }

    #[test]
    fn screens_and_record_expressions_require_real_model_bindings() {
        let mut program = tracker();
        program.screens[0].fields.push("missing".into());
        assert!(validate(&program).is_err());
        program.screens.clear();
        program.models.clear();
        assert!(validate(&program).unwrap_err().contains("model missing"));
    }
}
