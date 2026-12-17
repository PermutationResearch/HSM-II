//! Indexed, append-only SQLite storage, compatible with the v2 evidence format.

use crate::model::{canonical, digest, now, parse_time, utc_text};
use crate::{CommercialItem, Error, Event, HistoryItem, Record, Result, Scope, VERSION};
use chrono::{DateTime, Utc};
use rusqlite::{params, Connection, OptionalExtension, Row, Transaction, TransactionBehavior};
use std::path::Path;

const COLUMNS: &str = "id,version,scope_key,scope_json,kind,source_key,item_json,content_digest,occurred_us,recorded_us,recorded_at,supersedes_id";

/// A synchronous evidence log. Own a connection per embedding thread.
///
/// Opening the log performs only SQLite filesystem work; it starts no threads,
/// processes, network clients, or async runtime. Drop closes the connection.
#[derive(Debug)]
pub struct Ledger {
    pub(crate) connection: Connection,
}

impl Ledger {
    /// Open or create a durable log at the caller's chosen path.
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)?;
        }
        Self::initialize(Connection::open(path)?)
    }

    /// Create a temporary, nondurable log for embedding tests or previews.
    pub fn in_memory() -> Result<Self> {
        Self::initialize(Connection::open_in_memory()?)
    }

    fn initialize(connection: Connection) -> Result<Self> {
        connection.execute_batch(
            "PRAGMA foreign_keys=ON; PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL;",
        )?;
        connection.execute_batch(include_str!("schema.sql"))?;
        #[cfg(feature = "ingest")]
        connection.execute_batch(include_str!("ingest/schema.sql"))?;
        Ok(Self { connection })
    }

    /// Atomically append operator-attested history; identical sources replay.
    pub fn import_history(&mut self, scope: &Scope, items: &[HistoryItem]) -> Result<Vec<Record>> {
        self.import(scope, items.iter().cloned().map(Event::History).collect())
    }

    /// Atomically append explicitly trusted commercial receipts.
    ///
    /// Hosts must authorize this separately from untrusted history ingestion.
    pub fn import_commercial(
        &mut self,
        scope: &Scope,
        items: &[CommercialItem],
    ) -> Result<Vec<Record>> {
        self.import(
            scope,
            items.iter().cloned().map(Event::Commercial).collect(),
        )
    }

    fn import(&mut self, scope: &Scope, events: Vec<Event>) -> Result<Vec<Record>> {
        scope.validate()?;
        if events.is_empty() {
            return Err(Error::invalid("items must be a nonempty array"));
        }
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        // Acquire the writer slot before stamping knowledge time.
        let recorded = now();
        let receipts = append_events(&tx, scope, events, recorded)?;
        tx.commit()?;
        Ok(receipts)
    }

    /// Derive receipt-backed beliefs at an explicit occurrence/knowledge cutoff.
    pub fn read(&mut self, scope: &Scope, as_of: &str) -> Result<serde_json::Value> {
        scope.validate()?;
        let cutoff = parse_time(as_of)?;
        let clock = now();
        if cutoff > clock {
            return Err(Error::invalid("as_of cannot be in the future"));
        }
        let tx = self.connection.transaction()?;
        let records = {
            let sql = format!("SELECT {COLUMNS} FROM evidence WHERE scope_key=?1 AND recorded_us<=?2 AND occurred_us<=?2 ORDER BY sequence");
            let mut statement = tx.prepare_cached(&sql)?;
            let rows = statement.query_map(
                params![digest(scope)?, cutoff.timestamp_micros()],
                Stored::load,
            )?;
            rows.map(|row| row?.decode(clock))
                .collect::<Result<Vec<_>>>()?
        };
        let result = crate::projection::project(records, scope, as_of)?;
        tx.commit()?;
        Ok(result)
    }

    /// Export a consistent snapshot, preserving append order and receipt IDs.
    pub fn export_records(&self) -> Result<Vec<Record>> {
        let mut records = Vec::new();
        self.visit_records(|record| {
            records.push(record.clone());
            Ok(())
        })?;
        Ok(records)
    }

    /// Visit a consistent snapshot without buffering the entire log.
    pub fn visit_records(&self, mut visit: impl FnMut(&Record) -> Result<()>) -> Result<()> {
        let mut statement = self
            .connection
            .prepare_cached(&format!("SELECT {COLUMNS} FROM evidence ORDER BY sequence"))?;
        for row in statement.query_map([], Stored::load)? {
            visit(&row?.decode(now())?)?;
        }
        Ok(())
    }

    /// Restore an explicit archive atomically without changing knowledge time.
    pub fn restore_records(&mut self, records: &[Record]) -> Result<usize> {
        let clock = now();
        for record in records {
            record.validate(clock)?;
        }
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut count = 0;
        for record in records {
            match find(&tx, "id", &record.id, clock)? {
                Some(prior) if &prior != record => {
                    return Err(Error::conflict(
                        "archive receipt ID conflicts with existing history",
                    ));
                }
                Some(_) => {}
                None => {
                    insert(&tx, record, clock)?;
                    count += 1;
                }
            }
        }
        tx.commit()?;
        Ok(count)
    }
}

