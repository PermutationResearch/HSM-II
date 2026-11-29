//! Governance controls for the authored work-package lane.
//!
//! Bridges four gaps on every persisted receipt:
//! - **Agent identity/classification**: `actor` is verified against
//!   `company_agents` and `agent_bindings` and stamped with an `actor_kind`
//!   instead of being trusted as free text.
//! - **Scoped consent & delegation**: actions are checked against
//!   `company_delegations`; unscoped bearer access still works but is labeled
//!   `unscoped_bearer` on the receipt instead of passing silently.
//! - **Data minimization**: user-supplied JSON is passed through a
//!   deterministic redaction pass before analysis or persistence, so secrets
//!   never enter `governance_events` or task specs.
//! - **Transparency of auth mode**: receipts record whether the API ran with a
//!   bearer token or under the insecure no-auth bypass.

use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use regex::Regex;
use serde_json::{json, Value};
use sqlx::{Postgres, Row, Transaction};
use std::sync::OnceLock;
use uuid::Uuid;

/// Header every governed endpoint reads the principal token from. Defined once
/// so the auth guard and any bootstrap checks agree on the name.
pub const PRINCIPAL_TOKEN_HEADER: &str = "x-hsm-principal-token";

#[derive(Debug, Clone, serde::Serialize)]
pub struct PolicySetting {
    pub effective: bool,
    pub source: &'static str,
}

pub const SCOPE_DAEMON: &str = "work_packages:daemon";
pub const SCOPE_WORKFLOW: &str = "work_packages:workflow";
pub const SCOPE_HALO: &str = "work_packages:halo";
/// hsm-20f: lived privately in `work_package_api.rs` while every sibling
/// `work_packages:*` scope lived here, so the shared-runtime scope table in
/// `http_api.rs` could not name it and the two signing-key routes fell through
/// to the `company_root` catch-all — which the inventory reports as "no
/// explicit shared runtime scope rule". Enrolling and revoking a signing key is
/// an authority mutation; it must not inherit a wildcard scope.
pub const SCOPE_SIGNING_KEYS: &str = "work_packages:signing_keys";
pub const SCOPE_CONTEXT: &str = "work_packages:context_canvas";
pub const SCOPE_TASKS: &str = "company_os:tasks";
/// Authority to direct work to another Company OS agent. This is intentionally
/// narrower than `company_os:tasks`: a worker may update the task it owns
/// without gaining the power to assign work across the organization.
pub const SCOPE_ASSIGNMENTS: &str = "company_os:assignments";
pub const SCOPE_MEMORY: &str = "company_os:memory";
pub const SCOPE_CUSTOMERS: &str = "company_os:customers";
pub const SCOPE_TRACE_PROMOTION: &str = "company_os:trace_promotion";
pub const SCOPE_CONNECTORS: &str = "company_os:connectors";
pub const SCOPE_TOOLS: &str = "company_os:tools";
pub const SCOPE_OPENAPI: &str = "company_os:openapi";
pub const SCOPE_SCENARIO: &str = "company_os:scenario";
pub const SCOPE_POLICY: &str = "company_os:policy";
pub const SCOPE_WORKSPACE_FILES: &str = "company_os:workspace_files";
pub const SCOPE_SELF_IMPROVEMENT: &str = "company_os:self_improvement";
pub const SCOPE_VALIDATION: &str = "company_os:validation";
pub const SCOPE_ANY: &str = "*";

pub fn known_scopes() -> [&'static str; 19] {
    [
        SCOPE_DAEMON,
        SCOPE_WORKFLOW,
        SCOPE_HALO,
        SCOPE_SIGNING_KEYS,
        SCOPE_CONTEXT,
        SCOPE_TASKS,
        SCOPE_ASSIGNMENTS,
        SCOPE_MEMORY,
        SCOPE_CUSTOMERS,
        SCOPE_TRACE_PROMOTION,
        SCOPE_CONNECTORS,
        SCOPE_TOOLS,
        SCOPE_OPENAPI,
        SCOPE_SCENARIO,
        SCOPE_POLICY,
        SCOPE_WORKSPACE_FILES,
        SCOPE_SELF_IMPROVEMENT,
        SCOPE_VALIDATION,
        SCOPE_ANY,
    ]
}

const REDACT_KEY_NEEDLES: [&str; 23] = [
    "token",
    "secret",
    "password",
    "passwd",
    "api_key",
    "apikey",
    "authorization",
    "credential",
    "private_key",
    "access_key",
    "session_key",
    "access_token",
    "refresh_token",
    "id_token",
    "client_secret",
    "webhook_secret",
    "signing_secret",
    "private_key_pem",
    "aws_secret_access_key",
    "secret_access_key",
    "bearer_token",
    "oauth_token",
    "database_password",
];

const REDACT_VALUE_PREFIXES: [&str; 20] = [
    "sk-",
    "sk_live_",
    "sk_test_",
    "ghp_",
    "gho_",
    "ghs_",
    "github_pat_",
    "glpat-",
    "xoxb-",
    "xoxp-",
    "AKIA",
    "hsmp_",
    "hsmmh_",
    // Customer personal-agent access, refresh, invite, and authorization codes.
    "hsmca_",
    "hsmcr_",
    "hsmci_",
    "hsmcc_",
    "eyJ",
    "ya29.",
    "AIza",
];

const REDACTED: &str = "[redacted]";

pub(crate) fn key_is_sensitive(key: &str) -> bool {
    let normalized = key
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect::<String>();
    let compact = normalized.replace('_', "");
    let exact = REDACT_KEY_NEEDLES
        .iter()
        .any(|needle| compact == needle.replace('_', ""));
    let wrapped_secret_value = compact.strip_suffix("value").is_some_and(|wrapped| {
        wrapped.ends_with("token")
            || wrapped.ends_with("secret")
            || wrapped.ends_with("secretkey")
            || wrapped.ends_with("privatekey")
            || wrapped.ends_with("session")
            || wrapped.ends_with("sessionid")
            || wrapped.ends_with("cookie")
            || wrapped.ends_with("cookieheader")
            || wrapped.ends_with("apikey")
            || wrapped.ends_with("credential")
            || wrapped.ends_with("password")
            || wrapped.ends_with("passwordhash")
    });
    exact
        || wrapped_secret_value
        || compact.ends_with("token")
        || compact.ends_with("secret")
        || compact.ends_with("secretkey")
        || compact.ends_with("privatekey")
        || compact.ends_with("session")
        || compact.ends_with("sessionid")
        || compact.ends_with("cookie")
        || compact.ends_with("cookieheader")
        || compact.ends_with("apikeyvalue")
        || compact.ends_with("credentialvalue")
        || compact.ends_with("passwordhash")
        || compact.starts_with("authorization")
}

