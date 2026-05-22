use axum::http::{HeaderValue, Method};
use tower_http::cors::{Any, CorsLayer};

fn parse_origins(raw: &str) -> Vec<HeaderValue> {
    raw.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .filter_map(|s| match s.parse::<HeaderValue>() {
            Ok(value) => Some(value),
            Err(_) => {
                eprintln!("[HSM-II] ignoring invalid CORS origin: {}", s);
                None
            }
        })
        .collect()
}

pub fn build_cors_layer<I>(env_var_name: &str, defaults: &[&str], methods: I) -> CorsLayer
where
    I: IntoIterator<Item = Method>,
{
    let methods: Vec<Method> = methods.into_iter().collect();
    let configured = std::env::var(env_var_name)
        .ok()
        .unwrap_or_else(|| defaults.join(","));
    let has_wildcard = configured.split(',').any(|s| s.trim() == "*");
    if has_wildcard {
        eprintln!(
            "[HSM-II] refusing wildcard CORS origin in {}; falling back to explicit defaults",
            env_var_name
        );
    }

    let configured_origins = if has_wildcard {
        Vec::new()
    } else {
        parse_origins(&configured)
    };
    let fallback = defaults.join(",");
    let origins = if configured_origins.is_empty() {
        parse_origins(&fallback)
    } else {
        configured_origins
    };

    CorsLayer::new()
        .allow_origin(origins)
        .allow_methods(methods)
        .allow_headers(Any)
}
