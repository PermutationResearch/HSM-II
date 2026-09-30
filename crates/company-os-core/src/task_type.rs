//! Task-type key: the stable label that groups recurring work, so later runs
//! of the same kind of task can be compared.
//!
//! The rule mirrors the `tasks_task_type_key_shape` check in migration
//! `20261001010000__task_type_key.sql`: lowercase ASCII letters, digits, `.`,
//! `_`, and `-`, starting with a letter or digit, at most 128 bytes. Template
//! ids from `config/company-os-task-templates.v1.json` (for example
//! `pm.resident-inbox-triage-daily`) are valid keys. Input that does not match
//! is refused, never rewritten: silently lowercasing or trimming characters
//! would merge or split groups without the caller knowing.

pub const TASK_TYPE_KEY_MAX_LEN: usize = 128;

/// Parse an optional caller-supplied key. Absent, empty, and whitespace-only
/// input mean "type unknown" and return `Ok(None)`; surrounding whitespace is
/// ignored; anything else must match the key shape exactly.
pub fn parse_task_type_key(raw: Option<&str>) -> Result<Option<String>, String> {
    let Some(key) = raw.map(str::trim).filter(|key| !key.is_empty()) else {
        return Ok(None);
    };
    if key.len() > TASK_TYPE_KEY_MAX_LEN {
        return Err(format!(
            "task_type_key must be at most {TASK_TYPE_KEY_MAX_LEN} characters"
        ));
    }
    let mut bytes = key.bytes();
    let starts_well = bytes
        .next()
        .is_some_and(|first| first.is_ascii_lowercase() || first.is_ascii_digit());
    let rest_ok = bytes.all(|byte| {
        byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'.' | b'_' | b'-')
    });
    if !(starts_well && rest_ok) {
        return Err(
            "task_type_key must use lowercase letters, digits, '.', '_' or '-' and start with a letter or digit (a template id such as pm.resident-inbox-triage-daily)"
                .into(),
        );
    }
    Ok(Some(key.to_owned()))
}
