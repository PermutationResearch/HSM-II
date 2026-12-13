//! Cross-domain entity resolver.
//!
//! One `context` operation joins client → request → task → message/thread →
//! order/ticket/invoice → navigator action over the canonical tables, and
//! reports honestly which domains have no store in Company OS (property,
//! unit, lease, resident, vendor, inspection, incident, compliance, deal,
//! visit, document, case). Those are bound *by reference*: the navigator
//! keeps the `<domain>:<selector>` reference on the lowered task and on every
//! receipt, so the join still exists — through the task ledger, not through a
//! parallel database.
//!
//! Reference grammar: `<domain>:<selector>`, where the selector is a UUID, a
//! task `#<display_number>`, `email:<address>`, `external:<id>`, or a bare
//! natural key (external id / external ref / email for clients, source_ref
//! for requests, external_id for business objects, thread/message id for mail).

use serde_json::{json, Value};
use sqlx::{postgres::PgRow, types::Json as SqlxJson, PgPool, Row};
use uuid::Uuid;

use super::{lifecycle, ApiError};

pub(crate) const CONTEXT_SCHEMA: &str = "hsm.company_os.navigator_context.v1";

const RELATED_LIMIT: i64 = 25;
const SEARCH_LIMIT: i64 = 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StoreStatus {
    /// A canonical table exists; references resolve to rows.
    Available,
    /// Derived on read (Outcome Radar); no row to resolve.
    Computed,
    /// No Company OS store; bound by reference only.
    Unavailable,
}

impl StoreStatus {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            StoreStatus::Available => "available",
            StoreStatus::Computed => "computed",
            StoreStatus::Unavailable => "unavailable",
        }
    }
}

pub(crate) struct DomainCoverage {
    pub domain: &'static str,
    pub store: &'static str,
    pub status: StoreStatus,
    pub reason: &'static str,
}

const BY_REFERENCE: &str = "no canonical Company OS store; the navigator binds this domain by reference and lowers work into governed tasks that carry the reference";

pub(crate) const DOMAINS: &[DomainCoverage] = &[
    DomainCoverage {
        domain: "client",
        store: "company_customers",
        status: StoreStatus::Available,
        reason: "canonical customer profiles; aliases: uuid, email, external ref, and every per-source external id in company_customer_source_records",
    },
    DomainCoverage {
        domain: "request",
        store: "customer_requests",
        status: StoreStatus::Available,
        reason: "customer requests promoted into tasks; aliases: uuid, source_ref",
    },
    DomainCoverage {
        domain: "task",
        store: "tasks",
        status: StoreStatus::Available,
        reason: "canonical task ledger; aliases: uuid, #display_number",
    },
    DomainCoverage {
        domain: "message",
        store: "company_email_operator_queue",
        status: StoreStatus::Available,
        reason: "mail items keyed by external message id; client join is by sender address",
    },
    DomainCoverage {
        domain: "thread",
        store: "company_email_operator_queue",
        status: StoreStatus::Available,
        reason: "mail items grouped by external thread id",
    },
    DomainCoverage {
        domain: "order",
        store: "company_orders",
        status: StoreStatus::Available,
        reason: "soft join to client via customer_external_id",
    },
    DomainCoverage {
        domain: "ticket",
        store: "company_tickets",
        status: StoreStatus::Available,
        reason: "soft join to client via customer_external_id",
    },
    DomainCoverage {
        domain: "invoice",
        store: "company_invoices",
        status: StoreStatus::Available,
        reason: "soft join to client via customer_external_id",
    },
    DomainCoverage {
        domain: "action",
        store: "governance_events",
        status: StoreStatus::Available,
        reason: "navigator action receipts keyed by the action digest",
    },
    DomainCoverage {
        domain: "opportunity",
        store: "outcome_radar",
        status: StoreStatus::Computed,
        reason: "computed on read from signals, analytics, quality checks, goals, navigator actions, connectors, sources, mail, and gaps; decisions live in governance_events",
    },
    DomainCoverage {
        domain: "property",
        store: "none",
        status: StoreStatus::Unavailable,
        reason: BY_REFERENCE,
    },
    DomainCoverage {
        domain: "unit",
        store: "none",
        status: StoreStatus::Unavailable,
        reason: BY_REFERENCE,
    },
    DomainCoverage {
        domain: "lease",
        store: "none",
        status: StoreStatus::Unavailable,
        reason: BY_REFERENCE,
    },
    DomainCoverage {
        domain: "resident",
        store: "none",
        status: StoreStatus::Unavailable,
        reason: BY_REFERENCE,
    },
    DomainCoverage {
        domain: "vendor",
        store: "none",
        status: StoreStatus::Unavailable,
        reason: BY_REFERENCE,
    },
    DomainCoverage {
        domain: "inspection",
        store: "none",
        status: StoreStatus::Unavailable,
        reason: BY_REFERENCE,
    },
    DomainCoverage {
        domain: "incident",
        store: "none",
        status: StoreStatus::Unavailable,
        reason: BY_REFERENCE,
    },
    DomainCoverage {
        domain: "compliance",
        store: "none",
        status: StoreStatus::Unavailable,
        reason: BY_REFERENCE,
    },
    DomainCoverage {
        domain: "deal",
        store: "none",
        status: StoreStatus::Unavailable,
        reason: BY_REFERENCE,
    },
    DomainCoverage {
        domain: "visit",
        store: "none",
        status: StoreStatus::Unavailable,
        reason: BY_REFERENCE,
    },
    DomainCoverage {
        domain: "document",
        store: "none",
        status: StoreStatus::Unavailable,
        reason: BY_REFERENCE,
    },
    DomainCoverage {
        domain: "case",
        store: "none",
        status: StoreStatus::Unavailable,
        reason: BY_REFERENCE,
    },
];

pub(crate) fn domain(kind: &str) -> Option<&'static DomainCoverage> {
    DOMAINS.iter().find(|d| d.domain == kind)
}

