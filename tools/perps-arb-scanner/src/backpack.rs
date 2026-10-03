use anyhow::{bail, Context, Result};
use futures_util::SinkExt;
use rust_decimal::Decimal;
use serde_json::Value;
use std::{
    collections::{BTreeMap, VecDeque},
    str::FromStr,
    sync::Arc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::sync::RwLock;
use tokio_tungstenite::{connect_async, tungstenite::Message};

#[derive(Debug, Clone, Copy)]
pub struct Level {
    pub price: Decimal,
    pub base_amount_raw: u64,
}

#[derive(Debug, Clone)]
pub struct Book {
    pub bids: BTreeMap<Decimal, u64>,
    pub asks: BTreeMap<Decimal, u64>,
    pub last_update_id: u64,
    pub last_event_at: Instant,
    pub live_sequence: bool,
}

#[derive(Debug, Clone)]
pub struct DepthUpdate {
    pub first_update_id: u64,
    pub last_update_id: u64,
    pub bids: Vec<Level>,
    pub asks: Vec<Level>,
    pub event_time_us: u64,
}

#[derive(Debug)]
pub enum BookUpdateError {
    StaleTimestamp,
    SequenceGap {
        expected: u64,
        first: u64,
        last: u64,
    },
    ClockBeforeUnixEpoch,
}

impl std::fmt::Display for BookUpdateError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::StaleTimestamp => formatter.write_str("stale Backpack depth event timestamp"),
            Self::SequenceGap {
                expected,
                first,
                last,
            } => write!(
                formatter,
                "Backpack depth sequence gap: expected update {expected}, received {first}..{last}"
            ),
            Self::ClockBeforeUnixEpoch => formatter.write_str("system clock is before Unix epoch"),
        }
    }
}

impl std::error::Error for BookUpdateError {}

#[derive(Clone, Default)]
pub struct BookCell(Arc<RwLock<BookSlot>>);

#[derive(Default)]
struct BookSlot {
    book: Option<Arc<Book>>,
    pending: VecDeque<DepthUpdate>,
}

impl BookCell {
    pub async fn apply_update(&self, update: DepthUpdate, max_event_age: Duration) -> Result<()> {
        let mut slot = self.0.write().await;
        if let Some(book) = slot.book.as_mut() {
            let book = Arc::make_mut(book);
            if let Err(error) = book.apply(update.clone(), max_event_age) {
                let can_replay = matches!(&error, BookUpdateError::SequenceGap { .. });
                slot.book = None;
                slot.pending.clear();
                if can_replay {
                    slot.pending.push_back(update);
                }
                return Err(error.into());
            }
            return Ok(());
        }
        if slot.pending.len() >= 4096 {
            slot.pending.clear();
            anyhow::bail!("Backpack bootstrap event buffer overflowed; waiting for a new snapshot")
        }
        slot.pending.push_back(update);
        Ok(())
    }

    pub async fn install_snapshot(
        &self,
        value: &Value,
        base_decimals: u8,
        max_event_age: Duration,
    ) -> Result<()> {
        let mut slot = self.0.write().await;
        let mut book = Book::from_snapshot(value, base_decimals)?;
        while let Some(update) = slot.pending.pop_front() {
            if let Err(error) = book.apply(update, max_event_age) {
                slot.pending.clear();
                slot.book = None;
                return Err(
                    anyhow::Error::new(error).context("replaying buffered Backpack depth events")
                );
            }
        }
        slot.book = Some(Arc::new(book));
        Ok(())
    }

    pub async fn invalidate(&self) {
        let mut slot = self.0.write().await;
        slot.book = None;
        slot.pending.clear();
    }

    pub async fn book(&self) -> Option<Arc<Book>> {
        self.0.read().await.book.clone()
    }

    pub async fn touch(&self) {
        if let Some(book) = self.0.write().await.book.as_mut() {
            let book = Arc::make_mut(book);
            book.last_event_at = Instant::now();
        }
    }
}

impl Book {
    pub fn from_snapshot(value: &Value, base_decimals: u8) -> Result<Self> {
        let last_update_id = required_u64(value, &["lastUpdateId", "last_update_id"])?;
        let bids = parse_levels(required_field(value, &["bids", "b"])?, base_decimals)?;
        let asks = parse_levels(required_field(value, &["asks", "a"])?, base_decimals)?;
        let mut book = Self {
            bids: BTreeMap::new(),
            asks: BTreeMap::new(),
            last_update_id,
            last_event_at: Instant::now(),
            live_sequence: false,
        };
        apply_levels(&mut book.bids, bids);
        apply_levels(&mut book.asks, asks);
        if book.bids.is_empty() || book.asks.is_empty() {
            bail!("Backpack snapshot has an empty bid or ask side");
        }
        Ok(book)
    }