fn shannon_entropy_bits_per_char(s: &str) -> f64 {
    let mut counts: std::collections::HashMap<char, usize> = std::collections::HashMap::new();
    let mut total = 0usize;
    for c in s.chars() {
        *counts.entry(c).or_default() += 1;
        total += 1;
    }
    if total == 0 {
        return 0.0;
    }
    counts
        .values()
        .map(|&count| {
            let p = count as f64 / total as f64;
            -p * p.log2()
        })
        .sum()
}

/// Entropy heuristic for credential-shaped strings the prefix list misses
/// (JWTs, random base62/base64 keys). Deliberately conservative: requires
/// mixed character classes (upper + lower + digit), so lowercase hex like
/// commit SHAs and UUIDs — legitimate trace evidence — never trip it, and
/// URLs are excluded outright.
fn string_is_high_entropy_secret(s: &str) -> bool {
    let t = s.trim();
    if t.len() < 24 || t.chars().any(char::is_whitespace) {
        return false;
    }
    if t.starts_with("http://") || t.starts_with("https://") {
        return false;
    }
    let has_upper = t.chars().any(|c| c.is_ascii_uppercase());
    let has_lower = t.chars().any(|c| c.is_ascii_lowercase());
    let has_digit = t.chars().any(|c| c.is_ascii_digit());
    if !(has_upper && has_lower && has_digit) {
        return false;
    }
    shannon_entropy_bits_per_char(t) >= 4.2
}

/// A run matches a *known* credential shape: a recognized provider prefix
/// followed by enough characters to be a real secret. This is deterministic —
/// it never fires on ordinary identifiers, addresses, or hashes — so it is safe
/// to run over operator-authored prose (task titles, specs, memory bodies).
fn run_is_known_credential(run: &str) -> bool {
    let t = run.trim();
    REDACT_VALUE_PREFIXES
        .iter()
        .any(|prefix| t.starts_with(prefix) && t.len() > prefix.len() + 8)
}

/// Scan `input` and replace each maximal token ("run") the predicate flags as a
/// secret, preserving every surrounding character. Redacting per-run — never the
/// whole field — is what lets a single pasted credential be scrubbed without
/// destroying the operator-authored context around it.
fn redact_runs(input: &str, run_is_secret: impl Fn(&str) -> bool) -> String {
    let mut out = String::with_capacity(input.len());
    let mut run = String::new();
    for ch in input.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.' | '+' | '/' | '=' | ':') {
            run.push(ch);
        } else {
            if !run.is_empty() {
                out.push_str(if run_is_secret(&run) { REDACTED } else { &run });
                run.clear();
            }
            out.push(ch);
        }
    }
    if !run.is_empty() {
        out.push_str(if run_is_secret(&run) { REDACTED } else { &run });
    }
    out
}

fn redact_bearer_scheme(input: &str) -> std::borrow::Cow<'_, str> {
    static BEARER_CREDENTIAL: OnceLock<Regex> = OnceLock::new();
    BEARER_CREDENTIAL
        .get_or_init(|| {
            Regex::new(r"(?i)\bBearer([ \t]+)([A-Za-z0-9._~+/\-]{16,}={0,2})")
                .expect("static bearer credential regex")
        })
        .replace_all(input, "Bearer$1[redacted]")
}

/// Redact credential-shaped runs inside operator-authored prose while keeping
/// the surrounding context — and, crucially, keeping legitimate high-entropy
/// identifiers (crypto addresses, commit hashes, external ids). Only *known*
/// credential shapes are scrubbed here; the broader entropy heuristic is
/// reserved for structured payloads (`redact_value`). This function is applied
/// to functional fields (titles, specs, memory bodies) and to identity strings,
/// so it must never destroy a whole field and must never trip on ordinary words
/// like "Bearer bonds".
pub fn redact_text(input: &str) -> String {
    redact_runs(&redact_bearer_scheme(input), run_is_known_credential)
}

/// Redact secret-shaped runs from free text using the *structured-payload*
/// ruleset: known credential shapes PLUS the conservative entropy heuristic
/// (JWTs, random keys the prefix list can't enumerate).
///
/// Use this for knowledge content that is embedded, injected into agent context,
/// or derived downstream — memory bodies, trace-skill proposals, governance
/// receipt payloads — where a pasted credential must not survive. For
/// operational operand fields (task titles/specs) and identity strings use the
/// gentler prefix-only [`redact_text`], which preserves legitimate high-entropy
/// identifiers (crypto addresses, external ids) that this function would scrub.
pub fn redact_secret_text(input: &str) -> String {
    redact_runs(&redact_bearer_scheme(input), |run| {
        run_is_known_credential(run) || string_is_high_entropy_secret(run)
    })
}

/// Deterministic, structure-preserving redaction: sensitive keys have their
/// values replaced wholesale; string values that look like credentials are
/// replaced even under innocent keys. Shape (and thus stable-id determinism
/// for a given redacted input) is preserved.
pub fn redact_value(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut out = serde_json::Map::with_capacity(map.len());
            for (key, v) in map {
                if key_is_sensitive(key) {
                    out.insert(key.clone(), Value::String(REDACTED.to_string()));
                } else {
                    out.insert(key.clone(), redact_value(v));
                }
            }
            Value::Object(out)
        }
        Value::Array(items) => Value::Array(items.iter().map(redact_value).collect()),
        Value::String(s) => Value::String(redact_secret_text(s)),
        other => other.clone(),
    }
}

/// How the API is authenticated right now. Handlers are only reachable either
/// with a configured bearer token or under the explicit insecure bypass, so
/// the absence of a configured token means the bypass is active.
pub fn auth_mode() -> &'static str {
    let has_token = ["HSM_COMPANY_API_BEARER_TOKEN", "HSM_COMPANY_API_TOKEN"]
        .iter()
        .any(|var| {
            std::env::var(var)
                .ok()
                .map(|s| !s.trim().is_empty())
                .unwrap_or(false)
        });
    if has_token {
        "bearer"
    } else {
        "insecure_no_auth"
    }
}

/// Model identity hint for drift linkage, from the same env the runtime uses.
pub fn model_id_hint() -> String {
    ["HSM_AGENT_CHAT_MODEL", "DEFAULT_LLM_MODEL"]
        .iter()
        .find_map(|var| {
            std::env::var(var)
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        })
        .unwrap_or_else(|| "unknown".to_string())
}

