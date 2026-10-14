//! Optional historical activity, exported through solos-data's registered reader.
//! No quotes, reconstructed books, funding rates or execution eligibility.
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    io::Read,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Deserialize)]
struct Snapshot {
    schema_version: u32,
    exported_at_unix_ms: u64,
    catalog_at: Value,
    decoder_version: Value,
    acceptance: Value,
    rows: Vec<Row>,
}

#[derive(Deserialize, serde::Serialize)]
struct Row {
    kind: Kind,
    label: String,
    count: String,
    first_slot: Option<u64>,
    last_slot: Option<u64>,
    first_block_time: Option<u64>,
    last_block_time: Option<u64>,
}

#[derive(Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
enum Kind {
    Fills,
    FundingPayments,
    DecodeStatus,
    DecodeErrors,
}

pub fn read(path: Option<&Path>, now_ms: u64) -> Value {
    let Some(path) = path else {
        return json!({"status": "not_configured", "mode": "historical", "rows": []});
    };
    match load(path, now_ms) {
        Ok(value) => value,
        // Do not expose local paths or file contents to clients.
        Err(_) => json!({"status": "unavailable", "mode": "historical", "rows": [],
            "message": "Phoenix history snapshot is missing or invalid"}),
    }
}

fn load(path: &Path, now_ms: u64) -> anyhow::Result<Value> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)?
        .take(1_048_577)
        .read_to_end(&mut bytes)?;
    anyhow::ensure!(bytes.len() <= 1_048_576, "snapshot too large");
    let snapshot: Snapshot = serde_json::from_slice(&bytes)?;
    anyhow::ensure!(
        snapshot.schema_version == 1 && snapshot.rows.len() <= 1000,
        "unsupported snapshot"
    );
    anyhow::ensure!(
        snapshot.exported_at_unix_ms <= now_ms,
        "future export timestamp"
    );
    for row in &snapshot.rows {
        anyhow::ensure!(
            row.label.len() <= 256
                && !row.count.is_empty()
                && row.count.bytes().all(|b| b.is_ascii_digit()),
            "invalid metric"
        );
        anyhow::ensure!(
            row.first_slot
                .zip(row.last_slot)
                .is_none_or(|(a, b)| a <= b)
                && row
                    .first_block_time
                    .zip(row.last_block_time)
                    .is_none_or(|(a, b)| a <= b),
            "reversed coverage"
        );
    }
    let age = now_ms - snapshot.exported_at_unix_ms;
    Ok(json!({
        "status": if age > 900_000 { "stale" } else { "available" },
        "mode": "historical", "source": "solos-data / Phoenix perpetuals",
        "exported_at_unix_ms": snapshot.exported_at_unix_ms, "export_age_ms": age,
        "catalog_at": snapshot.catalog_at, "decoder_version": snapshot.decoder_version,
        "acceptance": snapshot.acceptance, "rows": snapshot.rows,
        "limitations": ["Counts cover collected history only; backfill and independent validation may be incomplete",
            "Funding settlements are payments, not market funding rates",
            "No reconstructed order book, executable spread, USD volume or carry APY",
            "Export age is not source freshness; inspect catalog_at and per-row source coverage"]
    }))
}

pub fn current() -> Value {
    let path = std::env::var_os("ARB_RADAR_PHOENIX_HISTORY");
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64;
    read(path.as_deref().map(Path::new), now)
}

pub async fn endpoint() -> axum::Json<Value> {
    axum::Json(current())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_reports_coverage_and_rejects_invalid_snapshots() {
        let path =
            std::env::temp_dir().join(format!("phoenix-history-{}.json", std::process::id()));
        let mut snapshot = json!({"schema_version":1,"exported_at_unix_ms":1000,
            "catalog_at":"2026-10-01", "decoder_version":"test", "acceptance":"pending",
            "rows":[{"kind":"fills","label":"SOL","count":"9007199254740993",
                "first_slot":1,"last_slot":2,"first_block_time":null,"last_block_time":null}]});
        std::fs::write(&path, snapshot.to_string()).unwrap();
        let result = read(Some(&path), 2000);
        assert_eq!(result["status"], "available");
        assert_eq!(
            result["rows"][0]["count"], "9007199254740993",
            "counts retain integer precision"
        );
        assert_eq!(
            result["rows"][0]["last_block_time"],
            Value::Null,
            "missing source time stays unknown"
        );
        assert_eq!(read(Some(&path), 902000)["status"], "stale");
        assert_eq!(read(Some(&path), 999)["status"], "unavailable");
        snapshot["rows"][0]["count"] = json!("-1");
        std::fs::write(&path, snapshot.to_string()).unwrap();
        assert_eq!(read(Some(&path), 2000)["status"], "unavailable");
        std::fs::write(&path, "{").unwrap();
        assert_eq!(read(Some(&path), 2000)["status"], "unavailable");
        std::fs::remove_file(&path).unwrap();
        assert_eq!(read(Some(&path), 2000)["status"], "unavailable");
        assert_eq!(read(None, 2000)["status"], "not_configured");
    }
}
