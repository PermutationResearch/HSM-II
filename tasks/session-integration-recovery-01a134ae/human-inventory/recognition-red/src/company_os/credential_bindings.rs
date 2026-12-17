//! Declarative, metadata-only references from vault credentials to outbound
//! request locations. Values are resolved only at dispatch time.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CredentialBinding {
    pub credential_provider_key: String,
    pub target: CredentialBindingTarget,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum CredentialBindingTarget {
    Header {
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        prefix: Option<String>,
    },
    Query {
        name: String,
    },
    JsonField {
        pointer: String,
    },
}

impl CredentialBinding {
    pub(crate) fn normalized(mut self) -> Self {
        self.credential_provider_key = self.credential_provider_key.trim().to_ascii_lowercase();
        match &mut self.target {
            CredentialBindingTarget::Header { name, .. } => *name = name.trim().to_string(),
            CredentialBindingTarget::Query { name } => *name = name.trim().to_string(),
            CredentialBindingTarget::JsonField { pointer } => *pointer = pointer.trim().to_string(),
        }
        self
    }

    pub(crate) fn target_identity(&self) -> String {
        match &self.target {
            CredentialBindingTarget::Header { name, .. } => {
                format!("header:{}", name.to_ascii_lowercase())
            }
            CredentialBindingTarget::Query { name } => {
                format!("query:{}", name.to_ascii_lowercase())
            }
            CredentialBindingTarget::JsonField { pointer } => format!("json:{pointer}"),
        }
    }
}

pub(crate) fn validate_bindings(bindings: &[CredentialBinding]) -> Result<(), String> {
    if bindings.len() > 16 {
        return Err("at most 16 credential bindings are allowed".to_string());
    }
    let mut targets = std::collections::HashSet::new();
    for binding in bindings {
        let key = binding.credential_provider_key.trim();
        if key.is_empty() || key.len() > 128 || key.chars().any(char::is_control) {
            return Err(
                "credentialProviderKey must be at most 128 printable characters".to_string(),
            );
        }
        match &binding.target {
            CredentialBindingTarget::Header { name, prefix } => {
                let normalized = name.trim().to_ascii_lowercase();
                if normalized.parse::<reqwest::header::HeaderName>().is_err()
                    || matches!(
                        normalized.as_str(),
                        "host"
                            | "content-length"
                            | "connection"
                            | "transfer-encoding"
                            | "proxy-authorization"
                            | "cookie"
                            | "set-cookie"
                    )
                {
                    return Err("credential header name is invalid or security-sensitive".into());
                }
                if prefix
                    .as_ref()
                    .is_some_and(|value| value.len() > 128 || value.chars().any(char::is_control))
                {
                    return Err(
                        "credential header prefix must be printable and at most 128 bytes".into(),
                    );
                }
                if prefix
                    .as_ref()
                    .is_some_and(|value| reqwest::header::HeaderValue::from_str(value).is_err())
                {
                    return Err("credential header prefix is invalid".into());
                }
            }
            CredentialBindingTarget::Query { name } => {
                let name = name.trim();
                if name.is_empty() || name.len() > 128 || name.chars().any(char::is_control) {
                    return Err(
                        "credential query name must be at most 128 printable characters".into(),
                    );
                }
            }
            CredentialBindingTarget::JsonField { pointer } => {
                if decode_json_pointer(pointer).is_none() {
                    return Err(
                        "credential JSON field pointer must be a valid absolute JSON Pointer"
                            .into(),
                    );
                }
            }
        }
        if !targets.insert(binding.target_identity()) {
            return Err("credential bindings must use distinct request targets".into());
        }
    }
    Ok(())
}

pub(crate) fn schema_without_binding_inputs(
    schema: &Value,
    bindings: &[CredentialBinding],
) -> Value {
    let mut schema = schema.clone();
    for binding in bindings {
        let segments = match &binding.target {
            CredentialBindingTarget::Query { name } => vec![name.trim().to_string()],
            CredentialBindingTarget::JsonField { pointer } => {
                let Some(segments) = decode_json_pointer(pointer) else {
                    continue;
                };
                segments
            }
            CredentialBindingTarget::Header { .. } => continue,
        };
        remove_schema_property(&mut schema, &segments);
    }
    schema
}

fn remove_schema_property(schema: &mut Value, segments: &[String]) {
    if segments.is_empty() {
        return;
    }
    let mut current = schema;
    for segment in &segments[..segments.len() - 1] {
        let Some(next) = current
            .get_mut("properties")
            .and_then(Value::as_object_mut)
            .and_then(|properties| properties.get_mut(segment))
        else {
            return;
        };
        current = next;
    }
    let Some(properties) = current.get_mut("properties").and_then(Value::as_object_mut) else {
        return;
    };
    let field = segments.last().expect("nonempty schema path");
    properties.remove(field);
    if let Some(required) = current.get_mut("required").and_then(Value::as_array_mut) {
        required.retain(|value| value.as_str() != Some(field));
    }
}

