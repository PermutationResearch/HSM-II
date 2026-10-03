//! Best-effort QuestDB sink over ILP/HTTP (`POST {base}/write`, the transport
//! QuestDB recommends; tables are auto-created with the designated timestamp).
//!
//! It runs off the hot path: events arrive through bounded channels that drop on
//! overflow, and a failed POST drops that batch after logging. Analytics lagging
//! or down never slows scanning.
//!
//! Tables:
//! - `signals`: every radar signal (lane, route, settlement, size, edges, status).
//! - `atomic_ticks`: per atomic-lane tick, load and route-search time, routes found.
//! - `rpc_batches`: per recorded `getMultipleAccounts`: slot, keys, changed accounts, bytes.
//! - `wal_gaps`: events the sequencer dropped under saturation.

use crate::{
    radar::{Radar, Signal},
    wal::{AccountRecord, Event, EventBody},
};
use anyhow::{ensure, Context, Result};
use std::{
    sync::{mpsc::Receiver, Arc},
    time::{Duration, Instant},
};
use tokio::sync::broadcast::error::TryRecvError;

const BATCH_LINES: usize = 1_000;
const BATCH_INTERVAL: Duration = Duration::from_secs(1);
const STRATEGY_INTERVAL: Duration = Duration::from_secs(10);

/// Escapes a measurement name, tag key, tag value or field key.
fn escape_key(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for character in value.chars() {
        if matches!(character, ',' | ' ' | '=' | '\\') {
            out.push('\\');
        }
        if character == '\n' {
            out.push(' ');
        } else {
            out.push(character);
        }
    }
    out
}

fn escape_string_field(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for character in value.chars() {
        if matches!(character, '"' | '\\') {
            out.push('\\');
        }
        out.push(if character == '\n' { ' ' } else { character });
    }
    out.push('"');
    out
}

pub enum Field {
    Int(i64),
    Float(f64),
    Str(String),
}

/// One ILP line: `table,tag=v field=1i,other="x" <timestamp_ns>`.
pub fn line(
    table: &str,
    tags: &[(&str, &str)],
    fields: &[(&str, Field)],
    timestamp_ns: u64,
) -> Option<String> {
    let mut out = escape_key(table);
    for (key, value) in tags {
        if value.is_empty() {
            continue;
        }
        out.push(',');
        out.push_str(&escape_key(key));
        out.push('=');
        out.push_str(&escape_key(value));
    }
    let fields: Vec<String> = fields
        .iter()
        .filter_map(|(key, field)| {
            let value = match field {
                Field::Int(value) => format!("{value}i"),
                Field::Float(value) if value.is_finite() => format!("{value}"),
                Field::Float(_) => return None,
                Field::Str(value) => escape_string_field(value),
            };
            Some(format!("{}={value}", escape_key(key)))
        })
        .collect();
    if fields.is_empty() {
        return None;
    }
    out.push(' ');
    out.push_str(&fields.join(","));
    out.push(' ');
    out.push_str(&timestamp_ns.to_string());
    Some(out)
}

fn float(value: &str) -> Field {
    Field::Float(value.parse().unwrap_or(f64::NAN))
}

pub fn signal_line(signal: &Signal) -> Option<String> {
    let settlement = serde_json::to_value(signal.settlement).ok()?;
    let mut fields = vec![
        ("route_key", Field::Str(signal.route_key.clone())),
        ("base_size", float(&signal.base_size)),
        ("buy_cost", float(&signal.buy_cost_quote)),
        ("sell_proceeds", float(&signal.sell_proceeds_quote)),
        ("gross_edge", float(&signal.gross_edge_quote)),
        ("gross_edge_bps", float(&signal.gross_edge_bps)),
    ];
    if let Some(max_data_age_ms) = signal.max_data_age_ms {
        fields.push((
            "max_data_age_ms",
            Field::Int(i64::try_from(max_data_age_ms).unwrap_or(i64::MAX)),
        ));
    }
    if let Some(net) = &signal.net_edge_quote {
        fields.push(("net_edge", float(net)));
    }
    line(
        "signals",
        &[
            ("lane", &signal.lane),
            ("market", &signal.market),
            ("buy_venue", &signal.buy_venue),
            ("sell_venue", &signal.sell_venue),
            ("settlement", settlement.as_str().unwrap_or_default()),
            ("status", &signal.status),
            ("quote", &signal.quote_symbol),
        ],
        &fields,
        signal.observed_at_unix_ms.saturating_mul(1_000_000),
    )
}