fn domains_json() -> Vec<Value> {
    DOMAINS
        .iter()
        .map(|d| json!({"domain": d.domain, "store": d.store, "status": d.status.as_str(), "reason": d.reason}))
        .collect()
}

fn db(context: &str, error: sqlx::Error) -> ApiError {
    crate::company_os::db_err(context, error)
}

#[derive(Clone, Debug)]
pub(crate) struct Binding {
    pub input_ref: String,
    pub canonical_ref: String,
    pub kind: String,
    /// `resolved` | `by_reference` | `unresolved` | `ambiguous`
    pub status: &'static str,
    pub summary: Value,
}

impl Binding {
    pub(crate) fn to_json(&self) -> Value {
        json!({
            "input_ref": self.input_ref,
            "canonical_ref": self.canonical_ref,
            "kind": self.kind,
            "status": self.status,
            "summary": self.summary,
        })
    }
}

/// Strip a leading `<kind>:` so `property:velora-12` and `velora-12` bind the
/// same way for a `property_ref`.
fn selector_of<'a>(kind: &str, raw: &'a str) -> &'a str {
    raw.strip_prefix(kind)
        .and_then(|rest| rest.strip_prefix(':'))
        .filter(|rest| !rest.is_empty())
        .unwrap_or(raw)
        .trim()
}

/// `(uuid, mode, value)`: how a selector addresses a row.
fn parse_selector(selector: &str) -> (Option<Uuid>, &'static str, String) {
    if let Ok(id) = Uuid::parse_str(selector) {
        return (Some(id), "id", selector.to_owned());
    }
    if let Some(rest) = selector.strip_prefix("email:") {
        return (None, "email", rest.trim().to_owned());
    }
    if let Some(rest) = selector
        .strip_prefix("external:")
        .or_else(|| selector.strip_prefix("ref:"))
    {
        return (None, "external", rest.trim().to_owned());
    }
    if let Some(rest) = selector.strip_prefix('#') {
        if rest.chars().all(|c| c.is_ascii_digit()) && !rest.is_empty() {
            return (None, "number", rest.to_owned());
        }
    }
    (None, "any", selector.to_owned())
}

// ---------------------------------------------------------------------------
// Row projections
// ---------------------------------------------------------------------------

