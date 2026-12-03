//! Deterministic point-in-time belief interpretation without any execution runtime.

use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

use crate::model::{
    commercial_qualifies, digest_value, parse_time, utc_text, Event, HistoryItem, Record, Scope,
    DIMENSIONS, VERSION,
};
use crate::Result;

pub(crate) fn project(records: Vec<Record>, scope: &Scope, as_of: &str) -> Result<Value> {
    let cutoff = parse_time(as_of)?;
    // Resolve lineage only after both business and knowledge time are eligible.
    let mut eligible = Vec::with_capacity(records.len());
    for record in records {
        if parse_time(&record.recorded_at)? <= cutoff
            && parse_time(record.event.occurred_at())? <= cutoff
        {
            eligible.push(record);
        }
    }
    // Stable sorting preserves the append order supplied by the log when
    // coarse source times and one batch's recording timestamps coincide.
    eligible.sort_by(|left, right| {
        (left.event.occurred_at(), &left.recorded_at)
            .cmp(&(right.event.occurred_at(), &right.recorded_at))
    });
    let superseded: BTreeSet<_> = eligible
        .iter()
        .filter_map(|record| record.event.supersedes_id())
        .collect();
    let history: Vec<_> = eligible
        .iter()
        .filter(|record| matches!(record.event, Event::History(_)))
        .collect();
    let commercial: Vec<_> = eligible
        .iter()
        .filter(|record| matches!(record.event, Event::Commercial(_)))
        .collect();
    let mut groups: BTreeMap<(&str, &str), Vec<&Record>> = BTreeMap::new();
    for record in &history {
        if !superseded.contains(record.id.as_str()) {
            if let Event::History(item) = &record.event {
                groups
                    .entry((&item.dimension, &item.claim))
                    .or_default()
                    .push(record);
            }
        }
    }
    let mut beliefs = Vec::with_capacity(DIMENSIONS.len());
    for dimension in DIMENSIONS {
        let claims: Vec<_> = groups
            .iter()
            .filter(|((candidate, _), _)| *candidate == dimension)
            .map(|((_, claim), records)| claim_state(claim, records))
            .collect();
        beliefs.push(json!({
            "dimension": dimension,
            "state": dimension_state(&claims),
            "missing_evidence": claims.is_empty(),
            "claims": claims,
        }));
    }
    let mut qualifying = Vec::new();
    let mut excluded = Vec::new();
    let mut supporting = Vec::new();
    let mut opposing = Vec::new();
    let mut status = "unknown";
    for record in &commercial {
        if superseded.contains(record.id.as_str()) {
            continue;
        }
        let Event::Commercial(item) = &record.event else {
            continue;
        };
        if !commercial_qualifies(item) {
            excluded.push(&record.id);
            continue;
        }
        qualifying.push(&record.id);
        if item.kind == "explicit_rejection" {
            opposing.push(&record.id);
            status = "rejected";
        } else {
            supporting.push(&record.id);
            status = "confirmed";
        }
    }
    if !qualifying.is_empty() {
        let state = if !supporting.is_empty() && !opposing.is_empty() {
            "Contradicted"
        } else if !supporting.is_empty() {
            "Known"
        } else {
            "Assumed"
        };
        if let Some(dimension) = beliefs.last_mut() {
            // This vector is constructed above and always contains all five
            // dimensions; no caller-supplied object is being coerced here.
            if let Some(claims) = dimension["claims"].as_array_mut() {
                claims.push(json!({
                    "claim": "Customer has made a commercial commitment for this workflow (no inferred price or market-wide demand)",
                    "state": state,
                    "supporting_receipt_ids": supporting,
                    "opposing_receipt_ids": opposing,
                    "reason": "Explicit commercial receipt imports only; latest commercial status is reported separately.",
                }));
                let state = dimension_state(claims);
                dimension["state"] = json!(state);
                dimension["missing_evidence"] = json!(false);
            }
        }
    }
    let classifications: BTreeMap<_, _> = history
        .iter()
        .filter_map(|record| match &record.event {
            Event::History(item) => Some((&record.id, classify(item))),
            Event::Commercial(_) => None,
        })
        .collect();
    let as_of = utc_text(cutoff);
    let authority = if history
        .iter()
        .any(|r| matches!(&r.event,Event::History(item) if item.source_id.starts_with("auto:")))
    {
        "History includes automatically extracted statements grounded in retained source quotes. Extraction is not independent verification. Known applies only to this customer/workflow; commercial authority requires separately qualified receipts."
    } else {
        "History and commercial imports are operator-attested, not independent source verification. Known applies only to this customer/workflow, not market-wide demand."
    };
    let input_digest = digest_value(json!({
        "version": VERSION,
        "scope": scope,
        "as_of": as_of,
        "records": eligible,
    }))?;
    let mut result = serde_json::to_value(scope)?;
    result["audit"] = json!({
        "version": VERSION,
        "as_of": as_of,
        "input_digest": input_digest,
        "evidence_authority": authority,
        "beliefs": beliefs,
        "receipts": history,
        "commercial_receipts": commercial,
        "classifications": classifications,
        "superseded_receipt_ids": superseded,
        "willingness_to_pay": {
            "status": status,
            "latest_qualifying_event_id": qualifying.last(),
            "qualifying_event_ids": qualifying,
            "excluded_event_ids": excluded,
        },
    });
    Ok(result)
}

fn classify(item: &HistoryItem) -> &'static str {
    match item.signal.as_str() {
        "compliment" => "compliment",
        "explicit_rejection" | "renewal_lapsed" => "counter_evidence",
        "dated_next_step" | "second_call_booked" | "budget_owner_introduced" => "commitment",
        _ => "statement",
    }
}

fn claim_state(claim: &str, records: &[&Record]) -> Value {
    let mut supporting = Vec::new();
    let mut opposing = Vec::new();
    let mut direct = false;
    for record in records {
        if let Event::History(item) = &record.event {
            if item.stance == "supports" {
                supporting.push(&record.id);
                direct |= matches!(
                    item.signal.as_str(),
                    "problem_observed"
                        | "dated_next_step"
                        | "budget_owner_introduced"
                        | "alternative_in_use"
                );
            } else if item.signal != "compliment" {
                opposing.push(&record.id);
            }
        }
    }
    let (state, reason) = if !supporting.is_empty() && !opposing.is_empty() {
        (
            "Contradicted",
            "Supporting and opposing receipts coexist; inspect both sides.",
        )
    } else if direct && opposing.is_empty() {
        (
            "Known",
            "A structured, operator-attested observation directly supports this hypothesis.",
        )
    } else {
        (
            "Assumed",
            "Statements, compliments and engagement alone do not establish this hypothesis.",
        )
    };
    json!({
        "claim": claim,
        "state": state,
        "supporting_receipt_ids": supporting,
        "opposing_receipt_ids": opposing,
        "reason": reason,
    })
}

fn dimension_state(claims: &[Value]) -> &'static str {
    if claims.iter().any(|claim| claim["state"] == "Contradicted") {
        "Contradicted"
    } else if !claims.is_empty() && claims.iter().all(|claim| claim["state"] == "Known") {
        "Known"
    } else {
        "Assumed"
    }
}