pub fn strategy_line(snapshot: &crate::strategy::StrategySnapshot) -> Option<String> {
    let kind = serde_json::to_value(snapshot.kind).ok()?;
    let mut fields = vec![("status", Field::Str(snapshot.status.clone()))];
    for (key, value) in [
        ("apy_pct", snapshot.apy_pct),
        ("edge_bps", snapshot.edge_bps),
        ("capacity_usd", snapshot.capacity_usd),
    ] {
        if let Some(value) = value {
            fields.push((key, Field::Float(value)));
        }
    }
    line(
        "strategy_yields",
        &[
            ("strategy", &snapshot.id),
            ("kind", kind.as_str().unwrap_or_default()),
        ],
        &fields,
        snapshot.updated_at_unix_ms.saturating_mul(1_000_000),
    )
}

pub fn event_line(event: &Event) -> Option<String> {
    let ts = event.recv_ts_ns;
    let seq = ("global_seq", Field::Int(event.global_seq as i64));
    match &event.body {
        EventBody::TickEnd {
            lane,
            key,
            routes,
            load_us,
            route_us,
            ..
        } => line(
            "atomic_ticks",
            &[("lane", lane), ("pair", key)],
            &[
                seq,
                ("slot", Field::Int(event.source_seq as i64)),
                ("routes", Field::Int(i64::from(*routes))),
                ("load_us", Field::Int(*load_us as i64)),
                ("route_us", Field::Int(*route_us as i64)),
            ],
            ts,
        ),
        EventBody::AccountBatch { keys, accounts } => {
            let (changed, bytes) =
                accounts
                    .iter()
                    .fold((0_i64, 0_i64), |(changed, bytes), record| match record {
                        AccountRecord::Data { data, .. } => {
                            (changed + 1, bytes + data.len() as i64)
                        }
                        _ => (changed, bytes),
                    });
            line(
                "rpc_batches",
                &[("source", &event.source)],
                &[
                    seq,
                    ("slot", Field::Int(event.source_seq as i64)),
                    ("keys", Field::Int(keys.len() as i64)),
                    ("changed", Field::Int(changed)),
                    ("bytes", Field::Int(bytes)),
                ],
                ts,
            )
        }
        EventBody::Gap { dropped } => line(
            "wal_gaps",
            &[],
            &[seq, ("dropped", Field::Int(*dropped as i64))],
            ts,
        ),
        _ => None,
    }
}

