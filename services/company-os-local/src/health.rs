//! Local model reliability and provider quota windows. Never store prompts,
//! error bodies or credentials. Only IDs, counts, durations and timestamps.
use anyhow::{Context, Result};
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    fs::{self, File},
    path::PathBuf,
};
use tempfile::NamedTempFile;

#[derive(Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Model {
    attempts: u64,
    elapsed: u64,
    last_used: u64,
    recent: Vec<bool>,
    consecutive: u64,
    strikes: usize,
    blocked_until: u64,
    latency: f64,
    error_rate: f64,
}

impl Model {
    fn measure(&mut self) {
        if self.attempts > 0 {
            self.latency = self.elapsed as f64 / self.attempts as f64;
        }
        if !self.recent.is_empty() {
            self.error_rate =
                self.recent.iter().filter(|&&ok| !ok).count() as f64 / self.recent.len() as f64;
        }
    }

    fn record(&mut self, now: u64, ok: bool, duration: u64) {
        self.attempts += 1;
        self.elapsed += duration;
        self.recent.push(ok);
        if self.recent.len() > 20 {
            self.recent.remove(0);
        }
        self.measure();
        if ok {
            self.last_used = now;
            self.consecutive = 0;
            self.strikes = 0;
            self.blocked_until = 0;
        } else {
            self.consecutive += 1;
            if self.strikes > 0
                || self.consecutive >= 3
                || (self.recent.len() >= 5 && self.error_rate >= 0.8)
            {
                let hours = [6, 24, 72][self.strikes.min(2)];
                self.blocked_until = now + hours * 3_600_000;
                self.strikes += 1;
            }
        }
    }
}

#[derive(Default, Serialize, Deserialize)]
struct Health {
    models: BTreeMap<String, Model>,
    limits: BTreeMap<String, u64>,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "camelCase")]
enum Action {
    Open,
    Record { id: String, ok: bool, duration: u64 },
    Limit { provider: String, until: u64 },
}

#[derive(Deserialize)]
struct Request {
    path: Option<PathBuf>,
    now: u64,
    #[serde(default)]
    state: Health,
    #[serde(flatten)]
    action: Action,
}

pub fn run(input: Value) -> Result<Value> {
    let Request {
        path,
        now,
        mut state,
        action,
    } = serde_json::from_value(input)?;
    // Load a fresh copy under the lock for each mutation. A CLI invocation
    // with no path serves an isolated in-memory store owned by the caller.
    let mut _guard = None;
    let mut target = None;
    if let Some(ref path) = path {
        let dir = path.parent().context("Missing health directory")?;
        fs::create_dir_all(dir)?;
        let lock = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(path.with_extension("lock"))?;
        lock.lock_exclusive()?;
        _guard = Some(lock);
        match File::open(path) {
            Ok(file) => {
                state = serde_json::from_reader(file)?;
                if matches!(action, Action::Open) {
                    return Ok(serde_json::to_value(state)?);
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => (),
            Err(err) => return Err(err.into()),
        }
        target = Some((dir, path));
    }
    state.limits.retain(|_, until| *until > now);
    match action {
        Action::Open => state.models.values_mut().for_each(Model::measure),
        Action::Record { id, ok, duration } => state
            .models
            .entry(id)
            .or_default()
            .record(now, ok, duration),
        Action::Limit { provider, until } => {
            let expiry = state.limits.entry(provider).or_default();
            *expiry = (*expiry).max(until);
        }
    }
    if let Some((dir, path)) = target {
        let mut temp = NamedTempFile::new_in(dir)?;
        serde_json::to_writer(&mut temp, &state)?;
        temp.as_file().sync_all()?;
        temp.persist(path)?;
    }
    Ok(serde_json::to_value(state)?)
}