    /// Returns false for an event already covered by the snapshot or prior update.
    pub fn apply(
        &mut self,
        update: DepthUpdate,
        max_event_age: Duration,
    ) -> std::result::Result<bool, BookUpdateError> {
        let now_us = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| BookUpdateError::ClockBeforeUnixEpoch)?
            .as_micros() as u64;
        if update.event_time_us > now_us.saturating_add(1_000_000)
            || now_us.saturating_sub(update.event_time_us) > max_event_age.as_micros() as u64
        {
            return Err(BookUpdateError::StaleTimestamp);
        }

        if update.last_update_id <= self.last_update_id {
            return Ok(false);
        }
        let expected = self.last_update_id.saturating_add(1);
        if update.first_update_id > expected || update.last_update_id < expected {
            return Err(BookUpdateError::SequenceGap {
                expected,
                first: update.first_update_id,
                last: update.last_update_id,
            });
        }
        apply_levels(&mut self.bids, update.bids);
        apply_levels(&mut self.asks, update.asks);
        self.last_update_id = update.last_update_id;
        self.last_event_at = Instant::now();
        self.live_sequence = true;
        Ok(true)
    }

    pub fn is_fresh(&self, max_age: Duration) -> bool {
        self.live_sequence && self.last_event_at.elapsed() <= max_age
    }
}

pub fn parse_depth_update(message: &Value, base_decimals: u8) -> Result<(String, DepthUpdate)> {
    let stream = message
        .get("stream")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let data = message.get("data").unwrap_or(message);
    let symbol = data
        .get("symbol")
        .or_else(|| data.get("s"))
        .and_then(Value::as_str)
        .map(str::to_owned)
        .or_else(|| stream.strip_prefix("depth.").map(str::to_owned))
        .ok_or_else(|| anyhow::anyhow!("depth event has no market symbol"))?;
    let first_update_id = required_u64(data, &["U", "firstUpdateId", "first_update_id"])?;
    let last_update_id = required_u64(data, &["u", "lastUpdateId", "last_update_id"])?;
    let event_time_us =
        normalize_event_time_us(required_u64(data, &["E", "eventTime", "event_time"])?)?;
    let bids = data
        .get("bids")
        .or_else(|| data.get("b"))
        .map(|value| parse_levels(value, base_decimals))
        .transpose()?
        .unwrap_or_default();
    let asks = data
        .get("asks")
        .or_else(|| data.get("a"))
        .map(|value| parse_levels(value, base_decimals))
        .transpose()?
        .unwrap_or_default();
    Ok((
        symbol,
        DepthUpdate {
            first_update_id,
            last_update_id,
            bids,
            asks,
            event_time_us,
        },
    ))
}

pub async fn fetch_snapshot(
    client: &reqwest::Client,
    rest_url: &str,
    symbol: &str,
    depth_limit: u16,
) -> Result<Value> {
    let url = format!("{}/api/v1/depth", rest_url.trim_end_matches('/'));
    let request = client.get(url).query(&[("symbol", symbol)]);
    let request = if depth_limit == 5000 {
        request
    } else {
        request.query(&[("limit", depth_limit.to_string())])
    };
    let response = request
        .send()
        .await
        .with_context(|| format!("fetching Backpack depth for {symbol}"))?
        .error_for_status()
        .with_context(|| format!("Backpack depth returned an error for {symbol}"))?;
    response
        .json()
        .await
        .context("decoding Backpack depth snapshot")
}

pub async fn subscribe_depth(
    ws_url: &str,
    symbols: &[String],
) -> Result<
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>,
> {
    let (mut socket, _) = connect_async(ws_url)
        .await
        .with_context(|| format!("connecting to Backpack WebSocket {ws_url}"))?;
    let params: Vec<String> = symbols
        .iter()
        .map(|symbol| format!("depth.{symbol}"))
        .collect();
    socket
        .send(Message::Text(
            serde_json::json!({"method":"SUBSCRIBE", "params":params}).to_string(),
        ))
        .await
        .context("subscribing to Backpack depth streams")?;
    Ok(socket)
}