/// Runs until the process exits. `base_url` is e.g. `http://127.0.0.1:9000`.
pub async fn run(
    base_url: String,
    radar: Arc<Radar>,
    events: Option<Receiver<Event>>,
    mut extra_lines: Option<tokio::sync::mpsc::Receiver<String>>,
) -> Result<()> {
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .build()?;
    let url = format!("{}/write", base_url.trim_end_matches('/'));
    let mut signals = radar.subscribe();
    let mut batch: Vec<String> = Vec::new();
    let mut last_send = Instant::now();
    let mut last_strategies = Instant::now();
    let (mut sent, mut failed_batches) = (0_u64, 0_u64);
    loop {
        loop {
            match signals.try_recv() {
                Ok(signal) => batch.extend(signal_line(&signal)),
                Err(TryRecvError::Lagged(_)) => {}
                Err(_) => break,
            }
        }
        if let Some(events) = &events {
            while let Ok(event) = events.try_recv() {
                batch.extend(event_line(&event));
            }
        }
        if last_strategies.elapsed() >= STRATEGY_INTERVAL {
            batch.extend(radar.strategies().iter().filter_map(strategy_line));
            last_strategies = Instant::now();
        }
        // Pre-encoded lines from lanes with their own tables (e.g. the market maker).
        if let Some(lines) = extra_lines.as_mut() {
            while let Ok(line) = lines.try_recv() {
                batch.push(line);
            }
        }
        if !batch.is_empty()
            && (batch.len() >= BATCH_LINES || last_send.elapsed() >= BATCH_INTERVAL)
        {
            let lines = batch.len() as u64;
            match post(&http, &url, batch.join("\n")).await {
                Ok(()) => sent += lines,
                Err(error) => {
                    failed_batches += 1;
                    eprintln!("QuestDB write failed ({lines} lines dropped): {error:#}");
                }
            }
            radar.set_health(
                "questdb",
                failed_batches == 0 || sent > 0,
                format!("{sent} lines written, {failed_batches} failed batches"),
            );
            batch.clear();
            last_send = Instant::now();
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn post(http: &reqwest::Client, url: &str, body: String) -> Result<()> {
    let response = http
        .post(url)
        .header("content-type", "text/plain; charset=utf-8")
        .body(body)
        .send()
        .await
        .context("sending ILP batch")?;
    let status = response.status();
    let detail = response.text().await.unwrap_or_default();
    ensure!(status.is_success(), "HTTP {status}: {detail}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_tags_and_string_fields_per_ilp_rules() {
        let encoded = line(
            "sig nals",
            &[("venue", "meteora:a,b=c d"), ("empty", "")],
            &[
                ("note", Field::Str("say \"hi\"\\".to_owned())),
                ("n", Field::Int(3)),
                ("x", Field::Float(1.5)),
            ],
            42,
        )
        .unwrap();
        assert_eq!(
            encoded,
            r#"sig\ nals,venue=meteora:a\,b\=c\ d note="say \"hi\"\\",n=3i,x=1.5 42"#
        );
    }

    #[test]
    fn non_finite_floats_are_omitted_and_empty_rows_are_skipped() {
        assert_eq!(
            line(
                "t",
                &[],
                &[("x", Field::Float(f64::NAN)), ("y", Field::Int(1))],
                1
            )
            .unwrap(),
            "t y=1i 1"
        );
        assert_eq!(
            line("t", &[], &[("x", Field::Float(f64::INFINITY))], 1),
            None
        );
    }

    #[test]
    fn strategy_snapshots_encode_only_known_numbers() {
        let snapshot = crate::strategy::StrategySnapshot {
            id: "atomic:SOL_USDC".to_owned(),
            name: "n".to_owned(),
            kind: crate::strategy::StrategyKind::Arbitrage,
            apy_pct: None,
            edge_bps: Some(1.5),
            capacity_usd: None,
            status: "ok".to_owned(),
            inputs: serde_json::Value::Null,
            risks: Vec::new(),
            updated_at_unix_ms: 2,
        };
        assert_eq!(
            strategy_line(&snapshot).unwrap(),
            r#"strategy_yields,strategy=atomic:SOL_USDC,kind=arbitrage status="ok",edge_bps=1.5 2000000"#
        );
    }

    #[test]
    fn account_batches_report_changed_accounts_and_bytes() {
        let event = Event {
            global_seq: 7,
            recv_ts_ns: 99,
            source: "solana_rpc".to_owned(),
            source_seq: 1234,
            body: EventBody::AccountBatch {
                keys: vec![[0; 32]; 3],
                accounts: vec![
                    AccountRecord::Data {
                        owner: [0; 32],
                        lamports: 1,
                        executable: false,
                        rent_epoch: 0,
                        data: vec![0; 10],
                    },
                    AccountRecord::Unchanged,
                    AccountRecord::Missing,
                ],
            },
        };
        assert_eq!(
            event_line(&event).unwrap(),
            "rpc_batches,source=solana_rpc global_seq=7i,slot=1234i,keys=3i,changed=1i,bytes=10i 99"
        );
    }
}
