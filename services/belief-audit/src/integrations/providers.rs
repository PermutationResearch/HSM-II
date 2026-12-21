//! Customer-scoped, read-only provider adapters with receipt-bearing source documents.

use std::collections::BTreeSet;

use base64::engine::general_purpose::{URL_SAFE, URL_SAFE_NO_PAD};
use base64::Engine;
use chrono::{DateTime, SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::accounts::{Account, Provider};
use super::transport::{percent_encode, request_json, Body, Request, Transport};
use crate::ingest::RawDocument;
use crate::{CommercialItem, Error, Result};

/// Source documents and externally grounded commercial receipts from one sync.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncBatch {
    pub documents: Vec<RawDocument>,
    pub commercial: Vec<CommercialItem>,
}

impl SyncBatch {
    fn empty() -> Self {
        Self {
            documents: Vec::new(),
            commercial: Vec::new(),
        }
    }
}

pub(crate) fn verify(account: &Account, token: &str, transport: &impl Transport) -> Result<String> {
    let path = match account.provider {
        Provider::Stripe => "/v1/account".to_owned(),
        Provider::Gmail => "/gmail/v1/users/me/profile".to_owned(),
        Provider::Hubspot => format!(
            "/crm/v3/objects/contacts/{}?properties=email",
            percent_encode(&account.remote_customer)
        ),
    };
    let result = get(account, token, &path, transport)?;
    let field = if account.provider == Provider::Gmail {
        "emailAddress"
    } else {
        "id"
    };
    let identity = string(&result, field)?;
    if account.provider == Provider::Hubspot && identity != account.remote_customer {
        return Err(Error::conflict(
            "HubSpot returned a different contact than the requested scope",
        ));
    }
    Ok(identity.to_owned())
}

pub(crate) fn sync(
    account: &Account,
    token: &str,
    transport: &impl Transport,
) -> Result<SyncBatch> {
    match account.provider {
        Provider::Stripe => stripe(account, token, transport),
        Provider::Gmail => gmail(account, token, transport),
        Provider::Hubspot => hubspot(account, token, transport),
    }
}

fn get(account: &Account, token: &str, path: &str, transport: &impl Transport) -> Result<Value> {
    let mut headers = vec![("Authorization".into(), format!("Bearer {token}"))];
    if account.provider == Provider::Stripe {
        // Pin the documented response contract used for payment authority.
        headers.push(("Stripe-Version".into(), "2024-10-28.acacia".into()));
    }
    request_json(
        transport,
        Request {
            method: "GET".into(),
            url: format!("{}{path}", account.endpoint().trim_end_matches('/')),
            headers,
            body: Body::Empty,
        },
    )
}

fn stripe(account: &Account, token: &str, transport: &impl Transport) -> Result<SyncBatch> {
    let mut result = SyncBatch::empty();
    let mut after: Option<String> = None;
    let mut cursors = BTreeSet::new();
    loop {
        let mut path = format!(
            "/v1/invoices?customer={}&status=paid&limit=100",
            percent_encode(&account.remote_customer)
        );
        if let Some(cursor) = &after {
            path.push_str(&format!("&starting_after={}", percent_encode(cursor)));
        }
        let page = get(account, token, &path, transport)?;
        let invoices = array(&page, "data")?;
        for invoice in invoices {
            let customer = invoice["customer"]
                .as_str()
                .or_else(|| invoice["customer"]["id"].as_str());
            if customer != Some(account.remote_customer.as_str()) {
                return Err(Error::conflict(
                    "Stripe response contains an invoice outside the selected customer",
                ));
            }
            let id = string(invoice, "id")?;
            let occurred = invoice["status_transitions"]["paid_at"]
                .as_i64()
                .or_else(|| invoice["created"].as_i64())
                .ok_or_else(|| Error::invalid("Stripe invoice has no occurrence timestamp"))?;
            let occurred_at = seconds(occurred)?;
            let amount = invoice["amount_paid"]
                .as_i64()
                .ok_or_else(|| Error::invalid("Stripe invoice has no exact amount_paid"))?;
            let live = invoice["livemode"].as_bool().unwrap_or(false);
            let in_band = invoice["paid_out_of_band"].as_bool() == Some(false);
            let paid = invoice["status"] == "paid" && amount > 0;
            let evidence_ref = format!("stripe://{}/invoices/{id}", account.name);
            let description = invoice["description"].as_str().unwrap_or("");
            result.documents.push(RawDocument {
                source_type:"stripe".into(),source_id:format!("stripe:{}:{id}",account.name),
                evidence_ref:evidence_ref.clone(),occurred_at:occurred_at.clone(),
                text:format!("Stripe invoice {id}: status={}, amount_paid={} {}, live={}, paid_out_of_band={}. {}",invoice["status"].as_str().unwrap_or("unknown"),amount,invoice["currency"].as_str().unwrap_or("unknown"),live,invoice["paid_out_of_band"],description),
                metadata:json!({"provider":"stripe","account":account.name,"remote_id":id,"customer_id":account.remote_customer,"livemode":live,"authority":"provider_api"}),
            });
            if paid && live && in_band {
                result.commercial.push(CommercialItem {
                    source_id: format!("stripe:{}:{id}:payment", account.name),
                    evidence_ref,
                    occurred_at,
                    kind: "payment_received".into(),
                    source_authority: "payment_receipt".into(),
                    confidence: "verified".into(),
                    supersedes_id: None,
                });
            }
        }
        if page["has_more"].as_bool() != Some(true) {
            break;
        }
        let next = invoices
            .last()
            .and_then(|v| v["id"].as_str())
            .ok_or_else(|| Error::invalid("Stripe pagination has_more without a last invoice"))?
            .to_owned();
        if !cursors.insert(next.clone()) {
            return Err(Error::conflict("Stripe pagination cursor repeated"));
        }
        after = Some(next);
    }
    Ok(result)
}