pub(crate) fn append_events(
    tx: &Transaction<'_>,
    scope: &Scope,
    mut events: Vec<Event>,
    recorded: DateTime<Utc>,
) -> Result<Vec<Record>> {
    scope.validate()?;
    for event in &mut events {
        event.normalize(recorded)?;
    }
    let mut receipts = Vec::with_capacity(events.len());
    for event in events {
        let key = event.source_key(scope)?;
        let record=match find(tx,"source_key",&key,recorded)? {
            Some(prior) if prior.event!=event => return Err(Error::conflict("source already imported with different content; append a new source_id with supersedes_id")),
            Some(prior)=>prior,
            None=>{
                let mut record=Record{id:format!("ev_{}",&key[7..]),version:VERSION.into(),scope:scope.clone(),event,recorded_at:utc_text(recorded),content_digest:String::new()};
                record.refresh_digest()?; insert(tx,&record,recorded)?; record
            }
        };
        receipts.push(record);
    }
    Ok(receipts)
}

pub(crate) fn find(
    tx: &Transaction<'_>,
    field: &str,
    value: &str,
    clock: DateTime<Utc>,
) -> Result<Option<Record>> {
    // `field` is a private constant chosen by this module, never caller SQL.
    let sql = format!("SELECT {COLUMNS} FROM evidence WHERE {field}=?1");
    let row = tx
        .prepare_cached(&sql)?
        .query_row([value], Stored::load)
        .optional()?;
    row.map(|r| r.decode(clock)).transpose()
}

pub(crate) fn insert(tx: &Transaction<'_>, record: &Record, clock: DateTime<Utc>) -> Result<()> {
    if let Some(id) = record.event.supersedes_id() {
        let prior = find(tx, "id", id, clock)?
            .ok_or_else(|| Error::conflict("correction must target an existing receipt"))?;
        if prior.scope != record.scope || prior.event.kind() != record.event.kind() {
            return Err(Error::conflict(
                "correction must preserve scope and event kind",
            ));
        }
        if let (Event::History(old), Event::History(new)) = (&prior.event, &record.event) {
            if old.dimension != new.dimension || old.claim != new.claim {
                return Err(Error::conflict(
                    "correction must preserve dimension and exact hypothesis",
                ));
            }
        }
        if parse_time(&prior.recorded_at)? > parse_time(&record.recorded_at)? {
            return Err(Error::conflict(
                "correction cannot be recorded before its target",
            ));
        }
    }
    let value = serde_json::to_value(&record.event)?;
    tx.prepare_cached("INSERT INTO evidence(id,version,scope_key,scope_json,kind,source_key,item_json,content_digest,occurred_us,recorded_us,recorded_at,supersedes_id) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)")?
        .execute(params![record.id,record.version,digest(&record.scope)?,canonical(&record.scope)?,record.event.kind(),record.event.source_key(&record.scope)?,canonical(&value["item"])?,record.content_digest,parse_time(record.event.occurred_at())?.timestamp_micros(),parse_time(&record.recorded_at)?.timestamp_micros(),record.recorded_at,record.event.supersedes_id()])?;
    Ok(())
}

struct Stored {
    id: String,
    version: String,
    scope_key: String,
    scope_json: String,
    kind: String,
    source_key: String,
    item_json: String,
    content_digest: String,
    occurred_us: i64,
    recorded_us: i64,
    recorded_at: String,
    supersedes_id: Option<String>,
}
impl Stored {
    fn load(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            id: row.get(0)?,
            version: row.get(1)?,
            scope_key: row.get(2)?,
            scope_json: row.get(3)?,
            kind: row.get(4)?,
            source_key: row.get(5)?,
            item_json: row.get(6)?,
            content_digest: row.get(7)?,
            occurred_us: row.get(8)?,
            recorded_us: row.get(9)?,
            recorded_at: row.get(10)?,
            supersedes_id: row.get(11)?,
        })
    }
    fn decode(self, clock: DateTime<Utc>) -> Result<Record> {
        let item: serde_json::Value = serde_json::from_str(&self.item_json)?;
        let record = Record {
            id: self.id,
            version: self.version,
            scope: serde_json::from_str(&self.scope_json)?,
            event: serde_json::from_value(serde_json::json!({"kind":self.kind,"item":item}))?,
            recorded_at: self.recorded_at,
            content_digest: self.content_digest,
        };
        record.validate(clock)?;
        if self.scope_key != digest(&record.scope)?
            || self.source_key != record.event.source_key(&record.scope)?
            || self.occurred_us != parse_time(record.event.occurred_at())?.timestamp_micros()
            || self.recorded_us != parse_time(&record.recorded_at)?.timestamp_micros()
            || self.supersedes_id.as_deref() != record.event.supersedes_id()
        {
            return Err(Error::conflict(
                "stored receipt index does not match its content",
            ));
        }
        Ok(record)
    }
}
