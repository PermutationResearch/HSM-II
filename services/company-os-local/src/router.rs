//! Rank only explicitly selected members. The host owns provider sessions,
//! transport and the health journal. No prompt or credentials are needed here.
use std::collections::HashSet;

use anyhow::Result;
use serde::Deserialize;
use serde_json::Value;

use crate::pool_score::{Metrics, Role};

#[derive(Deserialize)]
struct Request {
    choices: Vec<Choice>,
    selection: Selection,
    now: u64,
}

#[derive(Deserialize)]
struct Selection {
    role: Role,
    members: HashSet<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Choice {
    id: String,
    setup: Option<String>,
    #[serde(flatten)]
    metrics: Metrics,
    latency: Option<f64>,
    error_rate: Option<f64>,
    blocked_until: Option<u64>,
    rate_limited_until: Option<u64>,
}

impl Choice {
    fn available(&self, now: u64) -> bool {
        self.setup.as_deref().unwrap_or_default().is_empty()
            && !matches!(self.id.as_str(), "auto" | "codex/default")
            && !self.id.starts_with("connected/")
            && !self.id.starts_with("pool/")
            && self.blocked_until.unwrap_or_default() <= now
            && self.rate_limited_until.unwrap_or_default() <= now
    }

    fn score(&self, role: Role) -> f64 {
        let health = self.error_rate.unwrap_or_default() * 25.0
            + (self.latency.unwrap_or_default() / 1500.0).min(5.0);
        self.metrics.score(role) - health
    }
}

pub fn rank(input: Value) -> Result<Value> {
    let Request {
        choices,
        selection,
        now,
    } = serde_json::from_value(input)?;
    let mut candidates = choices
        .into_iter()
        .filter(|c| selection.members.contains(&c.id) && c.available(now))
        .map(|c| (c.score(selection.role), c.id))
        .collect::<Vec<_>>();
    // JS compares strings by UTF-16 code unit. Never use the operator's
    // language preferences to decide which provider receives a request.
    candidates.sort_by(|(a, x), (b, y)| {
        b.total_cmp(a)
            .then_with(|| x.encode_utf16().cmp(y.encode_utf16()))
    });
    Ok(Value::Array(
        candidates
            .into_iter()
            .map(|(_, id)| Value::String(id))
            .collect(),
    ))
}