fn gmail(account: &Account, token: &str, transport: &impl Transport) -> Result<SyncBatch> {
    let mut result = SyncBatch::empty();
    let query = format!(
        "{{from:{} to:{}}}",
        account.remote_customer, account.remote_customer
    );
    let mut next: Option<String> = None;
    let mut cursors = BTreeSet::new();
    let mut seen = BTreeSet::new();
    loop {
        let mut path = format!(
            "/gmail/v1/users/me/messages?maxResults=500&q={}",
            percent_encode(&query)
        );
        if let Some(cursor) = &next {
            path.push_str(&format!("&pageToken={}", percent_encode(cursor)));
        }
        let page = get(account, token, &path, transport)?;
        let messages = page["messages"].as_array().cloned().unwrap_or_default();
        for summary in messages {
            let id = string(&summary, "id")?;
            if !seen.insert(id.to_owned()) {
                continue;
            }
            let message = get(
                account,
                token,
                &format!(
                    "/gmail/v1/users/me/messages/{}?format=full",
                    percent_encode(id)
                ),
                transport,
            )?;
            if string(&message, "id")? != id {
                return Err(Error::conflict("Gmail returned a different message ID"));
            }
            let payload = &message["payload"];
            if !message_mentions(payload, &account.remote_customer) {
                continue;
            }
            let body = gmail_body(account, token, id, payload, transport)?;
            if body.trim().is_empty() {
                continue;
            }
            let millis = string(&message, "internalDate")?
                .parse::<i64>()
                .map_err(|_| Error::invalid("Gmail internalDate is invalid"))?;
            let occurred_at = DateTime::<Utc>::from_timestamp_millis(millis)
                .ok_or_else(|| Error::invalid("Gmail internalDate is out of range"))?
                .to_rfc3339_opts(SecondsFormat::Micros, true);
            let headers = payload["headers"].as_array().cloned().unwrap_or_default();
            let subject = header(&headers, "subject").unwrap_or_default();
            let from = header(&headers, "from").unwrap_or_default();
            let to = header(&headers, "to").unwrap_or_default();
            result.documents.push(RawDocument {source_type:"email".into(),source_id:format!("gmail:{}:{id}",account.name),evidence_ref:format!("gmail://{}/{id}",account.name),occurred_at,text:format!("From: {from}\nTo: {to}\nSubject: {subject}\n\n{body}"),metadata:json!({"provider":"gmail","account":account.name,"remote_id":id,"thread_id":message["threadId"],"customer_email":account.remote_customer})});
        }
        let Some(cursor) = page["nextPageToken"].as_str().filter(|v| !v.is_empty()) else {
            break;
        };
        if !cursors.insert(cursor.to_owned()) {
            return Err(Error::conflict("Gmail pagination cursor repeated"));
        }
        next = Some(cursor.to_owned());
    }
    Ok(result)
}

fn header(headers: &[Value], name: &str) -> Option<String> {
    headers
        .iter()
        .find(|h| {
            h["name"]
                .as_str()
                .is_some_and(|n| n.eq_ignore_ascii_case(name))
        })
        .and_then(|h| h["value"].as_str())
        .map(str::to_owned)
}