/// Classify the claimed actor against the agent registries. This does not
/// authenticate the actor (the bearer token does transport auth); it records
/// whether the claimed identity corresponds to a registered principal.
async fn classify_actor_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    actor: &str,
) -> Result<Value, sqlx::Error> {
    // `model_backed` records whether an adapter drives the agent, not which one:
    // a model-backed agent holds no owner/admin authority whatever its role says
    // (review finding AG-3), and turn contexts derive their scopes from this
    // projection. It is also compared when a sealed continuation resumes, so
    // wiring or unwiring an adapter in between invalidates the continuation.
    if let Some(row) = sqlx::query(
        r#"SELECT id, role, status, adapter_type IS NOT NULL AS model_backed
           FROM company_agents WHERE company_id = $1 AND name = $2"#,
    )
    .bind(company_id)
    .bind(actor)
    .fetch_optional(&mut **tx)
    .await?
    {
        return Ok(json!({
            "actor": actor,
            "actor_kind": "registered_agent",
            "agent_id": row.get::<Uuid, _>("id"),
            "role": row.get::<String, _>("role"),
            "status": row.get::<String, _>("status"),
            "model_backed": row.get::<bool, _>("model_backed"),
        }));
    }
    if let Some(row) = sqlx::query(
        "SELECT id, runtime_kind, status FROM agent_bindings WHERE company_id = $1 AND label = $2",
    )
    .bind(company_id)
    .bind(actor)
    .fetch_optional(&mut **tx)
    .await?
    {
        return Ok(json!({
            "actor": actor,
            "actor_kind": "agent_binding",
            "binding_id": row.get::<Uuid, _>("id"),
            "runtime_kind": row.get::<String, _>("runtime_kind"),
            "status": row.get::<String, _>("status"),
        }));
    }
    Ok(json!({
        "actor": actor,
        "actor_kind": "unverified",
    }))
}

/// Active, unexpired delegation covering this actor and scope, if any.
async fn delegation_for_scope_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    actor: &str,
    scope: &str,
) -> Result<Value, sqlx::Error> {
    delegation_for_scope_with_lock_tx(tx, company_id, actor, scope, true).await
}

async fn delegation_for_scope_with_lock_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    actor: &str,
    scope: &str,
    lock: bool,
) -> Result<Value, sqlx::Error> {
    // One SQL definition serves both callers. The read-only role uses a
    // fixed nonlocking wrapper so it cannot request FOR SHARE by passing true.
    //
    // These used to be two hand-copied predicates: the definer routine and a literal
    // here. That is the shape 20260806190000 called "the fourth instance of the same
    // trap", and sub-delegation made it worse — the predicate is now a recursive walk
    // up the delegation chain, and the two callers are the handler path and the HTTP
    // preflight guard. Drift between them does not fail loudly; it makes preflight
    // admit a request the handler then refuses, or the reverse.
    //
    // Through a SECURITY DEFINER routine either way: `FOR SHARE` needs UPDATE
    // privilege, which hsm-7pr8 slice 1 revoked from the runtime role. When `lock` is
    // set the routine pins every link in the chain so none can be revoked between the
    // authorization decision and the mutation that decision permits.
    let row = if lock {
        sqlx::query(
            r#"SELECT id, grantor, action_scope, expires_at
               FROM company_active_delegation($1, $2, $3, true)"#,
        )
        .bind(company_id)
        .bind(actor)
        .bind(scope)
        .fetch_optional(&mut **tx)
        .await?
    } else {
        sqlx::query(
            r#"SELECT id, grantor, action_scope, expires_at
               FROM company_active_delegation_read($1, $2, $3)"#,
        )
        .bind(company_id)
        .bind(actor)
        .bind(scope)
        .fetch_optional(&mut **tx)
        .await?
    };
    Ok(match row {
        Some(row) => json!({
            "mode": "delegated",
            "delegation_id": row.get::<Uuid, _>("id"),
            "grantor": row.get::<String, _>("grantor"),
            "action_scope": row.get::<String, _>("action_scope"),
            "expires_at": row.get::<Option<String>, _>("expires_at"),
        }),
        None => json!({ "mode": "unscoped_bearer" }),
    })
}

/// The governance context stamped onto every work-package receipt: verified
/// identity, delegation status for the action scope, auth context, and model
/// hint. `auth_override` carries per-principal authentication details when the
/// caller presented a principal token; otherwise the transport-level mode is
/// recorded.
pub async fn governance_context_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    actor: &str,
    scope: &str,
    auth_override: Option<&Value>,
) -> Result<Value, sqlx::Error> {
    let identity = classify_actor_tx(tx, company_id, actor).await?;
    let delegation = delegation_for_scope_tx(tx, company_id, actor, scope).await?;
    let auth = auth_override
        .cloned()
        .unwrap_or_else(|| json!({ "auth_mode": auth_mode() }));
    let mut ctx = json!({
        "identity": identity,
        "delegation": delegation,
        "scope": scope,
        "model_id": model_id_hint(),
    });
    if let (Some(ctx_map), Some(auth_map)) = (ctx.as_object_mut(), auth.as_object()) {
        for (k, v) in auth_map {
            ctx_map.insert(k.clone(), v.clone());
        }
    }
    stamp_delegation_attribution(&mut ctx);
    Ok(ctx)
}

/// Read-only governance projection for the HTTP preflight guard. The caller
/// must hold the company mutation advisory lock for the full downstream
/// request; handler-owned mutation transactions use [`governance_context_tx`]
/// and retain row-level delegation locking for their atomic receipts.
pub async fn governance_context_preflight_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    actor: &str,
    scope: &str,
    auth_override: Option<&Value>,
) -> Result<Value, sqlx::Error> {
    let identity = classify_actor_tx(tx, company_id, actor).await?;
    let delegation = delegation_for_scope_with_lock_tx(tx, company_id, actor, scope, false).await?;
    let auth = auth_override
        .cloned()
        .unwrap_or_else(|| json!({ "auth_mode": auth_mode() }));
    let mut ctx = json!({
        "identity": identity,
        "delegation": delegation,
        "scope": scope,
        "model_id": model_id_hint(),
    });
    if let (Some(ctx_map), Some(auth_map)) = (ctx.as_object_mut(), auth.as_object()) {
        for (k, v) in auth_map {
            ctx_map.insert(k.clone(), v.clone());
        }
    }
    stamp_delegation_attribution(&mut ctx);
    Ok(ctx)
}

/// Copy the grantor from the verified delegation projection into the context
/// used by receipts and turn envelopes. The value is database-derived; callers
/// must never be able to supply or override it through request payload JSON.
fn verified_delegation_grantor(ctx: &Value) -> Option<String> {
    if ctx.pointer("/delegation/mode").and_then(Value::as_str) != Some("delegated") {
        return None;
    }
    ctx.pointer("/delegation/grantor")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|grantor| !grantor.is_empty())
        .map(ToOwned::to_owned)
}

