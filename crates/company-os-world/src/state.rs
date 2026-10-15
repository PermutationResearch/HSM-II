//! World state: the data the application keeps between calls.
//!
//! A call sees a snapshot of the company's state plus its own buffered writes.
//! Writes leave the kernel as a [`StateWrite`] list; the host commits them in
//! the same transaction that records the call, or drops them.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{ErrorKind, WorldError};

/// Longest state key, in bytes.
pub const MAX_KEY_BYTES: usize = 200;
/// Largest single state value, as serialised JSON.
pub const MAX_VALUE_BYTES: usize = 256 * 1024;
/// Most keys a company's world state may hold.
pub const MAX_KEYS: usize = 10_000;

/// One buffered write. `value: None` deletes the key.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StateWrite {
    pub key: String,
    pub value: Option<serde_json::Value>,
}

/// A snapshot plus an overlay of uncommitted writes.
#[derive(Clone, Debug, Default)]
pub struct StateTxn {
    base: BTreeMap<String, serde_json::Value>,
    writes: BTreeMap<String, Option<serde_json::Value>>,
}

/// Checks a state key: 1-200 bytes of letters, digits and `-_.:/`.
pub fn validate_key(key: &str) -> Result<(), WorldError> {
    if key.is_empty() || key.len() > MAX_KEY_BYTES {
        return Err(WorldError::new(
            ErrorKind::Limit,
            format!("state keys must be 1-{MAX_KEY_BYTES} bytes"),
        ));
    }
    if !key
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':' | '/'))
    {
        return Err(WorldError::new(
            ErrorKind::Limit,
            format!("state key '{key}' may only use letters, digits and - _ . : /"),
        ));
    }
    Ok(())
}

impl StateTxn {
    pub fn new(base: BTreeMap<String, serde_json::Value>) -> Self {
        StateTxn {
            base,
            writes: BTreeMap::new(),
        }
    }

    pub fn get(&self, key: &str) -> Option<&serde_json::Value> {
        match self.writes.get(key) {
            Some(written) => written.as_ref(),
            None => self.base.get(key),
        }
    }

    pub fn put(&mut self, key: &str, value: serde_json::Value) -> Result<(), WorldError> {
        validate_key(key)?;
        let size = serde_json::to_vec(&value)
            .map(|v| v.len())
            .unwrap_or(usize::MAX);
        if size > MAX_VALUE_BYTES {
            return Err(WorldError::new(
                ErrorKind::Limit,
                format!("state value for '{key}' is {size} bytes; the limit is {MAX_VALUE_BYTES}"),
            ));
        }
        if self.get(key).is_none() && self.len() >= MAX_KEYS {
            return Err(WorldError::new(
                ErrorKind::Limit,
                format!("world state is full ({MAX_KEYS} keys)"),
            ));
        }
        self.writes.insert(key.to_string(), Some(value));
        Ok(())
    }

    pub fn delete(&mut self, key: &str) -> Result<(), WorldError> {
        validate_key(key)?;
        self.writes.insert(key.to_string(), None);
        Ok(())
    }

    /// Keys starting with `prefix`, sorted.
    pub fn keys(&self, prefix: &str) -> Vec<String> {
        let mut keys: Vec<String> = self
            .base
            .keys()
            .filter(|k| k.starts_with(prefix) && !matches!(self.writes.get(*k), Some(None)))
            .cloned()
            .collect();
        for (k, v) in &self.writes {
            if v.is_some() && k.starts_with(prefix) && !self.base.contains_key(k) {
                keys.push(k.clone());
            }
        }
        keys.sort();
        keys
    }

    pub fn len(&self) -> usize {
        self.keys("").len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The writes that differ from the snapshot, in key order.
    pub fn writes(&self) -> Vec<StateWrite> {
        self.writes
            .iter()
            .filter(|(k, v)| self.base.get(*k) != v.as_ref())
            .map(|(k, v)| StateWrite {
                key: k.clone(),
                value: v.clone(),
            })
            .collect()
    }
}