fn message_mentions(payload: &Value, address: &str) -> bool {
    let Some(headers) = payload["headers"].as_array() else {
        return false;
    };
    headers
        .iter()
        .filter(|h| {
            h["name"].as_str().is_some_and(|n| {
                ["from", "to", "cc", "bcc"]
                    .iter()
                    .any(|key| n.eq_ignore_ascii_case(key))
            })
        })
        .filter_map(|h| h["value"].as_str())
        .any(|value| {
            mailparse::addrparse(value).is_ok_and(|addresses| {
                addresses.iter().any(|a| match a {
                    mailparse::MailAddr::Single(single) => {
                        single.addr.eq_ignore_ascii_case(address)
                    }
                    mailparse::MailAddr::Group(group) => group
                        .addrs
                        .iter()
                        .any(|single| single.addr.eq_ignore_ascii_case(address)),
                })
            })
        })
}

fn gmail_body(
    account: &Account,
    token: &str,
    id: &str,
    payload: &Value,
    transport: &impl Transport,
) -> Result<String> {
    let mut plain = Vec::new();
    let mut html = Vec::new();
    collect_body(
        account, token, id, payload, transport, &mut plain, &mut html,
    )?;
    Ok(if plain.is_empty() {
        html.join("\n\n")
    } else {
        plain.join("\n\n")
    })
}

fn collect_body(
    account: &Account,
    token: &str,
    id: &str,
    payload: &Value,
    transport: &impl Transport,
    plain: &mut Vec<String>,
    html: &mut Vec<String>,
) -> Result<()> {
    if payload["filename"].as_str().is_some_and(|v| !v.is_empty()) {
        return Ok(());
    }
    let mime = payload["mimeType"].as_str().unwrap_or("");
    if matches!(mime, "text/plain" | "text/html") {
        let mut data = payload["body"]["data"].as_str().map(str::to_owned);
        if data.is_none() {
            if let Some(attachment) = payload["body"]["attachmentId"].as_str() {
                let fetched = get(
                    account,
                    token,
                    &format!(
                        "/gmail/v1/users/me/messages/{}/attachments/{}",
                        percent_encode(id),
                        percent_encode(attachment)
                    ),
                    transport,
                )?;
                data = Some(string(&fetched, "data")?.to_owned());
            }
        }
        if let Some(data) = data {
            let bytes = URL_SAFE_NO_PAD
                .decode(&data)
                .or_else(|_| URL_SAFE.decode(&data))
                .map_err(|_| Error::invalid("Gmail body is not valid base64url"))?;
            let text =
                String::from_utf8(bytes).map_err(|_| Error::invalid("Gmail body is not UTF-8"))?;
            if mime == "text/plain" {
                plain.push(text);
            } else {
                html.push(plain_html(&text));
            }
        }
    }
    if let Some(parts) = payload["parts"].as_array() {
        for part in parts {
            collect_body(account, token, id, part, transport, plain, html)?;
        }
    }
    Ok(())
}

fn hubspot(account: &Account, token: &str, transport: &impl Transport) -> Result<SyncBatch> {
    let mut result = SyncBatch::empty();
    for activity in [
        ("notes", "hs_note_body", "crm_note"),
        ("calls", "hs_call_body", "sales_call"),
    ] {
        result
            .documents
            .extend(hubspot_activities(account, token, activity, transport)?);
    }
    Ok(result)
}

fn hubspot_activities(
    account: &Account,
    token: &str,
    activity: (&str, &str, &str),
    transport: &impl Transport,
) -> Result<Vec<RawDocument>> {
    let (object, _, _) = activity;
    let mut documents = Vec::new();
    let mut next: Option<String> = None;
    let mut cursors = BTreeSet::new();
    let mut seen = BTreeSet::new();
    loop {
        let mut path = format!(
            "/crm/v4/objects/contacts/{}/associations/{object}?limit=100",
            percent_encode(&account.remote_customer)
        );
        if let Some(cursor) = &next {
            path.push_str(&format!("&after={}", percent_encode(cursor)));
        }
        let page = get(account, token, &path, transport)?;
        for association in array(&page, "results")? {
            let id = provider_id(&association["toObjectId"])
                .ok_or_else(|| Error::invalid("HubSpot association has no target ID"))?;
            if !seen.insert(id.clone()) {
                continue;
            }
            if let Some(document) = hubspot_activity(account, token, activity, &id, transport)? {
                documents.push(document);
            }
        }
        let Some(cursor) = page.pointer("/paging/next/after").and_then(provider_id) else {
            break;
        };
        if !cursors.insert(cursor.clone()) {
            return Err(Error::conflict("HubSpot pagination cursor repeated"));
        }
        next = Some(cursor);
    }
    Ok(documents)
}