fn stamp_delegation_attribution(ctx: &mut Value) {
    let grantor = verified_delegation_grantor(ctx);
    if let Some(ctx_map) = ctx.as_object_mut() {
        if let Some(grantor) = grantor {
            ctx_map.insert("on_behalf_of".to_string(), Value::String(grantor));
        } else {
            ctx_map.remove("on_behalf_of");
        }
    }
}

/// SHA-256 hex of a principal token — the only form ever stored.
pub fn hash_principal_token(token: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(token.trim().as_bytes());
    hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Mint a fresh principal token. `hsmp_` prefix keeps it recognizable to the
/// redaction pass, so an accidentally-pasted token is scrubbed from ledgers.
pub fn mint_principal_token() -> String {
    use rand::RngCore;
    let mut bytes = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut bytes);
    format!(
        "hsmp_{}",
        bytes.iter().map(|b| format!("{b:02x}")).collect::<String>()
    )
}

/// Receipt action written whenever a principal token is minted — shared by the
/// manual issue endpoint and the company-creation bootstrap so the audit trail
/// has one shape for "authority was created".
pub const RECEIPT_PRINCIPAL_TOKEN_ISSUED: &str = "authored_principal_token_issued";

/// Default owner principal name created at company bootstrap.
pub const BOOTSTRAP_OWNER_PRINCIPAL: &str = "owner";

/// Default bootstrap token lifetime: 720 hours (30 days).
pub const BOOTSTRAP_TOKEN_EXPIRES_HOURS: i64 = 720;

/// Result of the company-creation governance bootstrap. `principal_token` is
/// the plaintext token; it is returned exactly once and never retrievable
/// again (only its SHA-256 hash is stored).
#[derive(Debug, Clone)]
pub struct OwnerBootstrap {
    pub owner_principal: String,
    pub principal_token: String,
    pub token_id: Uuid,
    pub expires_at: Option<String>,
}

impl OwnerBootstrap {
    /// The one-time response fragment creation surfaces embed under `bootstrap`.
    pub fn response_fragment(&self) -> Value {
        json!({
            "owner_principal": self.owner_principal,
            "principal_token": self.principal_token,
            "token_id": self.token_id,
            "expires_at": self.expires_at,
            "note": format!(
                "Store this token now — it is shown exactly once and only its hash is persisted. \
                 Send it as `{PRINCIPAL_TOKEN_HEADER}` to authenticate as the owner principal."
            ),
        })
    }
}

/// Governance bootstrap at company creation: create the active `owner` agent
/// and self-issue its first principal token in the caller's transaction, so a
/// fresh company never dead-ends on the "active owner/admin required" gate.
/// Writes the same receipt shape as the manual token-issue path
/// ([`RECEIPT_PRINCIPAL_TOKEN_ISSUED`]), with `auth_mode` recording the
/// company-creation origin honestly.
pub async fn bootstrap_owner_principal_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
) -> Result<OwnerBootstrap, sqlx::Error> {
    // Company creation keeps the provisional row and its first authority in
    // one transaction. Bind the signed tenant context before any definer
    // routine or authority trigger runs, even for legacy callers of this
    // bootstrap helper.
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut **tx)
        .await?;
    // Through a SECURITY DEFINER routine: hsm-7pr8 slice 4 refuses privileged
    // company_agents roles written directly by the runtime, because a column
    // grant cannot restrict an inserted VALUE. The routine seeds the first
    // owner and only the first.
    let owner_id: Uuid = sqlx::query_scalar("SELECT company_agent_seed_owner($1,$2)")
        .bind(company_id)
        .bind(BOOTSTRAP_OWNER_PRINCIPAL)
        .fetch_one(&mut **tx)
        .await?;

    let token = mint_principal_token();
    let row = sqlx::query(
        "SELECT id, expires_at FROM company_principal_token_issue($1,$2,$3,$4::bigint,$2,'company_agent',$5)",
    )
    .bind(company_id)
    .bind(BOOTSTRAP_OWNER_PRINCIPAL)
    .bind(hash_principal_token(&token))
    .bind(BOOTSTRAP_TOKEN_EXPIRES_HOURS)
    .bind(owner_id)
    .fetch_one(&mut **tx)
    .await?;
    let token_id = row.get::<Uuid, _>("id");
    let expires_at = row.get::<Option<String>, _>("expires_at");

    let governance = governance_context_tx(
        tx,
        company_id,
        BOOTSTRAP_OWNER_PRINCIPAL,
        SCOPE_ANY,
        Some(&json!({ "auth_mode": "company_creation_bootstrap" })),
    )
    .await?;
    sqlx::query(
        r#"INSERT INTO governance_events
           (company_id, actor, action, subject_type, subject_id, payload, origin)
           VALUES ($1, $2, $3, 'principal_token', $4, $5, 'system')"#,
    )
    .bind(company_id)
    .bind(BOOTSTRAP_OWNER_PRINCIPAL)
    .bind(RECEIPT_PRINCIPAL_TOKEN_ISSUED)
    .bind(token_id.to_string())
    .bind(sqlx::types::Json(with_governance(
        json!({
            "principal": BOOTSTRAP_OWNER_PRINCIPAL,
            "token_id": token_id,
            "expires_at": expires_at,
            "origin": "company_creation_bootstrap",
        }),
        &governance,
    )))
    .execute(&mut **tx)
    .await?;

    Ok(OwnerBootstrap {
        owner_principal: BOOTSTRAP_OWNER_PRINCIPAL.to_string(),
        principal_token: token,
        token_id,
        expires_at,
    })
}

/// Authenticate a presented principal token: active, unexpired, hash match.
/// Returns `(token_id, principal)` and stamps `last_used_at`.
pub async fn verify_principal_token_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    token: &str,
) -> Result<Option<(Uuid, String)>, sqlx::Error> {
    let row = sqlx::query(
        r#"SELECT token_id,principal
             FROM company_authenticate_principal_token($1,$2,TRUE)"#,
    )
    .bind(company_id)
    .bind(hash_principal_token(token))
    .fetch_optional(&mut **tx)
    .await?;
    Ok(row.map(|r| {
        (
            r.get::<Uuid, _>("token_id"),
            r.get::<String, _>("principal"),
        )
    }))
}

/// Authenticate a principal token without mutating its usage timestamp.
///
/// Read-only database lanes use this variant so authentication cannot turn a
/// bounded projection query into hidden DML. Mutating endpoints continue to
/// use [`verify_principal_token_tx`] and retain the usage stamp.
pub async fn verify_principal_token_read_only_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    token: &str,
) -> Result<Option<(Uuid, String)>, sqlx::Error> {
    let row = sqlx::query(
        r#"SELECT token_id,principal
             FROM company_authenticate_principal_token($1,$2,FALSE)"#,
    )
    .bind(company_id)
    .bind(hash_principal_token(token))
    .fetch_optional(&mut **tx)
    .await?;
    Ok(row.map(|row| {
        (
            row.get::<Uuid, _>("token_id"),
            row.get::<String, _>("principal"),
        )
    }))
}