pub fn parse_ws_text(text: &str) -> Result<Option<Value>> {
    let value: Value = serde_json::from_str(text).context("decoding Backpack WebSocket message")?;
    if value.get("stream").is_none() && value.get("data").is_none() {
        return Ok(None); // Subscription acknowledgement or server status message.
    }
    Ok(Some(value))
}

fn required_field<'a>(value: &'a Value, names: &[&str]) -> Result<&'a Value> {
    names
        .iter()
        .find_map(|name| value.get(name))
        .ok_or_else(|| {
            anyhow::anyhow!(
                "missing expected depth field; looked for {}",
                names.join(" or ")
            )
        })
}

fn required_u64(value: &Value, names: &[&str]) -> Result<u64> {
    let field = required_field(value, names)?;
    if let Some(number) = field.as_u64() {
        return Ok(number);
    }
    field
        .as_str()
        .and_then(|value| value.parse().ok())
        .ok_or_else(|| anyhow::anyhow!("depth field {} is not an unsigned integer", names[0]))
}

/// Backpack depth events use millisecond timestamps, while other supported
/// payload spellings can already be in microseconds (or nanoseconds).
fn normalize_event_time_us(timestamp: u64) -> Result<u64> {
    match timestamp {
        // Nanoseconds since the Unix epoch.
        value if value >= 100_000_000_000_000_000 => Ok(value / 1_000),
        // Microseconds since the Unix epoch.
        value if value >= 100_000_000_000_000 => Ok(value),
        // Milliseconds since the Unix epoch.
        value if value >= 100_000_000_000 => value
            .checked_mul(1_000)
            .context("depth event timestamp overflows microseconds"),
        // Seconds since the Unix epoch.
        value => value
            .checked_mul(1_000_000)
            .context("depth event timestamp overflows microseconds"),
    }
}

fn parse_levels(value: &Value, base_decimals: u8) -> Result<Vec<Level>> {
    let rows = value
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("depth side is not an array"))?;
    let mut levels = Vec::with_capacity(rows.len());
    for row in rows {
        let (price, amount) = if let Some(fields) = row.as_array() {
            if fields.len() < 2 {
                bail!("depth level needs price and size");
            }
            (decimal_value(&fields[0])?, decimal_value(&fields[1])?)
        } else if row.is_object() {
            (
                decimal_value(required_field(row, &["price", "p"])?)?,
                decimal_value(required_field(row, &["quantity", "size", "q"])?)?,
            )
        } else {
            bail!("unsupported Backpack depth level format");
        };
        if price <= Decimal::ZERO || amount < Decimal::ZERO {
            bail!("depth level has a non-positive price or negative size");
        }
        let Some(base_amount_raw) = crate::config::to_raw_amount(amount, base_decimals) else {
            bail!("Backpack size exceeds configured base-token precision");
        };
        levels.push(Level {
            price,
            base_amount_raw,
        });
    }
    Ok(levels)
}

fn decimal_value(value: &Value) -> Result<Decimal> {
    match value {
        Value::String(text) => Decimal::from_str(text).context("parsing decimal depth value"),
        Value::Number(number) => {
            Decimal::from_str(&number.to_string()).context("parsing decimal depth value")
        }
        _ => bail!("depth price and size must be decimal strings or numbers"),
    }
}

fn apply_levels(side: &mut BTreeMap<Decimal, u64>, levels: Vec<Level>) {
    for level in levels {
        if level.base_amount_raw == 0 {
            side.remove(&level.price);
        } else {
            side.insert(level.price, level.base_amount_raw);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{normalize_event_time_us, parse_depth_update};
    use serde_json::json;

    #[test]
    fn backpack_millisecond_event_time_is_normalized_to_microseconds() {
        let event_time_ms = 1_800_000_000_123_u64;
        let message = json!({
            "stream": "depth.SOL_USDC",
            "data": {
                "E": event_time_ms,
                "U": 10,
                "u": 11,
                "b": [["150", "1"]],
                "a": [["151", "1"]]
            }
        });

        let (_, update) = parse_depth_update(&message, 9).unwrap();

        assert_eq!(update.event_time_us, event_time_ms * 1_000);
    }

    #[test]
    fn event_time_normalization_preserves_microseconds_and_converts_nanoseconds() {
        let event_time_us = 1_800_000_000_123_456_u64;

        assert_eq!(
            normalize_event_time_us(event_time_us).unwrap(),
            event_time_us
        );
        assert_eq!(
            normalize_event_time_us(event_time_us * 1_000).unwrap(),
            event_time_us
        );
    }
}
