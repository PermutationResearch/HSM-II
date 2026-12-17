use serde_json::{Value,Map};
const PRINCIPAL_TOKEN_HEADER: &str = "x-hsm-principal-token";
struct CompanyOsBinding { company_id:String,api_bearer_token:String,principal_token:String }
impl CompanyOsBinding { fn from_environment()->Result<Self,String>{Err("harness forbids host binding access".into())} async fn ensure_current(self)->Result<Self,String>{Err("harness forbids renewal".into())} }
#[derive(Debug)] enum RpcError {BadParams(String),Failed(String)}
enum RpcReply {Value(Value)}
impl RpcReply {fn value(v:&Value)->Result<Self,RpcError>{Ok(Self::Value(v.clone()))}}
mod methods {pub const READ_COMPANY_WORLD:&str="company.world.read";pub const MUTATE_COMPANY_WORLD:&str="company.world.mutate";}
#[derive(Clone)]
pub struct CompanySurfacesConfig {
    pub api_base: String,
    pub company_id: String,
    pub api_bearer_token: Option<String>,
    pub principal_token: Option<String>,
}

#[derive(Clone)]
struct CompanySurfacesClient {
    config: CompanySurfacesConfig,
    http: reqwest::Client,
}

impl CompanySurfacesClient {
    fn new(config: CompanySurfacesConfig) -> Self {
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(std::time::Duration::from_secs(15))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self { config, http }
    }

    fn url(&self, suffix: &str) -> String {
        format!(
            "{}/api/company/companies/{}/{}",
            self.config.api_base.trim_end_matches('/'),
            self.config.company_id,
            suffix.trim_start_matches('/')
        )
    }

    fn auth(&self, request: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        let request = if let Some(token) = &self.config.api_bearer_token {
            request.bearer_auth(token)
        } else {
            request
        };
        if let Some(token) = &self.config.principal_token {
            request.header(PRINCIPAL_TOKEN_HEADER, token)
        } else {
            request
        }
    }
}
const MAX_PUBLIC_TEXT_CHARS: usize = 8_192;
const REDACTED: &str = "[redacted by Company OS]";
pub fn sanitize_public_text(text: &str) -> String {
    let lower = text.to_ascii_lowercase();
    if [
        "authorization:",
        "bearer ",
        "private reasoning",
        "chain of thought",
        "sk-or-",
        "sk-proj-",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
    {
        return REDACTED.to_owned();
    }
    text.chars().take(MAX_PUBLIC_TEXT_CHARS).collect()
}

pub fn redact_json(value: Value) -> Value {
    match value {
        Value::Object(object) => Value::Object(redact_object(object)),
        Value::Array(values) => Value::Array(values.into_iter().map(redact_json).collect()),
        Value::String(text) => Value::String(sanitize_public_text(&text)),
        other => other,
    }
}

fn redact_object(object: Map<String, Value>) -> Map<String, Value> {
    object
        .into_iter()
        .map(|(key, value)| {
            let normalized = key
                .chars()
                .filter(|character| character.is_ascii_alphanumeric())
                .collect::<String>()
                .to_ascii_lowercase();
            let value = if matches!(
                normalized.as_str(),
                "token"
                    | "apikey"
                    | "authorization"
                    | "cookie"
                    | "password"
                    | "secret"
                    | "rawinput"
                    | "privatereasoning"
                    | "chainofthought"
            ) {
                Value::String(REDACTED.to_owned())
            } else {
                redact_json(value)
            };
            (key, value)
        })
        .collect()
}

mod records {
pub(super) fn record_uuid(value: &str) -> Result<uuid::Uuid, &'static str> {
    if value.len() != 36
        || value.bytes().enumerate().any(|(index, byte)| {
            if matches!(index, 8 | 13 | 18 | 23) {
                byte != b'-'
            } else {
                !byte.is_ascii_hexdigit()
            }
        })
    {
        return Err("A canonical UUID is required");
    }
    let id = uuid::Uuid::parse_str(value).map_err(|_| "A canonical UUID is required")?;
    if id.is_nil() {
        return Err("A non-empty UUID is required");
    }
    Ok(id)
}
}
#[path="/Users/cno/hyper-stigmergic-morphogenesisII/external/company-os-desktop/crates/engine/src/company_surfaces/world.rs"] mod world;
struct CompanySurfacesRpc {client:CompanySurfacesClient}
impl CompanySurfacesRpc {
fn new(config:CompanySurfacesConfig)->Self{Self{client:CompanySurfacesClient::new(config)}}
async fn handle(&self,method:&str,params:Value)->Result<RpcReply,RpcError>{let client=&self.client;match method {
            methods::READ_COMPANY_WORLD => {
                if params != serde_json::json!({}) {
                    return Err(RpcError::BadParams(
                        "World read accepts no target override".into(),
                    ));
                }
                RpcReply::value(
                    &client
                        .read_world_controls()
                        .await
                        .map_err(RpcError::Failed)?,
                )
            }
            methods::MUTATE_COMPANY_WORLD => {
                let action = serde_json::from_value(params)
                    .map_err(|error| RpcError::BadParams(error.to_string()))?;
                RpcReply::value(
                    &client
                        .mutate_world_controls(action)
                        .await
                        .map_err(RpcError::Failed)?,
                )
            }
_=>Err(RpcError::BadParams("unsupported".into()))}}}