/// A replayed request-level `Idempotency-Key`, recognised at the one place the
/// database can prove it.
///
/// `company_authority_event_provenance_before_insert` stamps every authority
/// event with `hsm.event_idempotency_key`, and
/// `company_authority_events_idempotency_uq` admits one such event per company
/// per key. Authenticating a principal token stamps its usage, which is itself
/// an authority-bearing write — so a replayed key collides during
/// authentication, before any route can reach its own `request_idempotency`
/// claim. Authenticating first is the correct order, so the collision is the
/// idempotency guarantee working, not a server fault, and 409 is its accurate
/// status.
///
/// Matched on the constraint *name*. SQLSTATE 23505 is shared by every unique
/// index in the schema, so keying on the code would turn unrelated integrity
/// failures into governed-looking conflicts.
pub(crate) fn duplicate_command_conflict(error: &sqlx::Error) -> Option<(StatusCode, Json<Value>)> {
    let sqlx::Error::Database(db) = error else {
        return None;
    };
    (db.constraint() == Some("company_authority_events_idempotency_uq")).then(|| {
        (
            StatusCode::CONFLICT,
            Json(json!({
                "error": "duplicate idempotency key",
                "code": "duplicate_command_idempotency_key",
            })),
        )
    })
}

fn internal_err(e: sqlx::Error) -> (StatusCode, Json<Value>) {
    if let Some(conflict) = duplicate_command_conflict(&e) {
        return conflict;
    }
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({ "error": e.to_string() })),
    )
}

/// The one principal-token auth decision every governed endpoint shares, so the
/// impersonation rule and the no-token fallback cannot drift between modules.
///
/// - `claimed` is the caller's raw identity claim; `default_actor` is the
///   endpoint's "unspecified" sentinel (e.g. `"operator"`). A claim that is
///   empty, equal to the sentinel, or equal to the authenticated principal is
///   accepted; any other claim presented with a valid token is impersonation.
/// - With a valid token: returns `(authenticated_principal, Some(auth_context))`.
///   The claim is compared **in the clear** — redacting it first would stop a
///   credential-shaped-but-legitimate principal name from matching itself.
/// - Without a token: `401` if company policy requires one, otherwise
///   `(redacted_claim_or_default, None)`. Redaction here only guards against a
///   credential accidentally pasted as an identity; it is never applied to the
///   value used for the comparison above.
pub async fn resolve_principal_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    headers: &HeaderMap,
    claimed: &str,
    default_actor: &str,
) -> Result<(String, Option<Value>), (StatusCode, Json<Value>)> {
    let claimed = claimed.trim();
    let presented = headers
        .get(PRINCIPAL_TOKEN_HEADER)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|v| !v.is_empty());

    let Some(token) = presented else {
        if principal_token_required_tx(tx, company_id)
            .await
            .map_err(internal_err)?
            || delegation_enforced_tx(tx, company_id)
                .await
                .map_err(internal_err)?
        {
            return Err((
                StatusCode::UNAUTHORIZED,
                Json(json!({ "error": "principal token required by company policy" })),
            ));
        }
        let actor = if claimed.is_empty() {
            default_actor.to_string()
        } else {
            redact_text(claimed)
        };
        return Ok((actor, None));
    };

    let Some((token_id, principal)) = verify_principal_token_tx(tx, company_id, token)
        .await
        .map_err(internal_err)?
    else {
        return Err((
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "invalid, expired, revoked, or inactive principal token" })),
        ));
    };
    if !claimed.is_empty() && claimed != default_actor && claimed != principal {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({ "error": "actor does not match authenticated principal" })),
        ));
    }
    Ok((
        principal.clone(),
        Some(json!({
            "auth_mode": "principal_token",
            "principal_token_id": token_id,
            "authenticated_principal": principal,
        })),
    ))
}

/// Read-only counterpart to [`resolve_principal_tx`]. It preserves the exact
/// claim/impersonation policy while deliberately omitting `last_used_at` DML.
pub async fn resolve_principal_read_only_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    headers: &HeaderMap,
    claimed: &str,
    default_actor: &str,
) -> Result<(String, Option<Value>), (StatusCode, Json<Value>)> {
    let claimed = claimed.trim();
    let presented = headers
        .get(PRINCIPAL_TOKEN_HEADER)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty());

    let Some(token) = presented else {
        if principal_token_required_tx(tx, company_id)
            .await
            .map_err(internal_err)?
            || delegation_enforced_tx(tx, company_id)
                .await
                .map_err(internal_err)?
        {
            return Err((
                StatusCode::UNAUTHORIZED,
                Json(json!({ "error": "principal token required by company policy" })),
            ));
        }
        let actor = if claimed.is_empty() {
            default_actor.to_string()
        } else {
            redact_text(claimed)
        };
        return Ok((actor, None));
    };

    let Some((token_id, principal)) = verify_principal_token_read_only_tx(tx, company_id, token)
        .await
        .map_err(internal_err)?
    else {
        return Err((
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "invalid, expired, revoked, or inactive principal token" })),
        ));
    };
    if !claimed.is_empty() && claimed != default_actor && claimed != principal {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({ "error": "actor does not match authenticated principal" })),
        ));
    }
    Ok((
        principal.clone(),
        Some(json!({
            "auth_mode": "principal_token",
            "principal_token_id": token_id,
            "authenticated_principal": principal,
            "usage_stamp": "omitted_on_read_only_lane",
        })),
    ))
}

/// A transport-attested Company OS agent identity. Control-plane commands use
/// the immutable registry UUIDs for authorization and retain the current name
/// only for human-readable receipts.
#[derive(Clone)]
pub(crate) struct AuthenticatedCompanyAgent {
    pub actor: String,
    pub principal_token_id: Uuid,
    pub principal_id: Uuid,
    pub principal_token: String,
}

