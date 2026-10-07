//! Minimal scheduler primitives with lease-like de-dup guard.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::task::JoinHandle;

#[derive(Clone, Default)]
pub struct Scheduler {
    // Maps job_id -> the generation of the loop currently holding it. A plain
    // presence set is not enough: if `cancel(id)` races with an immediate
    // `spawn_interval(id, ...)`, the new call could re-insert `id` before the
    // old loop's next tick re-checks it, leaving two loops running under the
    // same id. A per-spawn generation number lets each loop recognize when it
    // has been superseded, even if the id was re-claimed in the meantime.
    locks: Arc<Mutex<HashMap<String, u64>>>,
    next_generation: Arc<AtomicU64>,
}

impl Scheduler {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn spawn_interval<F>(
        &self,
        job_id: &str,
        period: Duration,
        mut task: F,
    ) -> Option<JoinHandle<()>>
    where
        F: FnMut() + Send + 'static,
    {
        let generation = {
            let mut locks = self.locks.lock().expect("scheduler lock poisoned");
            if locks.contains_key(job_id) {
                return None;
            }
            let generation = self.next_generation.fetch_add(1, Ordering::SeqCst) + 1;
            locks.insert(job_id.to_string(), generation);
            generation
        };
        let id = job_id.to_string();
        let locks = Arc::clone(&self.locks);
        Some(tokio::spawn(async move {
            let mut ticker = tokio::time::interval(period);
            loop {
                ticker.tick().await;
                let still_current = matches!(
                    locks.lock().expect("scheduler lock poisoned").get(&id),
                    Some(current) if *current == generation
                );
                if !still_current {
                    break;
                }
                task();
                let still_current = matches!(
                    locks.lock().expect("scheduler lock poisoned").get(&id),
                    Some(current) if *current == generation
                );
                if !still_current {
                    break;
                }
            }
        }))
    }

    pub fn cancel(&self, job_id: &str) {
        self.locks
            .lock()
            .expect("scheduler lock poisoned")
            .remove(job_id);
    }
}