fn provider_id(value: &Value) -> Option<String> {
    value
        .as_str()
        .map(str::to_owned)
        .or_else(|| value.as_u64().map(|v| v.to_string()))
}

fn hubspot_activity(
    account: &Account,
    token: &str,
    activity: (&str, &str, &str),
    id: &str,
    transport: &impl Transport,
) -> Result<Option<RawDocument>> {
    let (object, property, source_type) = activity;
    let data = get(
        account,
        token,
        &format!(
            "/crm/v3/objects/{object}/{}?properties={property},hs_timestamp",
            percent_encode(id)
        ),
        transport,
    )?;
    if string(&data, "id")? != id {
        return Err(Error::conflict("HubSpot returned a different activity ID"));
    }
    if data["archived"].as_bool() == Some(true) {
        return Ok(None);
    }
    let properties = &data["properties"];
    let text = plain_html(properties[property].as_str().unwrap_or(""));
    if text.trim().is_empty() {
        return Ok(None);
    }
    let occurred_at = hubspot_time(string(properties, "hs_timestamp")?)?;
    Ok(Some(RawDocument {
        source_type: source_type.into(),
        source_id: format!("hubspot:{}:{object}:{id}", account.name),
        evidence_ref: format!("hubspot://{}/{object}/{id}", account.name),
        occurred_at,
        text,
        metadata: json!({"provider":"hubspot","account":account.name,"remote_id":id,"contact_id":account.remote_customer,"object":object}),
    }))
}

fn hubspot_time(value: &str) -> Result<String> {
    if let Ok(millis) = value.parse::<i64>() {
        return DateTime::<Utc>::from_timestamp_millis(millis)
            .map(|v| v.to_rfc3339_opts(SecondsFormat::Micros, true))
            .ok_or_else(|| Error::invalid("HubSpot timestamp is out of range"));
    }
    DateTime::parse_from_rfc3339(value)
        .map(|v| {
            v.with_timezone(&Utc)
                .to_rfc3339_opts(SecondsFormat::Micros, true)
        })
        .map_err(|_| Error::invalid("HubSpot timestamp is invalid"))
}

fn seconds(value: i64) -> Result<String> {
    DateTime::<Utc>::from_timestamp(value, 0)
        .map(|v| v.to_rfc3339_opts(SecondsFormat::Micros, true))
        .ok_or_else(|| Error::invalid("provider timestamp is out of range"))
}
fn string<'a>(value: &'a Value, key: &str) -> Result<&'a str> {
    value[key]
        .as_str()
        .filter(|v| !v.is_empty())
        .ok_or_else(|| Error::invalid(format!("provider response is missing {key}")))
}
fn array<'a>(value: &'a Value, key: &str) -> Result<&'a [Value]> {
    value[key]
        .as_array()
        .map(Vec::as_slice)
        .ok_or_else(|| Error::invalid(format!("provider response is missing {key}")))
}

/// Extract displayed text while dropping script/style content from CRM HTML.
pub(crate) fn plain_html(value: &str) -> String {
    let mut text = String::new();
    let mut remaining = value;
    while let Some(open) = remaining.find('<') {
        text.push_str(&remaining[..open]);
        remaining = &remaining[open + 1..];
        let Some(close) = remaining.find('>') else {
            break;
        };
        let tag = remaining[..close].trim().to_ascii_lowercase();
        remaining = &remaining[close + 1..];
        let hidden = tag
            .split_whitespace()
            .next()
            .filter(|name| matches!(*name, "script" | "style"));
        if let Some(hidden) = hidden {
            remaining = skip_hidden_html(remaining, hidden);
        }
        if matches!(tag.as_str(), "br" | "br/" | "br /" | "/p" | "/div" | "/li") {
            text.push('\n');
        }
    }
    text.push_str(remaining);
    for (entity, replacement) in [
        ("&nbsp;", " "),
        ("&lt;", "<"),
        ("&gt;", ">"),
        ("&quot;", "\""),
        ("&#39;", "'"),
        ("&amp;", "&"),
    ] {
        text = text.replace(entity, replacement);
    }
    text.trim().to_owned()
}

fn skip_hidden_html<'a>(remaining: &'a str, tag: &str) -> &'a str {
    let end = format!("</{tag}");
    let Some(index) = remaining.to_ascii_lowercase().find(&end) else {
        return "";
    };
    let trailing = &remaining[index + end.len()..];
    trailing
        .find('>')
        .map_or(trailing, |close| &trailing[close + 1..])
}