/// Cheap, non-locking credential check used before a caller is allowed to
/// contend on task rows or learn whether a scoped work UUID exists. Every
/// mutation must still call [`require_company_agent_principal_tx`] after the
/// canonical task lock; this precheck is only an anti-oracle/anti-contention
/// guard, never the authorization decision.
pub(crate) async fn precheck_company_agent_principal_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    headers: &HeaderMap,
) -> Result<(), (StatusCode, Json<Value>)> {
    let token = headers
        .get(PRINCIPAL_TOKEN_HEADER)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            (
                StatusCode::UNAUTHORIZED,
                Json(json!({"error":"an authenticated principal token is required"})),
            )
        })?;
    let valid: bool = sqlx::query_scalar(
        r#"SELECT EXISTS(
               SELECT 1
                 FROM company_find_active_principal_token($2) candidate
                WHERE candidate.company_id=$1
                  AND candidate.principal_kind='company_agent'
           )"#,
    )
    .bind(company_id)
    .bind(hash_principal_token(token))
    .fetch_one(&mut **tx)
    .await
    .map_err(internal_err)?;
    if !valid {
        return Err((
            StatusCode::UNAUTHORIZED,
            Json(json!({"error":"invalid, expired, revoked, or inactive principal token"})),
        ));
    }
    Ok(())
}

/// Require a live principal token bound to an active `company_agent`.
///
/// Callers that also mutate a task must lock that task before invoking this
/// helper. [`verify_principal_token_tx`] updates `last_used_at`, so this helper
/// deliberately does not hide its row-locking behavior.
pub(crate) async fn require_company_agent_principal_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    headers: &HeaderMap,
) -> Result<AuthenticatedCompanyAgent, (StatusCode, Json<Value>)> {
    let (actor, auth) = resolve_principal_tx(tx, company_id, headers, "", "agent").await?;
    if auth
        .as_ref()
        .and_then(|value| value.get("auth_mode"))
        .and_then(Value::as_str)
        != Some("principal_token")
    {
        return Err((
            StatusCode::UNAUTHORIZED,
            Json(json!({"error":"an authenticated principal token is required"})),
        ));
    }
    let principal_token_id = auth
        .as_ref()
        .and_then(|value| value.get("principal_token_id"))
        .and_then(Value::as_str)
        .and_then(|value| Uuid::parse_str(value).ok())
        .ok_or_else(|| {
            (
                StatusCode::UNAUTHORIZED,
                Json(json!({"error":"authenticated principal token identity required"})),
            )
        })?;
    let principal_id: Option<Uuid> = sqlx::query_scalar(
        // SECURITY DEFINER: the row lock needs UPDATE privilege, revoked from
        // the runtime role by hsm-7pr8 slice 2.
        "SELECT company_principal_agent_lock($1,$2,$3)",
    )
    .bind(company_id)
    .bind(principal_token_id)
    .bind(&actor)
    .fetch_optional(&mut **tx)
    .await
    .map_err(internal_err)?
    .flatten();
    let principal_id = principal_id.ok_or_else(|| {
        (
            StatusCode::UNAUTHORIZED,
            Json(json!({"error":"active company-agent principal identity required"})),
        )
    })?;
    Ok(AuthenticatedCompanyAgent {
        actor,
        principal_token_id,
        principal_id,
        principal_token: headers
            .get(PRINCIPAL_TOKEN_HEADER)
            .and_then(|value| value.to_str().ok())
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(ToOwned::to_owned)
            .ok_or_else(|| {
                (
                    StatusCode::UNAUTHORIZED,
                    Json(json!({"error":"authenticated principal token required"})),
                )
            })?,
    })
}

/// Authority-administration resolver: like [`resolve_principal_tx`], but the
/// anonymous fallback exists only while the company has no usable owner/admin
/// credential. Lifecycle operations (issuing/rotating/revoking tokens,
/// granting or revoking delegations, policy and rule changes) administer
/// authority itself, so once an administrator credential exists they must
/// present one — independent of the per-company `principal_token_required`
/// work-action toggle. This closes
/// the shared-bearer impersonation lane where a caller could claim an active
/// owner/admin by name and administer authority without authenticating.
///
/// This AUTHENTICATES the principal; it does NOT authorize the owner/admin
/// role. Every lifecycle handler must still apply its own owner/admin role
/// check on the returned actor — do not rely on this resolver alone.
pub async fn resolve_admin_principal_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    headers: &HeaderMap,
    claimed: &str,
    default_actor: &str,
) -> Result<(String, Option<Value>), (StatusCode, Json<Value>)> {
    let has_token_header = headers
        .get(PRINCIPAL_TOKEN_HEADER)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .is_some_and(|v| !v.is_empty());
    if !has_token_header {
        let active_admin_tokens = usable_admin_token_count_tx(tx, company_id)
            .await
            .map_err(internal_err)?;
        if active_admin_tokens > 0 {
            return Err((
                StatusCode::UNAUTHORIZED,
                Json(json!({
                    "error": "authority administration requires an authenticated principal token once principal tokens exist"
                })),
            ));
        }
        let actor = claimed.trim();
        return Ok((
            if actor.is_empty() {
                default_actor.to_string()
            } else {
                redact_text(actor)
            },
            Some(json!({"auth_mode":"root_transport_recovery"})),
        ));
    }
    resolve_principal_tx(tx, company_id, headers, claimed, default_actor).await
}

/// Count credentials that can actually administer authority. Worker and
/// binding tokens must not deadlock recovery when every owner/admin credential
/// is expired, revoked, or bound to an inactive identity.
pub async fn usable_admin_token_count_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        r#"SELECT count(*) FROM company_principal_tokens t
           JOIN company_agents a
             ON a.company_id=t.company_id AND a.id=t.principal_id
           WHERE t.company_id=$1
             AND t.status='active'
             AND (t.expires_at IS NULL OR t.expires_at>clock_timestamp())
             AND t.principal_kind='company_agent'
             AND a.status='active'
             AND lower(a.role) IN ('owner','admin')"#,
    )
    .bind(company_id)
    .fetch_one(&mut **tx)
    .await
}

/// Whether this company enforces delegation on work-package actions.
/// Precedence: `companies.metadata.work_package_policy.enforce_delegation`
/// ("true"/"1"/"false"/"0"), then the `HSM_WORK_PACKAGE_ENFORCE_DELEGATION`
/// env default, else off (label-only mode).
pub async fn policy_setting_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
) -> Result<PolicySetting, sqlx::Error> {
    policy_setting_named_tx(
        tx,
        company_id,
        "enforce_delegation",
        "HSM_WORK_PACKAGE_ENFORCE_DELEGATION",
        // tbh.1: fail closed. An unscoped bearer is not mutation authority
        // unless a company or the environment EXPLICITLY opts out — that
        // opt-out is the documented recovery path, and it is visible in
        // PolicySetting::source ("company_metadata"/"environment", never
        // "default").
        true,
    )
    .await
}