fn client_json(row: &PgRow) -> Value {
    let id: Uuid = row.get("id");
    let email: Option<String> = row.get("email");
    let external_id: Option<String> = row.get("external_id");
    let external_ref: Option<String> = row.get("external_ref");
    let source_external_ids: SqlxJson<Value> = row.get("source_external_ids");
    let mirrored = source_external_ids
        .0
        .as_array()
        .map(|values| {
            values
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let mut aliases = vec![format!("client:{id}")];
    if let Some(email) = &email {
        aliases.push(format!("client:email:{email}"));
    }
    // Every external identity this client is known by: the canonical external_ref,
    // the retained primary-source external_id, and one per mirror record.
    for external in [&external_id, &external_ref]
        .into_iter()
        .flatten()
        .cloned()
        .chain(mirrored.iter().cloned())
    {
        let alias = format!("client:external:{external}");
        if !aliases.contains(&alias) {
            aliases.push(alias);
        }
    }
    json!({
        "type": "client",
        "id": id,
        "canonical_ref": format!("client:{id}"),
        "aliases": aliases,
        "name": row.get::<String, _>("name"),
        "email": email,
        "organization": row.get::<Option<String>, _>("organization"),
        "status": row.get::<Option<String>, _>("status"),
        "external_id": external_id,
        "external_ref": external_ref,
        "source_external_ids": mirrored,
        "source_id": row.get::<Option<Uuid>, _>("source_id"),
        "updated_at": row.get::<String, _>("updated_at"),
    })
}

fn request_json(row: &PgRow) -> Value {
    let id: Uuid = row.get("id");
    let source_ref: Option<String> = row.get("source_ref");
    let mut aliases = vec![format!("request:{id}")];
    if let Some(source_ref) = &source_ref {
        aliases.push(format!("request:{source_ref}"));
    }
    json!({
        "type": "request",
        "id": id,
        "canonical_ref": format!("request:{id}"),
        "aliases": aliases,
        "customer_id": row.get::<Option<Uuid>, _>("customer_id"),
        "task_id": row.get::<Option<Uuid>, _>("task_id"),
        "source": row.get::<String, _>("source"),
        "source_ref": source_ref,
        "title": row.get::<String, _>("title"),
        "request_type": row.get::<String, _>("request_type"),
        "status": row.get::<String, _>("status"),
        "priority": row.get::<i32, _>("priority"),
        "updated_at": row.get::<String, _>("updated_at"),
    })
}

fn task_json(row: &PgRow) -> Value {
    let id: Uuid = row.get("id");
    let display_number: i32 = row.get("display_number");
    let refs: SqlxJson<Value> = row.get("capability_refs");
    let entity_refs = refs
        .0
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter(|item| item["kind"] == "label")
                .filter_map(|item| item["ref"].as_str())
                .filter_map(|r| r.strip_prefix("entity:"))
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let navigator_actions = refs
        .0
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter(|item| item["kind"] == "ticket" && item["role"] == "navigator_action")
                .filter_map(|item| item["ref"].as_str())
                .filter_map(|r| r.strip_prefix("navigator:"))
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    json!({
        "type": "task",
        "id": id,
        "canonical_ref": format!("task:{id}"),
        "aliases": [format!("task:{id}"), format!("task:#{display_number}")],
        "display_number": display_number,
        "title": row.get::<String, _>("title"),
        "state": row.get::<String, _>("state"),
        "owner_persona": row.get::<Option<String>, _>("owner_persona"),
        "priority": row.get::<i32, _>("priority"),
        "requires_human": row.get::<bool, _>("requires_human"),
        "entity_refs": entity_refs,
        "navigator_action_ids": navigator_actions,
        "created_at": row.get::<String, _>("created_at"),
    })
}

fn message_json(row: &PgRow) -> Value {
    let id: Uuid = row.get("id");
    let thread_id: Option<String> = row.get("thread_id");
    let message_id: Option<String> = row.get("message_id");
    let mut aliases = vec![format!("message:{id}")];
    if let Some(message_id) = &message_id {
        aliases.push(format!("message:{message_id}"));
    }
    json!({
        "type": "message",
        "id": id,
        "canonical_ref": format!("message:{id}"),
        "aliases": aliases,
        "thread_ref": thread_id.as_ref().map(|t| format!("thread:{t}")),
        "thread_id": thread_id,
        "message_id": message_id,
        "mailbox": row.get::<String, _>("mailbox"),
        "from_address": row.get::<String, _>("from_address"),
        "subject": row.get::<String, _>("subject"),
        "status": row.get::<String, _>("status"),
        "created_at": row.get::<String, _>("created_at"),
    })
}

fn business_json(kind: &str, row: &PgRow) -> Value {
    let id: Uuid = row.get("id");
    let external_id: Option<String> = row.get("external_id");
    let mut aliases = vec![format!("{kind}:{id}")];
    if let Some(external_id) = &external_id {
        aliases.push(format!("{kind}:external:{external_id}"));
    }
    let mut value = json!({
        "type": kind,
        "id": id,
        "canonical_ref": format!("{kind}:{id}"),
        "aliases": aliases,
        "external_id": external_id,
        "customer_external_id": row.get::<Option<String>, _>("customer_external_id"),
        "status": row.get::<Option<String>, _>("status"),
        "source_id": row.get::<Option<Uuid>, _>("source_id"),
        "updated_at": row.get::<String, _>("updated_at"),
    });
    if kind == "ticket" {
        value["subject"] = json!(row.get::<String, _>("subject"));
        value["priority"] = json!(row.get::<Option<String>, _>("priority"));
    } else {
        value["total_amount"] = json!(row.get::<Option<f64>, _>("total_amount"));
        value["currency"] = json!(row.get::<String, _>("currency"));
    }
    value
}

// ---------------------------------------------------------------------------
// Lookups
// ---------------------------------------------------------------------------

const CLIENT_COLUMNS: &str = "id, name, email, organization, status, external_ref, \
     external_id, source_id, updated_at::text AS updated_at, \
     (SELECT COALESCE(jsonb_agg(DISTINCT s.external_id), '[]'::jsonb) \
        FROM company_customer_source_records s \
       WHERE s.company_id = company_customers.company_id AND s.customer_id = company_customers.id) AS source_external_ids";
const REQUEST_COLUMNS: &str = "id, customer_id, task_id, source, source_ref, title, request_type, status, priority, updated_at::text AS updated_at";
const TASK_COLUMNS: &str = "id, title, state, owner_persona, priority, display_number, requires_human, capability_refs, created_at::text AS created_at";
const MESSAGE_COLUMNS: &str = "id, thread_id, message_id, mailbox, from_address, subject, status, created_at::text AS created_at";

fn business_table(kind: &str) -> Option<(&'static str, &'static str)> {
    match kind {
        "order" => Some((
            "company_orders",
            "id, external_id, customer_external_id, status, total_amount, currency, source_id, updated_at::text AS updated_at",
        )),
        "ticket" => Some((
            "company_tickets",
            "id, external_id, customer_external_id, subject, status, priority, source_id, updated_at::text AS updated_at",
        )),
        "invoice" => Some((
            "company_invoices",
            "id, external_id, customer_external_id, status, total_amount, currency, source_id, updated_at::text AS updated_at",
        )),
        _ => None,
    }
}

async fn lookup_clients(
    pool: &PgPool,
    company_id: Uuid,
    selector: &str,
) -> Result<Vec<Value>, ApiError> {
    let (id, mode, value) = parse_selector(selector);
    let sql = format!(
        "SELECT {CLIENT_COLUMNS} FROM company_customers
         WHERE company_id=$1 AND (
           ($2::uuid IS NOT NULL AND id=$2)
           OR ($3='email' AND lower(email)=lower($4))
           OR ($3='external' AND (external_id=$4 OR external_ref=$4
                OR EXISTS (SELECT 1 FROM company_customer_source_records s
                            WHERE s.company_id=company_customers.company_id AND s.customer_id=company_customers.id AND s.external_id=$4)))
           OR ($3='any' AND (external_id=$4 OR external_ref=$4 OR lower(email)=lower($4)
                OR EXISTS (SELECT 1 FROM company_customer_source_records s
                            WHERE s.company_id=company_customers.company_id AND s.customer_id=company_customers.id AND s.external_id=$4)))
         )
         ORDER BY updated_at DESC LIMIT $5"
    );
    let mut tx = company_os_core::database::begin_read_only_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| db("navigator client scope", error))?;
    let rows = sqlx::query(&sql)
        .bind(company_id)
        .bind(id)
        .bind(mode)
        .bind(value)
        .bind(SEARCH_LIMIT)
        .fetch_all(&mut *tx)
        .await
        .map_err(|error| db("navigator context clients", error))?;
    tx.commit()
        .await
        .map_err(|error| db("navigator client scope", error))?;
    Ok(rows.iter().map(client_json).collect())
}

async fn lookup_requests(
    pool: &PgPool,
    company_id: Uuid,
    selector: &str,
) -> Result<Vec<Value>, ApiError> {
    let (id, _, value) = parse_selector(selector);
    let sql = format!(
        "SELECT {REQUEST_COLUMNS} FROM customer_requests
         WHERE company_id=$1 AND (($2::uuid IS NOT NULL AND id=$2) OR ($2::uuid IS NULL AND source_ref=$3))
         ORDER BY updated_at DESC LIMIT $4"
    );
    let rows = sqlx::query(&sql)
        .bind(company_id)
        .bind(id)
        .bind(value)
        .bind(SEARCH_LIMIT)
        .fetch_all(pool)
        .await
        .map_err(|error| db("navigator context requests", error))?;
    Ok(rows.iter().map(request_json).collect())
}

async fn lookup_tasks(
    pool: &PgPool,
    company_id: Uuid,
    selector: &str,
) -> Result<Vec<Value>, ApiError> {
    let (id, mode, value) = parse_selector(selector);
    let number: Option<i32> = (mode == "number")
        .then(|| value.parse::<i32>().ok())
        .flatten();
    if id.is_none() && number.is_none() {
        return Ok(Vec::new());
    }
    let sql = format!(
        "SELECT {TASK_COLUMNS} FROM tasks
         WHERE company_id=$1 AND (($2::uuid IS NOT NULL AND id=$2) OR ($3::int IS NOT NULL AND display_number=$3))
         ORDER BY created_at DESC LIMIT $4"
    );
    let rows = sqlx::query(&sql)
        .bind(company_id)
        .bind(id)
        .bind(number)
        .bind(SEARCH_LIMIT)
        .fetch_all(pool)
        .await
        .map_err(|error| db("navigator context tasks", error))?;
    Ok(rows.iter().map(task_json).collect())
}

async fn lookup_messages(
    pool: &PgPool,
    company_id: Uuid,
    selector: &str,
) -> Result<Vec<Value>, ApiError> {
    let (id, _, value) = parse_selector(selector);
    let sql = format!(
        "SELECT {MESSAGE_COLUMNS} FROM company_email_operator_queue
         WHERE company_id=$1 AND (($2::uuid IS NOT NULL AND id=$2) OR ($2::uuid IS NULL AND message_id=$3))
         ORDER BY created_at DESC LIMIT $4"
    );
    let rows = sqlx::query(&sql)
        .bind(company_id)
        .bind(id)
        .bind(value)
        .bind(SEARCH_LIMIT)
        .fetch_all(pool)
        .await
        .map_err(|error| db("navigator context messages", error))?;
    Ok(rows.iter().map(message_json).collect())
}

async fn thread_messages(
    pool: &PgPool,
    company_id: Uuid,
    thread_id: &str,
) -> Result<Vec<Value>, ApiError> {
    let sql = format!(
        "SELECT {MESSAGE_COLUMNS} FROM company_email_operator_queue
         WHERE company_id=$1 AND thread_id=$2 ORDER BY created_at ASC LIMIT $3"
    );
    let rows = sqlx::query(&sql)
        .bind(company_id)
        .bind(thread_id)
        .bind(RELATED_LIMIT)
        .fetch_all(pool)
        .await
        .map_err(|error| db("navigator context thread", error))?;
    Ok(rows.iter().map(message_json).collect())
}

fn thread_json(thread_id: &str, messages: &[Value]) -> Value {
    let mut senders = messages
        .iter()
        .filter_map(|m| m["from_address"].as_str().map(str::to_owned))
        .collect::<Vec<_>>();
    senders.sort();
    senders.dedup();
    json!({
        "type": "thread",
        "id": thread_id,
        "canonical_ref": format!("thread:{thread_id}"),
        "aliases": [format!("thread:{thread_id}")],
        "message_count": messages.len(),
        "subject": messages.first().map(|m| m["subject"].clone()).unwrap_or(Value::Null),
        "mailbox": messages.first().map(|m| m["mailbox"].clone()).unwrap_or(Value::Null),
        "from_addresses": senders,
        "latest_status": messages.last().map(|m| m["status"].clone()).unwrap_or(Value::Null),
        "first_at": messages.first().map(|m| m["created_at"].clone()).unwrap_or(Value::Null),
        "last_at": messages.last().map(|m| m["created_at"].clone()).unwrap_or(Value::Null),
    })
}

async fn lookup_business(
    pool: &PgPool,
    company_id: Uuid,
    kind: &str,
    selector: &str,
) -> Result<Vec<Value>, ApiError> {
    let Some((table, columns)) = business_table(kind) else {
        return Ok(Vec::new());
    };
    let (id, _, value) = parse_selector(selector);
    let sql = format!(
        "SELECT {columns} FROM {table}
         WHERE company_id=$1 AND (($2::uuid IS NOT NULL AND id=$2) OR ($2::uuid IS NULL AND external_id=$3))
         ORDER BY updated_at DESC LIMIT $4"
    );
    let rows = sqlx::query(&sql)
        .bind(company_id)
        .bind(id)
        .bind(value)
        .bind(SEARCH_LIMIT)
        .fetch_all(pool)
        .await
        .map_err(|error| db("navigator context business object", error))?;
    Ok(rows.iter().map(|row| business_json(kind, row)).collect())
}

async fn lookup(
    pool: &PgPool,
    company_id: Uuid,
    kind: &str,
    selector: &str,
) -> Result<Vec<Value>, ApiError> {
    match kind {
        "client" => lookup_clients(pool, company_id, selector).await,
        "request" => lookup_requests(pool, company_id, selector).await,
        "task" => lookup_tasks(pool, company_id, selector).await,
        "message" => lookup_messages(pool, company_id, selector).await,
        "thread" => {
            let messages = thread_messages(pool, company_id, selector).await?;
            Ok(if messages.is_empty() {
                Vec::new()
            } else {
                vec![thread_json(selector, &messages)]
            })
        }
        "order" | "ticket" | "invoice" => lookup_business(pool, company_id, kind, selector).await,
        "action" => {
            if selector.len() != 64 || !selector.chars().all(|c| c.is_ascii_hexdigit()) {
                return Ok(Vec::new());
            }
            Ok(lifecycle::load_action_state(pool, company_id, selector)
                .await?
                .map(|state| {
                    let mut summary = state.summary();
                    summary["type"] = json!("action");
                    summary["id"] = json!(selector);
                    summary["canonical_ref"] = json!(format!("action:{selector}"));
                    summary["aliases"] = json!([format!("action:{selector}")]);
                    vec![summary]
                })
                .unwrap_or_default())
        }
        _ => Ok(Vec::new()),
    }
}

/// Resolve one `<kind>_ref` input into a binding for the action lifecycle.
pub(crate) async fn resolve_binding(
    pool: &PgPool,
    company_id: Uuid,
    kind: &str,
    raw: &str,
) -> Result<Binding, ApiError> {
    let Some(domain) = domain(kind) else {
        return Err(crate::company_os::bad_request(&format!(
            "`{kind}` is not a known entity domain"
        )));
    };
    let selector = selector_of(kind, raw);
    match domain.status {
        StoreStatus::Unavailable | StoreStatus::Computed => Ok(Binding {
            input_ref: raw.to_owned(),
            canonical_ref: format!("{kind}:{selector}"),
            kind: kind.to_owned(),
            status: "by_reference",
            summary: json!({"store": domain.store, "store_status": domain.status.as_str(), "reason": domain.reason}),
        }),
        StoreStatus::Available => {
            let mut candidates = lookup(pool, company_id, kind, selector).await?;
            match candidates.len() {
                0 => Ok(Binding {
                    input_ref: raw.to_owned(),
                    canonical_ref: format!("{kind}:{selector}"),
                    kind: kind.to_owned(),
                    status: "unresolved",
                    summary: json!({"store": domain.store, "reason": "no row matches this selector"}),
                }),
                1 => {
                    let candidate = candidates.remove(0);
                    Ok(Binding {
                        input_ref: raw.to_owned(),
                        canonical_ref: candidate["canonical_ref"]
                            .as_str()
                            .unwrap_or(selector)
                            .to_owned(),
                        kind: kind.to_owned(),
                        status: "resolved",
                        summary: candidate,
                    })
                }
                _ => Ok(Binding {
                    input_ref: raw.to_owned(),
                    canonical_ref: format!("{kind}:{selector}"),
                    kind: kind.to_owned(),
                    status: "ambiguous",
                    summary: json!({"store": domain.store, "candidates": candidates}),
                }),
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Related-entity joins
// ---------------------------------------------------------------------------

async fn tasks_labelled(
    pool: &PgPool,
    company_id: Uuid,
    canonical_ref: &str,
) -> Result<Vec<Value>, ApiError> {
    let needle = json!([{ "kind": "label", "ref": format!("entity:{canonical_ref}") }]);
    let sql = format!(
        "SELECT {TASK_COLUMNS} FROM tasks
         WHERE company_id=$1 AND capability_refs @> $2
         ORDER BY created_at DESC LIMIT $3"
    );
    let rows = sqlx::query(&sql)
        .bind(company_id)
        .bind(SqlxJson(needle))
        .bind(RELATED_LIMIT)
        .fetch_all(pool)
        .await
        .map_err(|error| db("navigator context labelled tasks", error))?;
    Ok(rows.iter().map(task_json).collect())
}

async fn client_by_id(
    pool: &PgPool,
    company_id: Uuid,
    id: Uuid,
) -> Result<Option<Value>, ApiError> {
    let sql =
        format!("SELECT {CLIENT_COLUMNS} FROM company_customers WHERE company_id=$1 AND id=$2");
    let mut tx = company_os_core::database::begin_read_only_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| db("navigator client scope", error))?;
    let row = sqlx::query(&sql)
        .bind(company_id)
        .bind(id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|error| db("navigator context client by id", error))?;
    tx.commit()
        .await
        .map_err(|error| db("navigator client scope", error))?;
    Ok(row.as_ref().map(client_json))
}

async fn clients_by_external(
    pool: &PgPool,
    company_id: Uuid,
    external: &str,
) -> Result<Vec<Value>, ApiError> {
    let sql = format!(
        "SELECT {CLIENT_COLUMNS} FROM company_customers
         WHERE company_id=$1 AND (external_id=$2 OR external_ref=$2
           OR EXISTS (SELECT 1 FROM company_customer_source_records s
                       WHERE s.company_id=company_customers.company_id AND s.customer_id=company_customers.id AND s.external_id=$2))
         ORDER BY updated_at DESC LIMIT $3"
    );
    let mut tx = company_os_core::database::begin_read_only_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| db("navigator client scope", error))?;
    let rows = sqlx::query(&sql)
        .bind(company_id)
        .bind(external)
        .bind(SEARCH_LIMIT)
        .fetch_all(&mut *tx)
        .await
        .map_err(|error| db("navigator context client by external id", error))?;
    tx.commit()
        .await
        .map_err(|error| db("navigator client scope", error))?;
    let mut clients: Vec<Value> = rows.iter().map(client_json).collect();
    if clients.len() > 1 {
        // One external string resolving to several canonical clients is a genuine
        // ambiguity, not a ranking problem. Say so, rather than let a caller quietly
        // take the first row and traverse into the wrong customer's history.
        for client in &mut clients {
            client["ambiguous_external_ref"] = json!(external);
        }
    }
    Ok(clients)
}

async fn clients_by_emails(
    pool: &PgPool,
    company_id: Uuid,
    emails: &[String],
) -> Result<Vec<Value>, ApiError> {
    if emails.is_empty() {
        return Ok(Vec::new());
    }
    let lowered = emails.iter().map(|e| e.to_lowercase()).collect::<Vec<_>>();
    let sql = format!(
        "SELECT {CLIENT_COLUMNS} FROM company_customers
         WHERE company_id=$1 AND lower(email) = ANY($2) ORDER BY updated_at DESC LIMIT $3"
    );
    let mut tx = company_os_core::database::begin_read_only_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| db("navigator client scope", error))?;
    let rows = sqlx::query(&sql)
        .bind(company_id)
        .bind(&lowered)
        .bind(RELATED_LIMIT)
        .fetch_all(&mut *tx)
        .await
        .map_err(|error| db("navigator context clients by email", error))?;
    tx.commit()
        .await
        .map_err(|error| db("navigator client scope", error))?;
    Ok(rows.iter().map(client_json).collect())
}

async fn task_by_id(pool: &PgPool, company_id: Uuid, id: Uuid) -> Result<Option<Value>, ApiError> {
    let sql = format!("SELECT {TASK_COLUMNS} FROM tasks WHERE company_id=$1 AND id=$2");
    let row = sqlx::query(&sql)
        .bind(company_id)
        .bind(id)
        .fetch_optional(pool)
        .await
        .map_err(|error| db("navigator context task by id", error))?;
    Ok(row.as_ref().map(task_json))
}

async fn requests_where(
    pool: &PgPool,
    company_id: Uuid,
    column: &str,
    id: Uuid,
) -> Result<Vec<Value>, ApiError> {
    debug_assert!(matches!(column, "customer_id" | "task_id"));
    let sql = format!(
        "SELECT {REQUEST_COLUMNS} FROM customer_requests
         WHERE company_id=$1 AND {column}=$2 ORDER BY updated_at DESC LIMIT $3"
    );
    let rows = sqlx::query(&sql)
        .bind(company_id)
        .bind(id)
        .bind(RELATED_LIMIT)
        .fetch_all(pool)
        .await
        .map_err(|error| db("navigator context requests", error))?;
    Ok(rows.iter().map(request_json).collect())
}

async fn messages_from(
    pool: &PgPool,
    company_id: Uuid,
    email: &str,
) -> Result<Vec<Value>, ApiError> {
    let sql = format!(
        "SELECT {MESSAGE_COLUMNS} FROM company_email_operator_queue
         WHERE company_id=$1 AND lower(from_address)=lower($2) ORDER BY created_at DESC LIMIT $3"
    );
    let rows = sqlx::query(&sql)
        .bind(company_id)
        .bind(email)
        .bind(RELATED_LIMIT)
        .fetch_all(pool)
        .await
        .map_err(|error| db("navigator context messages from client", error))?;
    Ok(rows.iter().map(message_json).collect())
}

async fn business_for_customer(
    pool: &PgPool,
    company_id: Uuid,
    kind: &str,
    externals: &[String],
) -> Result<Vec<Value>, ApiError> {
    let Some((table, columns)) = business_table(kind) else {
        return Ok(Vec::new());
    };
    if externals.is_empty() {
        return Ok(Vec::new());
    }
    let sql = format!(
        "SELECT {columns} FROM {table}
         WHERE company_id=$1 AND customer_external_id = ANY($2) ORDER BY updated_at DESC LIMIT $3"
    );
    let rows = sqlx::query(&sql)
        .bind(company_id)
        .bind(externals)
        .bind(RELATED_LIMIT)
        .fetch_all(pool)
        .await
        .map_err(|error| db("navigator context business objects", error))?;
    Ok(rows.iter().map(|row| business_json(kind, row)).collect())
}

fn externals_of(client: &Value) -> Vec<String> {
    let mut out = Vec::new();
    for key in ["external_id", "external_ref"] {
        if let Some(value) = client[key].as_str() {
            if !out.iter().any(|v| v == value) {
                out.push(value.to_owned());
            }
        }
    }
    // Mirror-source ids: clients_by_external matches these in the reverse
    // direction, and business rows (orders/tickets/invoices) can carry a
    // mirror-source id as their customer_external_id, so they must be
    // included here too or related business objects go missing.
    if let Some(values) = client["source_external_ids"].as_array() {
        for value in values.iter().filter_map(Value::as_str) {
            if !out.iter().any(|v| v == value) {
                out.push(value.to_owned());
            }
        }
    }
    out
}

async fn related_for_client(
    pool: &PgPool,
    company_id: Uuid,
    client: &Value,
) -> Result<Value, ApiError> {
    let id = Uuid::parse_str(client["id"].as_str().unwrap_or_default())
        .map_err(|_| crate::company_os::bad_request("client id is not a uuid"))?;
    let canonical = format!("client:{id}");
    let requests = requests_where(pool, company_id, "customer_id", id).await?;
    let mut tasks = tasks_labelled(pool, company_id, &canonical).await?;
    for request in &requests {
        if let Some(task_id) = request["task_id"]
            .as_str()
            .and_then(|s| Uuid::parse_str(s).ok())
        {
            if !tasks.iter().any(|t| t["id"] == json!(task_id)) {
                if let Some(task) = task_by_id(pool, company_id, task_id).await? {
                    tasks.push(task);
                }
            }
        }
    }
    let messages = match client["email"].as_str() {
        Some(email) => messages_from(pool, company_id, email).await?,
        None => Vec::new(),
    };
    let externals = externals_of(client);
    Ok(json!({
        "requests": requests,
        "tasks": tasks,
        "messages": messages,
        "orders": business_for_customer(pool, company_id, "order", &externals).await?,
        "tickets": business_for_customer(pool, company_id, "ticket", &externals).await?,
        "invoices": business_for_customer(pool, company_id, "invoice", &externals).await?,
        "actions": lifecycle::actions_bound_to(pool, company_id, &canonical, RELATED_LIMIT).await?,
    }))
}

async fn related_for_task(
    pool: &PgPool,
    company_id: Uuid,
    task: &Value,
) -> Result<Value, ApiError> {
    let id = Uuid::parse_str(task["id"].as_str().unwrap_or_default())
        .map_err(|_| crate::company_os::bad_request("task id is not a uuid"))?;
    let requests = requests_where(pool, company_id, "task_id", id).await?;
    let mut clients = Vec::new();
    for request in &requests {
        if let Some(customer_id) = request["customer_id"]
            .as_str()
            .and_then(|s| Uuid::parse_str(s).ok())
        {
            if let Some(client) = client_by_id(pool, company_id, customer_id).await? {
                clients.push(client);
            }
        }
    }
    if let Some(refs) = task["entity_refs"].as_array() {
        for entity in refs.iter().filter_map(Value::as_str) {
            if let Some(client_id) = entity
                .strip_prefix("client:")
                .and_then(|s| Uuid::parse_str(s).ok())
            {
                if !clients.iter().any(|c| c["id"] == json!(client_id)) {
                    if let Some(client) = client_by_id(pool, company_id, client_id).await? {
                        clients.push(client);
                    }
                }
            }
        }
    }
    Ok(json!({
        "clients": clients,
        "requests": requests,
        "bound_entities": task["entity_refs"],
        "actions": lifecycle::actions_for_task(pool, company_id, id).await?,
    }))
}

async fn related_for_request(
    pool: &PgPool,
    company_id: Uuid,
    request: &Value,
) -> Result<Value, ApiError> {
    let client = match request["customer_id"]
        .as_str()
        .and_then(|s| Uuid::parse_str(s).ok())
    {
        Some(id) => client_by_id(pool, company_id, id).await?,
        None => None,
    };
    let task = match request["task_id"]
        .as_str()
        .and_then(|s| Uuid::parse_str(s).ok())
    {
        Some(id) => task_by_id(pool, company_id, id).await?,
        None => None,
    };
    Ok(json!({
        "clients": client.into_iter().collect::<Vec<_>>(),
        "tasks": task.into_iter().collect::<Vec<_>>(),
    }))
}

async fn related_for_mail(
    pool: &PgPool,
    company_id: Uuid,
    root: &Value,
) -> Result<Value, ApiError> {
    let thread_id = root["thread_id"].as_str().or_else(|| {
        (root["type"] == "thread")
            .then(|| root["id"].as_str())
            .flatten()
    });
    let messages = match thread_id {
        Some(thread_id) => thread_messages(pool, company_id, thread_id).await?,
        None => Vec::new(),
    };
    let mut senders = root["from_addresses"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    if let Some(from) = root["from_address"].as_str() {
        senders.push(from.to_owned());
    }
    for message in &messages {
        if let Some(from) = message["from_address"].as_str() {
            senders.push(from.to_owned());
        }
    }
    senders.sort();
    senders.dedup();
    Ok(json!({
        "clients": clients_by_emails(pool, company_id, &senders).await?,
        "messages": messages,
    }))
}

async fn related_for_business(
    pool: &PgPool,
    company_id: Uuid,
    root: &Value,
) -> Result<Value, ApiError> {
    let clients = match root["customer_external_id"].as_str() {
        Some(external) => clients_by_external(pool, company_id, external).await?,
        None => Vec::new(),
    };
    Ok(json!({ "clients": clients }))
}

async fn related_for_action(
    pool: &PgPool,
    company_id: Uuid,
    root: &Value,
) -> Result<Value, ApiError> {
    let task = match root["task_id"]
        .as_str()
        .and_then(|s| Uuid::parse_str(s).ok())
    {
        Some(id) => task_by_id(pool, company_id, id).await?,
        None => None,
    };
    Ok(json!({
        "tasks": task.into_iter().collect::<Vec<_>>(),
        "bound_entities": root["entity_bindings"],
    }))
}

async fn related_for_reference(
    pool: &PgPool,
    company_id: Uuid,
    canonical_ref: &str,
) -> Result<Value, ApiError> {
    Ok(json!({
        "tasks": tasks_labelled(pool, company_id, canonical_ref).await?,
        "actions": lifecycle::actions_bound_to(pool, company_id, canonical_ref, RELATED_LIMIT).await?,
    }))
}

fn parse_reference(raw: &str) -> Result<(&'static DomainCoverage, &str), ApiError> {
    let raw = raw.trim();
    let Some((kind, selector)) = raw.split_once(':') else {
        return Err(crate::company_os::bad_request(
            "ref must be `<domain>:<selector>`",
        ));
    };
    let kind = kind.trim().to_ascii_lowercase();
    let selector = selector.trim();
    if selector.is_empty() || selector.chars().count() > 256 {
        return Err(crate::company_os::bad_request(
            "selector must be 1..256 characters",
        ));
    }
    let Some(domain) = domain(&kind) else {
        return Err(crate::company_os::bad_request(&format!(
            "`{kind}` is not a known entity domain; known: {}",
            DOMAINS
                .iter()
                .map(|d| d.domain)
                .collect::<Vec<_>>()
                .join(", ")
        )));
    };
    Ok((domain, selector))
}

fn envelope(
    company_id: Uuid,
    query: Value,
    status: &str,
    root: Option<Value>,
    candidates: Vec<Value>,
    related: Value,
    next_action: &str,
) -> Value {
    let aliases = root
        .as_ref()
        .and_then(|r| r["aliases"].as_array().cloned())
        .unwrap_or_default();
    json!({
        "schema": CONTEXT_SCHEMA,
        "company_id": company_id,
        "query": query,
        "resolution": {
            "status": status,
            "root": root,
            "candidates": candidates,
        },
        "aliases": aliases,
        "related": related,
        "coverage": {"domains": domains_json()},
        "next_action": next_action,
        "generated_at": chrono::Utc::now().to_rfc3339(),
    })
}

/// Resolve one canonical reference into its joined context.
pub(crate) async fn resolve_context(
    pool: &PgPool,
    company_id: Uuid,
    raw: &str,
) -> Result<Value, ApiError> {
    let (domain, selector) = parse_reference(raw)?;
    let query = json!({"ref": raw, "domain": domain.domain, "selector": selector});
    let canonical = format!("{}:{selector}", domain.domain);
    if domain.status != StoreStatus::Available {
        let root = json!({
            "type": domain.domain,
            "id": selector,
            "canonical_ref": canonical,
            "aliases": [canonical],
            "store": domain.store,
            "store_status": domain.status.as_str(),
            "reason": domain.reason,
        });
        let related = related_for_reference(pool, company_id, &canonical).await?;
        return Ok(envelope(
            company_id,
            query,
            "by_reference",
            Some(root),
            Vec::new(),
            related,
            "bind this reference in a navigator action; the lowered task carries it and appears here",
        ));
    }
    let mut candidates = lookup(pool, company_id, domain.domain, selector).await?;
    match candidates.len() {
        0 => Ok(envelope(
            company_id,
            query,
            "unresolved",
            None,
            Vec::new(),
            json!({}),
            "no row matches; search with `q=` or check the alias form (uuid, email:, external:, #number)",
        )),
        1 => {
            let root = candidates.remove(0);
            let related = match domain.domain {
                "client" => related_for_client(pool, company_id, &root).await?,
                "task" => related_for_task(pool, company_id, &root).await?,
                "request" => related_for_request(pool, company_id, &root).await?,
                "message" | "thread" => related_for_mail(pool, company_id, &root).await?,
                "order" | "ticket" | "invoice" => {
                    related_for_business(pool, company_id, &root).await?
                }
                "action" => related_for_action(pool, company_id, &root).await?,
                _ => json!({}),
            };
            Ok(envelope(
                company_id,
                query,
                "resolved",
                Some(root),
                Vec::new(),
                related,
                "use the canonical_ref as the entity binding when planning a navigator action",
            ))
        }
        _ => Ok(envelope(
            company_id,
            query,
            "ambiguous",
            None,
            candidates,
            json!({}),
            "pick one candidate and resolve it by canonical_ref",
        )),
    }
}

/// Plain-text search across clients, tasks, and requests.
pub(crate) async fn search_context(
    pool: &PgPool,
    company_id: Uuid,
    q: &str,
) -> Result<Value, ApiError> {
    let q = q.trim();
    if q.is_empty() || q.chars().count() > 200 {
        return Err(crate::company_os::bad_request(
            "q must be 1..200 characters",
        ));
    }
    let clients_sql = format!(
        "SELECT {CLIENT_COLUMNS} FROM company_customers
         WHERE company_id=$1 AND (strpos(lower(name), lower($2)) > 0
            OR strpos(lower(coalesce(email,'')), lower($2)) > 0
            OR strpos(lower(coalesce(organization,'')), lower($2)) > 0)
         ORDER BY updated_at DESC LIMIT $3"
    );
    let mut tx = company_os_core::database::begin_read_only_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| db("navigator client scope", error))?;
    let clients = sqlx::query(&clients_sql)
        .bind(company_id)
        .bind(q)
        .bind(SEARCH_LIMIT)
        .fetch_all(&mut *tx)
        .await
        .map_err(|error| db("navigator search clients", error))?;
    tx.commit()
        .await
        .map_err(|error| db("navigator client scope", error))?;
    let tasks_sql = format!(
        "SELECT {TASK_COLUMNS} FROM tasks
         WHERE company_id=$1 AND strpos(lower(title), lower($2)) > 0
         ORDER BY created_at DESC LIMIT $3"
    );
    let tasks = sqlx::query(&tasks_sql)
        .bind(company_id)
        .bind(q)
        .bind(SEARCH_LIMIT)
        .fetch_all(pool)
        .await
        .map_err(|error| db("navigator search tasks", error))?;
    let requests_sql = format!(
        "SELECT {REQUEST_COLUMNS} FROM customer_requests
         WHERE company_id=$1 AND strpos(lower(title), lower($2)) > 0
         ORDER BY updated_at DESC LIMIT $3"
    );
    let requests = sqlx::query(&requests_sql)
        .bind(company_id)
        .bind(q)
        .bind(SEARCH_LIMIT)
        .fetch_all(pool)
        .await
        .map_err(|error| db("navigator search requests", error))?;
    let mut candidates = clients.iter().map(client_json).collect::<Vec<_>>();
    candidates.extend(tasks.iter().map(task_json));
    candidates.extend(requests.iter().map(request_json));
    Ok(envelope(
        company_id,
        json!({"q": q}),
        if candidates.is_empty() {
            "unresolved"
        } else {
            "candidates"
        },
        None,
        candidates,
        json!({}),
        "resolve one candidate by canonical_ref for the joined context",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selector_strips_only_its_own_kind_prefix() {
        assert_eq!(selector_of("property", "property:velora-12"), "velora-12");
        assert_eq!(selector_of("property", "velora-12"), "velora-12");
        assert_eq!(selector_of("property", "lease:4B"), "lease:4B");
        assert_eq!(selector_of("client", "client:email:a@b.c"), "email:a@b.c");
    }

    #[test]
    fn selector_modes_cover_uuid_email_external_and_number() {
        let id = Uuid::from_u128(42);
        assert_eq!(parse_selector(&id.to_string()).0, Some(id));
        assert_eq!(parse_selector("email:Jane@Example.com").1, "email");
        assert_eq!(parse_selector("external:crm-77").2, "crm-77");
        assert_eq!(parse_selector("ref:crm-77").1, "external");
        assert_eq!(parse_selector("#42"), (None, "number", "42".into()));
        assert_eq!(parse_selector("#4x").1, "any");
        assert_eq!(parse_selector("velora-12").1, "any");
    }

    #[test]
    fn every_domain_is_unique_and_classified() {
        let mut names = DOMAINS.iter().map(|d| d.domain).collect::<Vec<_>>();
        names.sort();
        let before = names.len();
        names.dedup();
        assert_eq!(before, names.len());
        for required in [
            "client",
            "task",
            "request",
            "message",
            "thread",
            "order",
            "ticket",
            "invoice",
            "action",
            "opportunity",
        ] {
            assert!(domain(required).is_some(), "missing domain {required}");
        }
        assert_eq!(domain("property").unwrap().status, StoreStatus::Unavailable);
        assert_eq!(domain("deal").unwrap().status, StoreStatus::Unavailable);
        assert!(domain("spaceship").is_none());
        assert!(parse_reference("spaceship:1").is_err());
        assert!(parse_reference("client").is_err());
        assert_eq!(
            parse_reference("Client:email:x@y.z").unwrap().1,
            "email:x@y.z"
        );
    }
}
