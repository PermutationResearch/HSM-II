//! Shared Company OS tool scope and authenticated HTTP boundary helpers.

use futures_util::StreamExt;
use reqwest::Client;
use serde_json::Value;

const MAX_COMPANY_RESPONSE_BYTES: usize = 4 * 1024 * 1024;

tokio::task_local! {
    static COMPANY_TOOL_SCOPE: (String, String);
}

/// Bind default Company OS IDs to one async worker turn without mutating
/// process-global state or leaking across concurrent tasks.
pub async fn with_company_tool_scope<F>(
    company_id: impl Into<String>,
    task_id: impl Into<String>,
    future: F,
) -> F::Output
where
    F: std::future::Future,
{
    COMPANY_TOOL_SCOPE
        .scope((company_id.into(), task_id.into()), future)
        .await
}

pub(crate) fn scope_company_id() -> Option<String> {
    COMPANY_TOOL_SCOPE.try_with(|(cid, _)| cid.clone()).ok()
}

pub(crate) fn scope_task_id() -> Option<String> {
    COMPANY_TOOL_SCOPE.try_with(|(_, tid)| tid.clone()).ok()
}

pub(crate) fn resolve_task_id(params: &Value) -> Option<String> {
    params
        .get("task_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .or_else(|| std::env::var("HSM_COMPANY_TASK_ID").ok())
        .or_else(scope_task_id)
}

pub(crate) fn resolve_company_id_param(params: &Value) -> Option<String> {
    params
        .get("company_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .or_else(|| std::env::var("HSM_COMPANY_ID").ok())
        .or_else(scope_company_id)
}

pub(crate) fn company_api_base() -> String {
    std::env::var("HSM_COMPANY_API_BASE")
        .or_else(|_| std::env::var("HSM_API_URL"))
        .or_else(|_| std::env::var("HSM_HYPERGRAPH_URL"))
        .unwrap_or_else(|_| "http://127.0.0.1:3847".to_string())
        .trim_end_matches('/')
        .to_string()
}

pub(crate) fn nonempty_env_value(value: Option<String>) -> Option<String> {
    value
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

pub(crate) fn resolve_company_principal(env: impl Fn(&str) -> Option<String>) -> Option<String> {
    ["HSM_COMPANY_PRINCIPAL_TOKEN", "HSM_PRINCIPAL_TOKEN"]
        .into_iter()
        .find_map(|key| nonempty_env_value(env(key)))
}

pub(crate) fn resolve_company_bearer(env: impl Fn(&str) -> Option<String>) -> Option<String> {
    [
        "HSM_COMPANY_API_BEARER_TOKEN",
        "HSM_COMPANY_API_TOKEN",
        "HSM_COMPANY_API_BEARER",
    ]
    .into_iter()
    .find_map(|key| nonempty_env_value(env(key)))
}

pub(crate) fn apply_company_api_auth_values(
    mut request: reqwest::RequestBuilder,
    bearer: Option<&str>,
    principal: Option<&str>,
) -> reqwest::RequestBuilder {
    if let Some(token) = bearer {
        request = request.bearer_auth(token);
    }
    if let Some(token) = principal {
        request = request.header("x-hsm-principal-token", token);
    }
    request
}

/// Whether the host's ambient Company OS bearer may be attached to a tool
/// request. It is admitted only inside an admitted run: an active LLM gateway
/// scope or a bound company tool scope. Outside both, the request goes out
/// without the bearer and the API refuses it, unless the operator explicitly
/// sets `HSM_COMPANY_TOOL_ALLOW_AMBIENT_BEARER=1` for a legacy standalone
/// caller (review finding AG-4: in-process tools acted with the host's full
/// authority from any context).
pub(crate) fn ambient_bearer_admitted(
    env: impl Fn(&str) -> Option<String>,
    in_gateway_scope: bool,
    in_tool_scope: bool,
) -> bool {
    in_gateway_scope
        || in_tool_scope
        || env("HSM_COMPANY_TOOL_ALLOW_AMBIENT_BEARER").is_some_and(|value| value.trim() == "1")
}

pub(crate) fn scoped_company_bearer(env: impl Fn(&str) -> Option<String>) -> Option<String> {
    let admitted = ambient_bearer_admitted(
        &env,
        crate::company_os::model_gateway::peek_active().is_some(),
        scope_company_id().is_some(),
    );
    if !admitted {
        tracing::warn!(
            "company tool request outside an admitted run scope: ambient bearer withheld (set HSM_COMPANY_TOOL_ALLOW_AMBIENT_BEARER=1 only for a legacy standalone caller)"
        );
        return None;
    }
    resolve_company_bearer(env)
}

pub(crate) fn apply_company_bearer(request: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
    let bearer = scoped_company_bearer(|key| std::env::var(key).ok());
    let principal = resolve_company_principal(|key| std::env::var(key).ok());
    apply_company_api_auth_values(request, bearer.as_deref(), principal.as_deref())
}

pub(crate) fn company_client() -> Client {
    Client::builder()
        .timeout(std::time::Duration::from_secs(45))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .expect("reqwest client")
}

pub(crate) fn company_memory_http_client() -> Client {
    company_client()
}

pub(crate) async fn response_text_limited(
    response: reqwest::Response,
    max: usize,
) -> Result<String, String> {
    if let Some(length) = response.content_length() {
        if length > max as u64 {
            return Err(format!("response body exceeds {max} bytes"));
        }
    }
    let mut stream = response.bytes_stream();
    let mut buffer = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|error| error.to_string())?;
        if buffer.len().saturating_add(chunk.len()) > max {
            return Err(format!("response body exceeds {max} bytes"));
        }
        buffer.extend_from_slice(&chunk);
    }
    String::from_utf8(buffer).map_err(|error| error.to_string())
}

/// Resolve `company_id` and optional workforce `agent_id` via `GET …/llm-context`.
pub(crate) async fn resolve_from_llm_context(
    client: &Client,
    base: &str,
    task_id: &str,
) -> Result<(String, Option<String>), String> {
    let url = format!("{base}/api/company/tasks/{task_id}/llm-context");
    let response = apply_company_bearer(client.get(&url))
        .send()
        .await
        .map_err(|error| format!("llm-context request failed: {error}"))?;
    let status = response.status();
    let text = response_text_limited(response, MAX_COMPANY_RESPONSE_BYTES)
        .await
        .unwrap_or_default();
    if !status.is_success() {
        return Err(format!(
            "llm-context HTTP {}: {}",
            status.as_u16(),
            text.chars().take(400).collect::<String>()
        ));
    }
    let value: Value =
        serde_json::from_str(&text).map_err(|error| format!("llm-context JSON: {error}"))?;
    let company_id = value
        .get("company_id")
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| "llm-context missing company_id".to_string())?;
    let agent_id = value
        .get("agent_run_profile")
        .and_then(|profile| profile.get("agent_id"))
        .and_then(Value::as_str)
        .map(str::to_string);
    Ok((company_id, agent_id))
}

#[cfg(test)]
mod ambient_bearer_tests {
    use super::ambient_bearer_admitted;

    #[test]
    fn the_ambient_bearer_needs_an_admitted_scope_or_an_explicit_legacy_opt_in() {
        let no_env = |_: &str| None;
        assert!(!ambient_bearer_admitted(no_env, false, false));
        assert!(ambient_bearer_admitted(no_env, true, false));
        assert!(ambient_bearer_admitted(no_env, false, true));
        let opt_in = |_: &str| Some("1".to_string());
        assert!(ambient_bearer_admitted(opt_in, false, false));
        let wrong_value = |_: &str| Some("yes".to_string());
        assert!(!ambient_bearer_admitted(wrong_value, false, false));
    }
}