pub async fn policy_setting_named_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    key: &str,
    env_key: &str,
    default_effective: bool,
) -> Result<PolicySetting, sqlx::Error> {
    let setting: Option<String> = sqlx::query_scalar(
        "SELECT metadata->'work_package_policy'->>$2 FROM companies WHERE id = $1",
    )
    .bind(company_id)
    .bind(key)
    .fetch_one(&mut **tx)
    .await?;
    let parse = |s: &str| {
        matches!(
            s.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        )
    };
    if let Some(s) = setting.as_deref().filter(|s| !s.trim().is_empty()) {
        return Ok(PolicySetting {
            effective: parse(s),
            source: "company_metadata",
        });
    }
    if let Ok(s) = std::env::var(env_key) {
        return Ok(PolicySetting {
            effective: parse(&s),
            source: "environment",
        });
    }
    Ok(PolicySetting {
        effective: default_effective,
        source: "default",
    })
}

pub async fn delegation_enforced_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
) -> Result<bool, sqlx::Error> {
    Ok(policy_setting_tx(tx, company_id).await?.effective)
}

pub async fn principal_token_required_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
) -> Result<bool, sqlx::Error> {
    Ok(policy_setting_named_tx(
        tx,
        company_id,
        "require_principal_token",
        "HSM_WORK_PACKAGE_REQUIRE_PRINCIPAL_TOKEN",
        // tbh.1: fail closed — tokenless local calls stop being mutation
        // authority by default (insecure_no_auth removal).
        true,
    )
    .await?
    .effective)
}

/// A principal token may only be issued for an active registry identity.
pub async fn principal_is_active_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    principal: &str,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        r#"SELECT EXISTS(
             SELECT 1 FROM company_agents WHERE company_id=$1 AND name=$2 AND status='active'
             UNION ALL
             SELECT 1 FROM agent_bindings WHERE company_id=$1 AND label=$2 AND status='active'
             UNION ALL
             SELECT 1
               FROM company_human_memberships membership
               JOIN human_identities identity
                 ON identity.id=membership.human_identity_id AND identity.status='active'
               JOIN company_device_authorizations device_authorization
                 ON device_authorization.company_id=membership.company_id
                AND device_authorization.membership_id=membership.id
                AND device_authorization.status='active'
                AND (device_authorization.expires_at IS NULL OR device_authorization.expires_at>clock_timestamp())
               JOIN human_devices device
                 ON device.id=device_authorization.device_id
                AND device.human_identity_id=membership.human_identity_id
                AND device.status='active'
              WHERE membership.company_id=$1 AND membership.status='active'
                AND membership.role IN ('owner','admin','member')
                AND 'human-membership:'||membership.id::text=$2
           )"#,
    )
    .bind(company_id)
    .bind(principal)
    .fetch_one(&mut **tx)
    .await
}

/// Resolve a principal to the immutable registry row used for connector
/// ownership and delegations. Agent display names must resolve to exactly one
/// active registry row; human principals use the authenticated membership UUID
/// embedded in their server-issued principal name.
pub async fn principal_identity_ref_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    principal: &str,
) -> Result<Option<(&'static str, Uuid)>, sqlx::Error> {
    let rows = sqlx::query(
        r#"SELECT 'company_agent' AS kind, id FROM company_agents
            WHERE company_id=$1 AND name=$2 AND status='active'
           UNION ALL
           SELECT 'agent_binding' AS kind, id FROM agent_bindings
            WHERE company_id=$1 AND label=$2 AND status='active'
           UNION ALL
           SELECT 'human_membership' AS kind, membership.id
             FROM company_human_memberships membership
             JOIN human_identities identity
               ON identity.id=membership.human_identity_id AND identity.status='active'
             WHERE membership.company_id=$1 AND membership.status='active'
               AND membership.role IN ('owner','admin','member')
               AND 'human-membership:'||membership.id::text=$2
               AND EXISTS (
                   SELECT 1
                     FROM company_device_authorizations device_authorization
                     JOIN human_devices device
                       ON device.id=device_authorization.device_id
                      AND device.human_identity_id=membership.human_identity_id
                      AND device.status='active'
                    WHERE device_authorization.company_id=membership.company_id
                      AND device_authorization.membership_id=membership.id
                      AND device_authorization.status='active'
                      AND (device_authorization.expires_at IS NULL OR device_authorization.expires_at>clock_timestamp())
               )"#,
    )
    .bind(company_id)
    .bind(principal)
    .fetch_all(&mut **tx)
    .await?;
    if rows.len() != 1 {
        return Ok(None);
    }
    let kind = rows[0].get::<String, _>("kind");
    let kind = match kind.as_str() {
        "company_agent" => "company_agent",
        "agent_binding" => "agent_binding",
        "human_membership" => "human_membership",
        _ => return Ok(None),
    };
    Ok(Some((kind, rows[0].get::<Uuid, _>("id"))))
}

