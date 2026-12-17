//! Decode common founder-history exports into retained plain-text artifacts.

use super::RawDocument;
use crate::model::utc_text;
use crate::{Error, Result};
use chrono::{DateTime, Utc};
use mailparse::MailHeaderMap;
use serde_json::{json, Value};
use std::path::Path;

/// Provenance defaults used only when a file does not supply its own fields.
#[derive(Debug, Clone)]
pub struct FileOptions {
    pub source_type: String,
    pub occurred_at: Option<String>,
    pub evidence_ref: Option<String>,
    /// Customer's address; emails from anyone else are kept but never extracted.
    pub customer_email: Option<String>,
}
impl Default for FileOptions {
    fn default() -> Self {
        Self {
            source_type: "crm_note".into(),
            occurred_at: None,
            evidence_ref: None,
            customer_email: None,
        }
    }
}

/// Load text/Markdown, JSON/JSONL, CSV, RFC822 mail, or mbox without model calls.
/// Missing business timestamps are refused rather than replaced with import time.
pub fn load_documents(path: impl AsRef<Path>, options: &FileOptions) -> Result<Vec<RawDocument>> {
    let path = path.as_ref();
    let bytes = std::fs::read(path)?;
    let reference = options
        .evidence_ref
        .clone()
        .unwrap_or_else(|| format!("file://{}", path.display()));
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let mut documents = match ext.as_str() {
        "eml" | "email" => vec![email(&bytes, &reference, options)?],
        "mbox" => mbox(&bytes, &reference, options)?,
        "json" => json_documents(serde_json::from_slice(&bytes)?, &reference, options)?,
        "jsonl" | "ndjson" => {
            let text =
                std::str::from_utf8(&bytes).map_err(|_| Error::invalid("JSONL must be UTF-8"))?;
            let mut docs = Vec::new();
            for (index, line) in text
                .lines()
                .enumerate()
                .filter(|(_, line)| !line.trim().is_empty())
            {
                docs.extend(json_documents(
                    serde_json::from_str(line)?,
                    &format!("{reference}#line={}", index + 1),
                    options,
                )?);
            }
            docs
        }
        "csv" => csv_documents(
            std::str::from_utf8(&bytes).map_err(|_| Error::invalid("CSV must be UTF-8"))?,
            &reference,
            options,
        )?,
        _ => vec![RawDocument {
            source_type: options.source_type.clone(),
            source_id: reference.clone(),
            evidence_ref: reference.clone(),
            occurred_at: default_time(options)?,
            text: String::from_utf8(bytes).map_err(|_| {
                Error::invalid(
                    "raw text must be UTF-8; use an email decoder or transcribe binary audio",
                )
            })?,
            metadata: json!({"format":ext}),
        }],
    };
    if documents.is_empty() {
        return Err(Error::invalid("file contains no source documents"));
    }
    for doc in &mut documents {
        doc.normalize()?;
    }
    Ok(documents)
}
fn default_time(options: &FileOptions) -> Result<String> {
    options.occurred_at.clone().ok_or_else(|| {
        Error::invalid("source has no business timestamp; provide --occurred-at RFC3339")
    })
}
fn field<'a>(value: &'a Value, names: &[&str]) -> Option<&'a str> {
    names.iter().find_map(|name| {
        value
            .get(*name)
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
    })
}
fn json_documents(
    value: Value,
    reference: &str,
    options: &FileOptions,
) -> Result<Vec<RawDocument>> {
    let values = match value {
        Value::Array(values) => values,
        Value::Object(object) => {
            if let Some(Value::Array(values)) = [
                "messages",
                "notes",
                "tickets",
                "replies",
                "transcripts",
                "documents",
                "data",
                "results",
            ]
            .iter()
            .find_map(|key| object.get(*key))
            {
                values.clone()
            } else {
                vec![Value::Object(object)]
            }
        }
        _ => {
            return Err(Error::invalid(
                "JSON history must contain objects or arrays",
            ))
        }
    };
    let mut result = Vec::with_capacity(values.len());
    for (index, value) in values.into_iter().enumerate() {
        if value.get("source_type").is_some()
            && value.get("text").is_some()
            && value.get("evidence_ref").is_some()
        {
            if let Ok(document) = serde_json::from_value::<RawDocument>(value.clone()) {
                result.push(document);
                continue;
            }
        }
        let properties = value.get("properties").unwrap_or(&value);
        let body = field(
            properties,
            &[
                "text",
                "body",
                "content",
                "description",
                "transcript",
                "note",
                "hs_note_body",
                "hs_call_body",
                "snippet",
            ],
        )
        .ok_or_else(|| {
            Error::invalid(format!(
                "JSON record {} has no text/body/transcript field",
                index + 1
            ))
        })?;
        let id = field(&value, &["source_id", "id", "message_id"])
            .map(str::to_owned)
            .unwrap_or_else(|| format!("{reference}:{}", index + 1));
        let occurred = field(
            properties,
            &[
                "occurred_at",
                "created_at",
                "date",
                "timestamp",
                "hs_timestamp",
            ],
        )
        .map(str::to_owned)
        .or_else(|| options.occurred_at.clone())
        .ok_or_else(|| {
            Error::invalid(format!(
                "JSON record {} has no occurrence timestamp",
                index + 1
            ))
        })?;
        let occurred = normalize_export_time(&occurred)?;
        result.push(RawDocument {
            source_type: field(&value, &["source_type"])
                .unwrap_or(&options.source_type)
                .into(),
            source_id: id,
            evidence_ref: field(&value, &["evidence_ref", "url"])
                .map(str::to_owned)
                .unwrap_or_else(|| format!("{reference}#record={}", index + 1)),
            occurred_at: occurred,
            text: body.into(),
            metadata: json!({"format":"json","record":index+1}),
        });
    }
    Ok(result)
}
fn normalize_export_time(value: &str) -> Result<String> {
    if let Ok(seconds) = value.parse::<i64>() {
        let time = if value.len() > 11 {
            DateTime::<Utc>::from_timestamp_millis(seconds)
        } else {
            DateTime::<Utc>::from_timestamp(seconds, 0)
        };
        return time
            .map(utc_text)
            .ok_or_else(|| Error::invalid("invalid export timestamp"));
    }
    Ok(value.into())
}
fn email(bytes: &[u8], reference: &str, options: &FileOptions) -> Result<RawDocument> {
    let mail = mailparse::parse_mail(bytes).map_err(|_| Error::invalid("invalid RFC822 email"))?;
    let occurred = match mail.headers.get_first_value("Date") {
        Some(date) => mailparse::dateparse(&date)
            .ok()
            .and_then(|seconds| DateTime::<Utc>::from_timestamp(seconds, 0))
            .map(utc_text),
        None => None,
    }
    .or_else(|| options.occurred_at.clone())
    .ok_or_else(|| Error::invalid("email Date header missing or invalid; provide --occurred-at"))?;
    let id = mail
        .headers
        .get_first_value("Message-ID")
        .unwrap_or_else(|| reference.into());
    let subject = mail.headers.get_first_value("Subject").unwrap_or_default();
    let sender = mail.headers.get_first_value("From").unwrap_or_default();
    let body = mail_text(&mail)?;
    let mut metadata = json!({"format":"rfc822","subject":subject,"from":sender});
    if let Some(address) = &options.customer_email {
        metadata["customer_email"] = json!(address);
    }
    Ok(RawDocument {
        source_type: "email".into(),
        source_id: id,
        evidence_ref: reference.into(),
        occurred_at: occurred,
        text: format!("From: {sender}\nSubject: {subject}\n\n{body}"),
        metadata,
    })
}
fn mail_text(mail: &mailparse::ParsedMail<'_>) -> Result<String> {
    if mail.subparts.is_empty() {
        return mail
            .get_body()
            .map_err(|_| Error::invalid("email body cannot be decoded"));
    }
    if let Some(plain) = mail
        .subparts
        .iter()
        .find(|part| part.ctype.mimetype == "text/plain")
    {
        return mail_text(plain);
    }
    let mut bodies = Vec::new();
    for part in &mail.subparts {
        if part.ctype.mimetype.starts_with("multipart/") || part.ctype.mimetype.starts_with("text/")
        {
            bodies.push(mail_text(part)?);
        }
    }
    Ok(bodies.join("\n"))
}
fn mbox(bytes: &[u8], reference: &str, options: &FileOptions) -> Result<Vec<RawDocument>> {
    let text = std::str::from_utf8(bytes).map_err(|_| Error::invalid("mbox must be UTF-8"))?;
    let mut messages = Vec::new();
    let mut current = String::new();
    for line in text.split_inclusive('\n') {
        if line.starts_with("From ") {
            if !current.trim().is_empty() {
                messages.push(std::mem::take(&mut current));
            }
        } else {
            current.push_str(line);
        }
    }
    if !current.trim().is_empty() {
        messages.push(current);
    }
    messages
        .iter()
        .enumerate()
        .map(|(index, message)| {
            email(
                message.as_bytes(),
                &format!("{reference}#message={}", index + 1),
                options,
            )
        })
        .collect()
}
fn csv_documents(text: &str, reference: &str, options: &FileOptions) -> Result<Vec<RawDocument>> {
    let mut rows = Vec::<Vec<String>>::new();
    let mut row = Vec::new();
    let mut cell = String::new();
    let mut quoted = false;
    let mut chars = text.chars().peekable();
    while let Some(character) = chars.next() {
        match character {
            '"' if quoted && chars.peek() == Some(&'"') => {
                cell.push('"');
                chars.next();
            }
            '"' => quoted = !quoted,
            ',' if !quoted => row.push(std::mem::take(&mut cell)),
            '\n' if !quoted => {
                row.push(std::mem::take(&mut cell));
                if row.iter().any(|s| !s.is_empty()) {
                    rows.push(std::mem::take(&mut row));
                } else {
                    row.clear();
                }
            }
            '\r' if !quoted => {}
            c => cell.push(c),
        }
    }
    if quoted {
        return Err(Error::invalid("unterminated quoted CSV field"));
    }
    if !cell.is_empty() || !row.is_empty() {
        row.push(cell);
        rows.push(row);
    }
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    let headers = rows.remove(0);
    let mut values = Vec::new();
    for row in rows {
        if row.len() != headers.len() {
            return Err(Error::invalid("CSV row does not match its header"));
        }
        let object: serde_json::Map<String, Value> = headers
            .iter()
            .cloned()
            .zip(row.into_iter().map(Value::String))
            .collect();
        values.push(Value::Object(object));
    }
    json_documents(Value::Array(values), reference, options)
}