pub(crate) fn apply_binding_value(
    binding: &CredentialBinding,
    secret: &str,
    url: &mut String,
    body: &mut Value,
    headers: &mut Vec<(reqwest::header::HeaderName, reqwest::header::HeaderValue)>,
) -> Result<(), String> {
    match &binding.target {
        CredentialBindingTarget::Header { name, prefix } => {
            let value = format!("{}{}", prefix.as_deref().unwrap_or(""), secret);
            let header_name = reqwest::header::HeaderName::from_bytes(name.trim().as_bytes())
                .map_err(|_| "credential header name is invalid".to_string())?;
            let header_value = reqwest::header::HeaderValue::from_str(&value)
                .map_err(|_| "credential header value is invalid".to_string())?;
            if headers.iter().any(|(existing, _)| existing == &header_name) {
                return Err("credential header conflicts with another request header".to_string());
            }
            headers.push((header_name, header_value));
        }
        CredentialBindingTarget::Query { name } => {
            let mut parsed = url::Url::parse(url)
                .map_err(|_| "credential query target requires an absolute URL".to_string())?;
            if parsed
                .query_pairs()
                .any(|(existing, _)| existing == name.trim())
            {
                return Err(
                    "credential query target conflicts with an existing query parameter"
                        .to_string(),
                );
            }
            parsed.query_pairs_mut().append_pair(name.trim(), secret);
            *url = parsed.into();
        }
        CredentialBindingTarget::JsonField { pointer } => {
            let segments = decode_json_pointer(pointer)
                .ok_or_else(|| "credential JSON field pointer is invalid".to_string())?;
            insert_json_pointer(body, &segments, secret)?;
        }
    }
    Ok(())
}

pub(crate) fn redact_bound_secrets(text: &str, secrets: &[String]) -> String {
    let mut redacted = text.to_string();
    for secret in secrets.iter().filter(|secret| !secret.is_empty()) {
        redacted = redacted.replace(secret, "[redacted]");
        let json_escaped = serde_json::to_string(secret).ok().and_then(|value| {
            value
                .get(1..value.len().saturating_sub(1))
                .map(str::to_string)
        });
        if let Some(encoded) = json_escaped.filter(|encoded| !encoded.is_empty()) {
            redacted = redacted.replace(&encoded, "[redacted]");
        }
        let encoded_query = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("credential", secret)
            .finish()
            .split_once('=')
            .map(|(_, value)| value.to_string());
        if let Some(encoded) = encoded_query.filter(|encoded| !encoded.is_empty()) {
            redacted = redacted.replace(&encoded, "[redacted]");
        }
    }
    redacted
}

fn decode_json_pointer(pointer: &str) -> Option<Vec<String>> {
    if pointer.is_empty() || !pointer.starts_with('/') || pointer.len() > 512 {
        return None;
    }
    pointer
        .split('/')
        .skip(1)
        .map(|segment| {
            let mut decoded = String::with_capacity(segment.len());
            let mut chars = segment.chars();
            while let Some(character) = chars.next() {
                if character != '~' {
                    decoded.push(character);
                    continue;
                }
                match chars.next()? {
                    '0' => decoded.push('~'),
                    '1' => decoded.push('/'),
                    _ => return None,
                }
            }
            Some(decoded)
        })
        .collect()
}

fn insert_json_pointer(body: &mut Value, segments: &[String], secret: &str) -> Result<(), String> {
    if segments.is_empty() {
        return Err("credential JSON field pointer cannot replace the whole request body".into());
    }
    if !body.is_object() {
        *body = Value::Object(Map::new());
    }
    let mut current = body;
    for segment in &segments[..segments.len() - 1] {
        let object = current
            .as_object_mut()
            .ok_or_else(|| "credential JSON field parent is not an object".to_string())?;
        current = object
            .entry(segment.clone())
            .or_insert_with(|| Value::Object(Map::new()));
    }
    let object = current
        .as_object_mut()
        .ok_or_else(|| "credential JSON field parent is not an object".to_string())?;
    let leaf = segments.last().expect("nonempty JSON Pointer segments");
    if object.contains_key(leaf) {
        return Err("credential JSON field conflicts with a caller-supplied request field".into());
    }
    object.insert(leaf.clone(), Value::String(secret.to_string()));
    Ok(())
}