/// Merge a governance context into a receipt payload under the `governance` key.
/// Attach the governance context to a receipt payload — and redact the payload
/// at this single sink first, so every receipt written through the governance
/// path gets the entropy-strength pass regardless of how its caller assembled
/// the fields. The trusted governance context is attached *after* redaction, so
/// auth metadata (token ids, authenticated principal) is never scrubbed.
pub fn with_governance(payload: Value, ctx: &Value) -> Value {
    let mut payload = redact_value(&payload);
    let mut governance = ctx.clone();
    stamp_delegation_attribution(&mut governance);
    let trusted_on_behalf_of = verified_delegation_grantor(&governance);
    if let Some(map) = payload.as_object_mut() {
        map.insert("governance".to_string(), governance);
        // `on_behalf_of` is an attestation, not caller data. Remove any value
        // supplied in the request and reinsert only the verified grantor.
        map.remove("on_behalf_of");
        if let Some(on_behalf_of) = trusted_on_behalf_of {
            map.insert("on_behalf_of".to_string(), Value::String(on_behalf_of));
        }
    }
    payload
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_sensitive_keys_and_secret_values() {
        let input = json!({
            "api_key": "abc123",
            "nested": { "Authorization": "Bearer xyz", "note": "safe" },
            "items": [{ "password": "p", "url": "https://ok" }],
            "message": "sk-or-v1-cafedeadbeef00000000",
            "count": 0,
        });
        let out = redact_value(&input);
        assert_eq!(out["api_key"], REDACTED);
        assert_eq!(out["nested"]["Authorization"], REDACTED);
        assert_eq!(out["nested"]["note"], "safe");
        assert_eq!(out["items"][0]["password"], REDACTED);
        assert_eq!(out["items"][0]["url"], "https://ok");
        assert_eq!(out["message"], REDACTED);
        assert_eq!(out["count"], 0);
    }

    #[test]
    fn known_scopes_exposes_self_improvement_as_a_delegatable_authority() {
        assert!(known_scopes().contains(&"company_os:self_improvement"));
    }

    #[test]
    fn known_scopes_exposes_signing_keys_for_owner_bootstrap() {
        assert!(known_scopes().contains(&SCOPE_SIGNING_KEYS));
    }

    #[test]
    fn redacts_camel_case_and_prefixed_or_suffixed_secret_keys() {
        let out = redact_value(&json!({
            "accessToken": "access",
            "refreshToken": "refresh",
            "clientSecret": "client",
            "privateKey": "private",
            "stripe_secret_key": "stripe",
            "customer_session": "session",
            "authorizationHeader": "authorization",
            "safe_token_count": 4
        }));
        for key in [
            "accessToken",
            "refreshToken",
            "clientSecret",
            "privateKey",
            "stripe_secret_key",
            "customer_session",
            "authorizationHeader",
        ] {
            assert_eq!(out[key], REDACTED, "{key} must be redacted");
        }
        assert_eq!(out["safe_token_count"], 4);
    }

    #[test]
    fn with_governance_stamps_verified_delegation_attribution() {
        let ctx = json!({
            "delegation": {"mode": "delegated", "grantor": "owner"},
            "on_behalf_of": "spoofed-context-value",
        });
        let out = with_governance(json!({"on_behalf_of": "spoofed", "safe": true}), &ctx);

        assert_eq!(out["on_behalf_of"], "owner");
        assert_eq!(out["governance"]["on_behalf_of"], "owner");
        assert_eq!(out["safe"], true);
    }

    #[test]
    fn with_governance_drops_untrusted_attribution_without_delegation() {
        let ctx = json!({
            "delegation": {"mode": "unscoped_bearer"},
            "on_behalf_of": "spoofed-context-value",
        });
        let out = with_governance(json!({"on_behalf_of": "spoofed"}), &ctx);

        assert!(out.get("on_behalf_of").is_none());
        assert!(out["governance"].get("on_behalf_of").is_none());
    }

    #[test]
    fn preserves_token_telemetry_keys_but_redacts_exact_credential_keys() {
        let out = redact_value(&json!({
            "token_count": 12,
            "max_tokens": 4096,
            "token_budget": 8000,
            "api_key": "secret",
            "Authorization": "Bearer secret",
        }));
        assert_eq!(out["token_count"], 12);
        assert_eq!(out["max_tokens"], 4096);
        assert_eq!(out["token_budget"], 8000);
        assert_eq!(out["api_key"], REDACTED);
        assert_eq!(out["Authorization"], REDACTED);
    }

    #[test]
    fn redaction_is_deterministic_and_shape_preserving() {
        let input = json!({ "steps": [{ "tool": "bash", "token": "t" }] });
        let a = redact_value(&input);
        let b = redact_value(&input);
        assert_eq!(a, b);
        assert!(a["steps"][0]["tool"] == "bash");
    }

    #[test]
    fn short_prefixed_strings_are_not_over_redacted() {
        // "sk-1" is too short to be a credential; do not destroy ordinary data.
        let out = redact_value(&json!({ "id": "sk-1", "name": "skate" }));
        assert_eq!(out["id"], "sk-1");
        assert_eq!(out["name"], "skate");
    }

    #[test]
    fn entropy_scan_catches_mixed_class_secrets() {
        // Random base62 (mixed upper/lower/digit, high entropy) — a key shape
        // the prefix list can't know about.
        let out = redact_value(&json!({ "note": "aB3dE9fG2hJ8kL4mN7pQ1rS5tU0vW6xY" }));
        assert_eq!(out["note"], REDACTED);
    }

    #[test]
    fn entropy_scan_preserves_trace_evidence() {
        // Commit SHAs, UUIDs, URLs, and prose are legitimate evidence — the
        // mixed-class requirement and URL exclusion must keep them intact.
        let input = json!({
            "commit": "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b",
            "run": "64318167-013e-43f9-991e-149c8aa64a76",
            "url": "https://example.com/Watch?v=dQw4w9WgXcQabc123",
            "msg": "the quick brown fox jumps over the lazy dog",
        });
        let out = redact_value(&input);
        assert_eq!(out, input);
    }

    #[test]
    fn redact_text_preserves_legitimate_high_entropy_content() {
        // A crypto address / random external id is NOT a credential and must
        // survive intact in functional fields (titles, specs, memory bodies).
        let addr = "Refund payment to 1BvBMSEYstWetqTFn5Au4m4GFg7xJaNVN2 today";
        assert_eq!(redact_text(addr), addr);
        // The literal word "Bearer" in prose must not nuke the whole field.
        assert_eq!(
            redact_text("Bearer bonds reconciliation for Q3"),
            "Bearer bonds reconciliation for Q3"
        );
    }

    #[test]
    fn redact_text_scrubs_known_credentials_without_destroying_prose() {
        // Only the credential run is replaced; surrounding context is kept.
        assert_eq!(
            redact_text("Investigate sk_live_aB3dE9fG2hJ8kL4mN7pQ1rS5tU0vW6xY now"),
            "Investigate [redacted] now"
        );
        // A bearer JWT is caught by the eyJ prefix while the word "Bearer" stays.
        assert_eq!(
            redact_text("Authorization: Bearer eyJhbGciOiJIUzI1NiPayloadPayloadPayload"),
            "Authorization: Bearer [redacted]"
        );
    }

    #[test]
    fn redact_value_still_catches_embedded_entropy_secrets() {
        // Structured payload leaves keep the entropy heuristic: a random key
        // embedded in a multi-word value is still scrubbed.
        let out = redact_value(&json!({
            "note": "leaked key aB3dE9fG2hJ8kL4mN7pQ1rS5tU0vW6xY here"
        }));
        assert_eq!(out["note"], "leaked key [redacted] here");
    }

    #[test]
    fn bearer_scheme_redacts_long_lowercase_credentials_without_harming_prose() {
        assert_eq!(
            redact_secret_text("send Bearer abcdefghijklmnopqrstuvwxyz now"),
            "send Bearer [redacted] now"
        );
        assert_eq!(
            redact_text("send Bearer abcdefghijklmnopqrstuvwxyz now"),
            "send Bearer [redacted] now"
        );
        assert_eq!(
            redact_secret_text("review Bearer bonds reconciliation"),
            "review Bearer bonds reconciliation"
        );
    }

    #[test]
    fn minted_tokens_hash_stably_and_are_redactable() {
        let token = mint_principal_token();
        assert!(token.starts_with("hsmp_"));
        assert_eq!(hash_principal_token(&token), hash_principal_token(&token));
        // A leaked token pasted into a payload is scrubbed by the prefix rule.
        let out = redact_value(&json!({ "oops": token }));
        assert_eq!(out["oops"], REDACTED);
    }
}
