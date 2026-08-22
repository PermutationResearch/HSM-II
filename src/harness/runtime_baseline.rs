//! Runtime baseline harness — measures the incumbent stable-Tokio executor on
//! the worker-dispatch behaviors the structured-runtime promotion gate cares
//! about (Task 19 / bead hsm-tokio-runtime-baseline-harness-n6b).
//!
//! The asupersync promotion gate demands held-out evidence of a material
//! improvement over the incumbent, which is unsatisfiable while the incumbent
//! is unmeasured. This module produces that baseline: six scenarios
//! (cancellation-tree propagation, orphan prevention, deadline enforcement,
//! backpressure, drain, child-process cleanup) with recorded correctness
//! outcomes and latency distributions, persisted as a reproducible evidence
//! artifact (environment, git head, feature flags — program invariant 5).
//! Runs on stable toolchain with no asupersync dependency. Correctness is
//! asserted; latency is *recorded, never asserted* — wall-clock thresholds on
//! shared machines are how flaky suites are born. Flakiness is quantified by
//! repeating the whole set and reporting scenarios whose pass/fail verdict
//! diverges across repeats.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::sync::{mpsc, watch, Semaphore};
use tokio::task::JoinSet;

#[derive(Clone, Debug)]
pub struct BaselineConfig {
    /// Children per node in the cancellation tree.
    pub tree_width: usize,
    /// Depth of the cancellation tree.
    pub tree_depth: usize,
    /// Concurrent workers in drain/backpressure scenarios.
    pub workers: usize,
    /// Latency samples per scenario.
    pub samples: usize,
    /// Whole-set repeats used to quantify flakiness.
    pub repeats: usize,
    /// Per-scenario safety deadline; a scenario that exceeds it fails.
    pub scenario_deadline: Duration,
    /// Include the child-process cleanup scenario (spawns real processes).
    pub include_process_scenario: bool,
    /// Opaque caller-supplied identity binding the back-to-back baseline and
    /// candidate artifacts to one comparison session.
    pub comparison_session_id: Option<String>,
    /// Number of unrecorded warmup invocations before raw samples begin.
    pub warmup: usize,
}

/// Versioned workload envelope shared by the incumbent and candidate lanes.
/// The comparator still checks the expanded config for exact equality; this
/// named specification makes the timing/topology contract reviewable and
/// keeps future changes from silently changing only one lane.
pub const WORKLOAD_SPEC_VERSION: &str = "company-os.runtime-workloads.v1";

impl Default for BaselineConfig {
    fn default() -> Self {
        Self {
            tree_width: 8,
            tree_depth: 3,
            workers: 64,
            samples: 32,
            repeats: 3,
            scenario_deadline: Duration::from_secs(30),
            include_process_scenario: cfg!(unix),
            comparison_session_id: None,
            warmup: 2,
        }
    }
}

impl BaselineConfig {
    /// Small deterministic configuration for CI/test runs.
    pub fn fast() -> Self {
        Self {
            tree_width: 3,
            tree_depth: 2,
            workers: 8,
            samples: 4,
            repeats: 2,
            scenario_deadline: Duration::from_secs(10),
            include_process_scenario: cfg!(unix),
            comparison_session_id: None,
            warmup: 1,
        }
    }
}

/// Nanosecond latency distribution. Recorded evidence, never a pass gate.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct LatencyStats {
    pub samples: usize,
    pub p50_ns: u64,
    pub p95_ns: u64,
    pub p99_ns: u64,
    pub max_ns: u64,
}

/// Per-scenario resident-memory evidence. It is measured around each complete
/// scenario invocation, never used as a correctness gate, and reports an
/// explicit unavailable count on unsupported platforms instead of inventing a
/// zero value.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct MemoryStats {
    pub samples: usize,
    pub unavailable_samples: usize,
    pub p50_resident_bytes: u64,
    pub p95_resident_bytes: u64,
    pub p99_resident_bytes: u64,
    pub max_resident_bytes: u64,
    pub p50_growth_bytes: u64,
    pub p95_growth_bytes: u64,
    pub p99_growth_bytes: u64,
    pub max_growth_bytes: u64,
}

impl MemoryStats {
    fn from_samples(samples: Vec<(u64, u64)>, unavailable_samples: usize) -> Self {
        if samples.is_empty() {
            return Self {
                unavailable_samples,
                ..Self::default()
            };
        }
        let mut resident: Vec<u64> = samples.iter().map(|(_, after)| *after).collect();
        let mut growth: Vec<u64> = samples
            .iter()
            .map(|(before, after)| after.saturating_sub(*before))
            .collect();
        resident.sort_unstable();
        growth.sort_unstable();
        let pick = |q: f64, values: &[u64]| -> u64 {
            let idx = ((values.len() as f64 - 1.0) * q).round() as usize;
            values[idx.min(values.len() - 1)]
        };
        Self {
            samples: resident.len(),
            unavailable_samples,
            p50_resident_bytes: pick(0.50, &resident),
            p95_resident_bytes: pick(0.95, &resident),
            p99_resident_bytes: pick(0.99, &resident),
            max_resident_bytes: *resident.last().unwrap_or(&0),
            p50_growth_bytes: pick(0.50, &growth),
            p95_growth_bytes: pick(0.95, &growth),
            p99_growth_bytes: pick(0.99, &growth),
            max_growth_bytes: *growth.last().unwrap_or(&0),
        }
    }
}

impl LatencyStats {
    pub(crate) fn from_samples(mut samples: Vec<u64>) -> Self {
        if samples.is_empty() {
            return Self::default();
        }
        samples.sort_unstable();
        let pick = |q: f64| -> u64 {
            let idx = ((samples.len() as f64 - 1.0) * q).round() as usize;
            samples[idx.min(samples.len() - 1)]
        };
        Self {
            samples: samples.len(),
            p50_ns: pick(0.50),
            p95_ns: pick(0.95),
            p99_ns: pick(0.99),
            max_ns: *samples.last().expect("non-empty"),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ScenarioResult {
    pub name: String,
    /// Stable identity of the canonical operation executed by this scenario.
    /// The promotion comparator rejects a pair when these differ or are absent.
    pub workload_identity: String,
    pub passed: bool,
    /// What was proven or how it failed — never empty on failure.
    pub detail: String,
    pub latency: LatencyStats,
}

pub(crate) fn scenario_workload_identity(name: &str) -> &'static str {
    match name {
        "cancellation_tree_propagation" => "company-os.external-task-tree-cancellation.v1",
        "orphan_prevention" => "company-os.external-parent-grandchild-reap.v1",
        "deadline_enforcement" => "company-os.pending-work-deadline.v1",
        "backpressure" => "company-os.bounded-ordered-delivery.v1",
        "drain" => "company-os.inflight-worker-drain.v1",
        "child_process_cleanup" => "company-os.owned-process-tree-timeout-cleanup.v1",
        _ => "company-os.unknown-workload.v1",
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BaselineEvidence {
    pub schema: String,
    pub runtime: String,
    pub target: String,
    pub package_version: String,
    pub git_head: Option<String>,
    pub feature_flags: Vec<String>,
    pub generated_at_unix: u64,
    /// Opaque same-session binding supplied to both back-to-back runs.
    #[serde(default)]
    pub comparison_session_id: Option<String>,
    /// SHA-256 of the local host identity and target; avoids persisting a raw
    /// hostname while making cross-host comparison fail closed.
    #[serde(default)]
    pub host_fingerprint_sha256: Option<String>,
    pub config: Value,
    /// Scenario results from the final repeat.
    pub scenarios: Vec<ScenarioResult>,
    /// Resident-memory distributions per scenario across all repeats. These
    /// are evidence, not correctness thresholds.
    #[serde(default)]
    pub scenario_memory: BTreeMap<String, MemoryStats>,
    pub repeats: usize,
    /// Scenarios whose pass/fail verdict diverged across repeats. A non-empty
    /// list means the baseline is not yet valid for candidate comparison.
    pub divergent_scenarios: Vec<String>,
    pub all_passed: bool,
}

fn timer_samples(mut n: usize) -> Vec<u64> {
    n = n.max(1);
    Vec::with_capacity(n)
}

#[cfg(target_os = "macos")]
extern "C" {
    static mach_task_self_: libc::mach_port_t;
}

#[cfg(target_os = "macos")]
fn resident_memory_bytes() -> Option<u64> {
    let mut info: libc::mach_task_basic_info = unsafe { std::mem::zeroed() };
    let mut count = libc::MACH_TASK_BASIC_INFO_COUNT;
    let status = unsafe {
        libc::task_info(
            mach_task_self_,
            libc::MACH_TASK_BASIC_INFO,
            &mut info as *mut libc::mach_task_basic_info as libc::task_info_t,
            &mut count,
        )
    };
    if status != 0 {
        return None;
    }
    Some(unsafe { std::ptr::addr_of!(info.resident_size).read_unaligned() as u64 })
}

#[cfg(target_os = "linux")]
fn resident_memory_bytes() -> Option<u64> {
    let statm = std::fs::read_to_string("/proc/self/statm").ok()?;
    let resident_pages: u64 = statm.split_whitespace().nth(1)?.parse().ok()?;
    let page_size = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    (page_size > 0).then_some(resident_pages.saturating_mul(page_size as u64))
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn resident_memory_bytes() -> Option<u64> {
    None
}

// ── Scenarios ────────────────────────────────────────────────────────────────

/// Cancellation-tree propagation: a width×depth task tree where every node
/// selects on a shared watch channel. Measures signal→fully-observed latency;
/// passes when every node in the tree observes cancellation.
async fn cancellation_tree(config: &BaselineConfig) -> ScenarioResult {
    let node_count_per_run = {
        // Total nodes in a full tree: width^1 + … + width^depth.
        let mut total = 0usize;
        let mut level = 1usize;
        for _ in 0..config.tree_depth {
            level = level.saturating_mul(config.tree_width);
            total = total.saturating_add(level);
        }
        total
    };

    let mut latencies = timer_samples(config.samples);
    for _ in 0..config.samples {
        let (cancel_tx, cancel_rx) = watch::channel(false);
        let observed = Arc::new(AtomicUsize::new(0));
        let mut roots = JoinSet::new();

        fn spawn_level(
            set: &mut JoinSet<()>,
            width: usize,
            depth: usize,
            cancel: watch::Receiver<bool>,
            observed: Arc<AtomicUsize>,
        ) {
            for _ in 0..width {
                let mut cancel = cancel.clone();
                let observed = observed.clone();
                set.spawn(async move {
                    let mut children = JoinSet::new();
                    if depth > 1 {
                        spawn_level(
                            &mut children,
                            width,
                            depth - 1,
                            cancel.clone(),
                            observed.clone(),
                        );
                    }
                    // Wait for cancellation, then propagate to children by
                    // awaiting them (they watch the same channel).
                    let _ = cancel.wait_for(|cancelled| *cancelled).await;
                    observed.fetch_add(1, Ordering::SeqCst);
                    while children.join_next().await.is_some() {}
                });
            }
        }
        spawn_level(
            &mut roots,
            config.tree_width,
            config.tree_depth,
            cancel_rx,
            observed.clone(),
        );

        // Let the tree settle, then measure propagation.
        tokio::task::yield_now().await;
        let started = Instant::now();
        let _ = cancel_tx.send(true);
        let joined = tokio::time::timeout(config.scenario_deadline, async {
            while roots.join_next().await.is_some() {}
        })
        .await;
        let elapsed = started.elapsed();

        if joined.is_err() {
            return ScenarioResult {
                name: "cancellation_tree_propagation".into(),
                workload_identity: scenario_workload_identity("cancellation_tree_propagation")
                    .into(),
                passed: false,
                detail: format!(
                    "tree did not fully cancel within {:?}; observed {}/{node_count_per_run}",
                    config.scenario_deadline,
                    observed.load(Ordering::SeqCst)
                ),
                latency: LatencyStats::from_samples(latencies),
            };
        }
        let seen = observed.load(Ordering::SeqCst);
        if seen != node_count_per_run {
            return ScenarioResult {
                name: "cancellation_tree_propagation".into(),
                workload_identity: scenario_workload_identity("cancellation_tree_propagation")
                    .into(),
                passed: false,
                detail: format!("only {seen}/{node_count_per_run} nodes observed cancellation"),
                latency: LatencyStats::from_samples(latencies),
            };
        }
        latencies.push(elapsed.as_nanos() as u64);
    }
    ScenarioResult {
        name: "cancellation_tree_propagation".into(),
        workload_identity: scenario_workload_identity("cancellation_tree_propagation").into(),
        passed: true,
        detail: format!(
            "{} runs × {node_count_per_run} nodes all observed cancellation",
            config.samples
        ),
        latency: LatencyStats::from_samples(latencies),
    }
}

/// Orphan prevention: parents spawn grandchildren registered in a shared
/// counter; aborting the parent set must leave zero live grandchildren after
/// the grace window (grandchildren hold a guard that decrements on drop, so
/// an orphan that keeps running keeps the counter non-zero).
async fn orphan_prevention(config: &BaselineConfig) -> ScenarioResult {
    struct Live(Arc<AtomicUsize>);
    impl Drop for Live {
        fn drop(&mut self) {
            self.0.fetch_sub(1, Ordering::SeqCst);
        }
    }

    let mut latencies = timer_samples(config.samples);
    for _ in 0..config.samples {
        let live = Arc::new(AtomicUsize::new(0));
        let mut parents: JoinSet<()> = JoinSet::new();
        for _ in 0..config.workers {
            let live = live.clone();
            parents.spawn(async move {
                let mut children = JoinSet::new();
                for _ in 0..4 {
                    live.fetch_add(1, Ordering::SeqCst);
                    let guard = Live(live.clone());
                    children.spawn(async move {
                        let _guard = guard;
                        // Grandchild runs until cancelled; structured
                        // ownership (JoinSet) must reap it with its parent.
                        std::future::pending::<()>().await;
                    });
                }
                std::future::pending::<()>().await;
            });
        }
        tokio::task::yield_now().await;

        let started = Instant::now();
        parents.abort_all();
        while parents.join_next().await.is_some() {}
        // Grandchild JoinSets drop with their parents; aborts are async —
        // poll until the counter drains or the deadline passes.
        let drained = tokio::time::timeout(config.scenario_deadline, async {
            while live.load(Ordering::SeqCst) != 0 {
                tokio::task::yield_now().await;
            }
        })
        .await;
        let elapsed = started.elapsed();

        if drained.is_err() {
            return ScenarioResult {
                name: "orphan_prevention".into(),
                workload_identity: scenario_workload_identity("orphan_prevention").into(),
                passed: false,
                detail: format!(
                    "{} grandchildren still live after abort + {:?}",
                    live.load(Ordering::SeqCst),
                    config.scenario_deadline
                ),
                latency: LatencyStats::from_samples(latencies),
            };
        }
        latencies.push(elapsed.as_nanos() as u64);
    }
    ScenarioResult {
        name: "orphan_prevention".into(),
        workload_identity: scenario_workload_identity("orphan_prevention").into(),
        passed: true,
        detail: format!(
            "{} runs × {} parents × 4 grandchildren reaped to zero",
            config.samples, config.workers
        ),
        latency: LatencyStats::from_samples(latencies),
    }
}

/// Deadline enforcement: `tokio::time::timeout` over a task that would run
/// forever. Passes when every timeout actually fires; the recorded latency is
/// the overshoot beyond the requested deadline.
async fn deadline_enforcement(config: &BaselineConfig) -> ScenarioResult {
    const DEADLINE: Duration = Duration::from_millis(25);
    let mut overshoots = timer_samples(config.samples);
    for _ in 0..config.samples {
        let started = Instant::now();
        let outcome = tokio::time::timeout(DEADLINE, std::future::pending::<()>()).await;
        let elapsed = started.elapsed();
        if outcome.is_ok() {
            return ScenarioResult {
                name: "deadline_enforcement".into(),
                workload_identity: scenario_workload_identity("deadline_enforcement").into(),
                passed: false,
                detail: "pending future reported completion before its deadline".into(),
                latency: LatencyStats::from_samples(overshoots),
            };
        }
        overshoots.push(elapsed.saturating_sub(DEADLINE).as_nanos() as u64);
    }
    ScenarioResult {
        name: "deadline_enforcement".into(),
        workload_identity: scenario_workload_identity("deadline_enforcement").into(),
        passed: true,
        detail: format!(
            "{} timeouts fired; latency records overshoot beyond {DEADLINE:?}",
            config.samples
        ),
        latency: LatencyStats::from_samples(overshoots),
    }
}

/// Backpressure: a bounded channel saturated by fast producers against a slow
/// consumer. Passes when the queue never exceeds its bound (structural) and
/// every message is delivered exactly once; latency records producer `send`
/// stalls under saturation.
async fn backpressure(config: &BaselineConfig) -> ScenarioResult {
    const CAPACITY: usize = 4;
    let messages = config.workers * 8;
    let (tx, mut rx) = mpsc::channel::<usize>(CAPACITY);

    let consumer = tokio::spawn(async move {
        let mut received = 0usize;
        while rx.recv().await.is_some() {
            received += 1;
            tokio::task::yield_now().await;
        }
        received
    });

    let mut stalls = timer_samples(messages);
    for i in 0..messages {
        let started = Instant::now();
        if tx.send(i).await.is_err() {
            return ScenarioResult {
                name: "backpressure".into(),
                workload_identity: scenario_workload_identity("backpressure").into(),
                passed: false,
                detail: "consumer hung up before producers finished".into(),
                latency: LatencyStats::from_samples(stalls),
            };
        }
        stalls.push(started.elapsed().as_nanos() as u64);
    }
    drop(tx);

    match tokio::time::timeout(config.scenario_deadline, consumer).await {
        Ok(Ok(received)) if received == messages => ScenarioResult {
            name: "backpressure".into(),
            workload_identity: scenario_workload_identity("backpressure").into(),
            passed: true,
            detail: format!(
                "{messages} messages through a {CAPACITY}-slot channel, delivered exactly once"
            ),
            latency: LatencyStats::from_samples(stalls),
        },
        Ok(Ok(received)) => ScenarioResult {
            name: "backpressure".into(),
            workload_identity: scenario_workload_identity("backpressure").into(),
            passed: false,
            detail: format!("delivered {received}/{messages} messages"),
            latency: LatencyStats::from_samples(stalls),
        },
        Ok(Err(join)) => ScenarioResult {
            name: "backpressure".into(),
            workload_identity: scenario_workload_identity("backpressure").into(),
            passed: false,
            detail: format!("consumer task failed: {join}"),
            latency: LatencyStats::from_samples(stalls),
        },
        Err(_) => ScenarioResult {
            name: "backpressure".into(),
            workload_identity: scenario_workload_identity("backpressure").into(),
            passed: false,
            detail: "consumer did not finish within the scenario deadline".into(),
            latency: LatencyStats::from_samples(stalls),
        },
    }
}

/// Drain: in-flight workers must complete (not be aborted) after a shutdown
/// signal, bounded by the scenario deadline. Passes when every worker
/// finishes its unit of work; latency records signal→fully-drained time.
async fn drain(config: &BaselineConfig) -> ScenarioResult {
    let mut latencies = timer_samples(config.samples);
    for _ in 0..config.samples {
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let completed = Arc::new(AtomicUsize::new(0));
        let gate = Arc::new(Semaphore::new(0));
        let mut workers = JoinSet::new();
        for _ in 0..config.workers {
            let mut shutdown = shutdown_rx.clone();
            let completed = completed.clone();
            let gate = gate.clone();
            workers.spawn(async move {
                let _ = shutdown.wait_for(|s| *s).await;
                // "In-flight work" after the signal: must be allowed to finish.
                let _permit = gate.acquire().await.expect("gate open");
                completed.fetch_add(1, Ordering::SeqCst);
            });
        }
        tokio::task::yield_now().await;

        let started = Instant::now();
        let _ = shutdown_tx.send(true);
        gate.add_permits(config.workers);
        let joined = tokio::time::timeout(config.scenario_deadline, async {
            while workers.join_next().await.is_some() {}
        })
        .await;
        let elapsed = started.elapsed();

        let done = completed.load(Ordering::SeqCst);
        if joined.is_err() || done != config.workers {
            return ScenarioResult {
                name: "drain".into(),
                workload_identity: scenario_workload_identity("drain").into(),
                passed: false,
                detail: format!("{done}/{} workers completed during drain", config.workers),
                latency: LatencyStats::from_samples(latencies),
            };
        }
        latencies.push(elapsed.as_nanos() as u64);
    }
    ScenarioResult {
        name: "drain".into(),
        workload_identity: scenario_workload_identity("drain").into(),
        passed: true,
        detail: format!(
            "{} runs × {} workers completed (not aborted) after shutdown signal",
            config.samples, config.workers
        ),
        latency: LatencyStats::from_samples(latencies),
    }
}

/// Child-process cleanup: a shell child that spawns its own grandchild is
/// killed as a process group on timeout, and the grandchild must not survive.
/// Reuses the production `run_owned_command` supervisor (unix only).
#[cfg(unix)]
async fn child_process_cleanup(config: &BaselineConfig) -> ScenarioResult {
    use super::owned_process::{run_owned_command, OwnedProcessError};

    let marker = format!("hsm-runtime-baseline-{}", std::process::id());
    let mut latencies = timer_samples(1);
    let started = Instant::now();

    let mut command = tokio::process::Command::new("sh");
    command.arg("-c").arg(format!(
        // The grandchild sleeps far beyond the timeout; only group kill stops it.
        "sleep 300 & echo {marker}; sleep 300"
    ));
    let outcome = run_owned_command(command, Duration::from_millis(200), 64 * 1024).await;
    latencies.push(started.elapsed().as_nanos() as u64);

    if !matches!(outcome, Err(OwnedProcessError::TimedOut)) {
        return ScenarioResult {
            name: "child_process_cleanup".into(),
            workload_identity: scenario_workload_identity("child_process_cleanup").into(),
            passed: false,
            detail: format!("expected TimedOut from the supervised command, got {outcome:?}"),
            latency: LatencyStats::from_samples(latencies),
        };
    }

    // Poll for survivors: the process group kill must have reaped the tree.
    let deadline = Instant::now() + config.scenario_deadline;
    loop {
        let survivors = std::process::Command::new("pgrep")
            .args(["-f", &marker])
            .output()
            .map(|out| !out.stdout.is_empty())
            .unwrap_or(false);
        if !survivors {
            return ScenarioResult {
                name: "child_process_cleanup".into(),
                workload_identity: scenario_workload_identity("child_process_cleanup").into(),
                passed: true,
                detail: "timed-out process tree fully reaped (no surviving grandchild)".into(),
                latency: LatencyStats::from_samples(latencies),
            };
        }
        if Instant::now() > deadline {
            return ScenarioResult {
                name: "child_process_cleanup".into(),
                workload_identity: scenario_workload_identity("child_process_cleanup").into(),
                passed: false,
                detail: "grandchild survived the process-group kill".into(),
                latency: LatencyStats::from_samples(latencies),
            };
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

// ── Runner + evidence ────────────────────────────────────────────────────────

pub(crate) async fn measure_scenario<F>(future: F) -> (ScenarioResult, Option<(u64, u64)>)
where
    F: std::future::Future<Output = ScenarioResult>,
{
    let before = resident_memory_bytes();
    let result = future.await;
    let after = resident_memory_bytes();
    (result, before.zip(after))
}

async fn run_tokio_scenarios(config: &BaselineConfig) -> Vec<(ScenarioResult, Option<(u64, u64)>)> {
    let mut results = vec![
        measure_scenario(cancellation_tree(config)).await,
        measure_scenario(orphan_prevention(config)).await,
        measure_scenario(deadline_enforcement(config)).await,
        measure_scenario(backpressure(config)).await,
        measure_scenario(drain(config)).await,
    ];
    #[cfg(unix)]
    if config.include_process_scenario {
        results.push(measure_scenario(child_process_cleanup(config)).await);
    }
    results
}

fn git_head() -> Option<String> {
    let out = std::process::Command::new("git")
        .args(["rev-parse", "HEAD"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let head = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!head.is_empty()).then_some(head)
}

fn active_feature_flags() -> Vec<String> {
    let mut flags = Vec::new();
    if cfg!(feature = "asupersync-runtime") {
        flags.push("asupersync-runtime".to_string());
    }
    if cfg!(feature = "legacy-roodb") {
        flags.push("legacy-roodb".to_string());
    }
    flags
}

fn host_fingerprint_sha256() -> Option<String> {
    let hostname = hostname::get().ok()?;
    let mut hasher = Sha256::new();
    hasher.update(hostname.to_string_lossy().as_bytes());
    hasher.update([0]);
    hasher.update(std::env::consts::ARCH.as_bytes());
    hasher.update([0]);
    hasher.update(std::env::consts::OS.as_bytes());
    Some(format!("{:x}", hasher.finalize()))
}

/// Run the full baseline `config.repeats` times and assemble the evidence
/// artifact. Scenario verdicts that diverge across repeats are reported in
/// `divergent_scenarios` — a non-empty list disqualifies the baseline for
/// candidate comparison until the flakiness is understood.
pub async fn run_baseline(config: &BaselineConfig) -> BaselineEvidence {
    run_baseline_for_runtime(config, RuntimeUnderTest::TokioStable)
        .await
        .expect("stable Tokio baseline is always available")
}

/// Runtime lane whose six-scenario evidence is being recorded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RuntimeUnderTest {
    TokioStable,
    AsupersyncCandidate,
}

impl RuntimeUnderTest {
    #[must_use]
    pub fn artifact_name(self) -> &'static str {
        match self {
            Self::TokioStable => "tokio-stable",
            Self::AsupersyncCandidate => "asupersync-candidate",
        }
    }
}

/// Run the same six-scenario evidence envelope against an explicit runtime.
///
/// The candidate lane is available only in a nightly
/// `--features asupersync-runtime` build. Stable builds fail closed instead of
/// relabeling Tokio measurements as candidate evidence.
pub async fn run_baseline_for_runtime(
    config: &BaselineConfig,
    runtime: RuntimeUnderTest,
) -> Result<BaselineEvidence, String> {
    let repeats = config.repeats.max(1);
    let mut verdict_history: Vec<Vec<(String, bool)>> = Vec::with_capacity(repeats);
    let mut memory_history: BTreeMap<String, (Vec<(u64, u64)>, usize)> = BTreeMap::new();
    let mut last: Vec<ScenarioResult> = Vec::new();
    for _ in 0..config.warmup {
        match runtime {
            RuntimeUnderTest::TokioStable => {
                let _ = run_tokio_scenarios(config).await;
            }
            RuntimeUnderTest::AsupersyncCandidate => {
                #[cfg(feature = "asupersync-runtime")]
                {
                    let _ = super::runtime_candidate::run_candidate_scenarios(config).await;
                }
                #[cfg(not(feature = "asupersync-runtime"))]
                {
                    return Err(
                        "asupersync candidate evidence requires a nightly build with --features asupersync-runtime"
                            .to_string(),
                    );
                }
            }
        }
    }
    for _ in 0..repeats {
        let results = match runtime {
            RuntimeUnderTest::TokioStable => run_tokio_scenarios(config).await,
            RuntimeUnderTest::AsupersyncCandidate => {
                #[cfg(feature = "asupersync-runtime")]
                {
                    super::runtime_candidate::run_candidate_scenarios(config).await
                }
                #[cfg(not(feature = "asupersync-runtime"))]
                {
                    return Err(
                        "asupersync candidate evidence requires a nightly build with --features asupersync-runtime"
                            .to_string(),
                    );
                }
            }
        };
        verdict_history.push(
            results
                .iter()
                .map(|(result, _)| (result.name.clone(), result.passed))
                .collect(),
        );
        for (result, memory) in &results {
            let entry = memory_history.entry(result.name.clone()).or_default();
            if let Some(sample) = memory {
                entry.0.push(*sample);
            } else {
                entry.1 += 1;
            }
        }
        last = results.into_iter().map(|(result, _)| result).collect();
    }

    let mut divergent: Vec<String> = Vec::new();
    if let Some(first) = verdict_history.first() {
        for (index, (name, first_verdict)) in first.iter().enumerate() {
            let diverged = verdict_history
                .iter()
                .any(|run| run.get(index).map(|(_, passed)| passed) != Some(first_verdict));
            if diverged {
                divergent.push(name.clone());
            }
        }
    }

    let all_passed = last.iter().all(|r| r.passed) && divergent.is_empty();
    Ok(BaselineEvidence {
        schema: "hsm.runtime_baseline_evidence.v4".to_string(),
        runtime: runtime.artifact_name().to_string(),
        target: format!("{}-{}", std::env::consts::ARCH, std::env::consts::OS),
        package_version: env!("CARGO_PKG_VERSION").to_string(),
        git_head: git_head(),
        feature_flags: active_feature_flags(),
        generated_at_unix: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0),
        comparison_session_id: config.comparison_session_id.clone(),
        host_fingerprint_sha256: host_fingerprint_sha256(),
        config: json!({
            "workload_spec_version": WORKLOAD_SPEC_VERSION,
            "timing_boundary": "signal-or-send-start-to-owned-drain",
            "tree_width": config.tree_width,
            "tree_depth": config.tree_depth,
            "workers": config.workers,
            "samples": config.samples,
            "repeats": repeats,
            "scenario_deadline_ms": config.scenario_deadline.as_millis() as u64,
            "include_process_scenario": config.include_process_scenario,
            "warmup": config.warmup,
        }),
        scenarios: last,
        scenario_memory: memory_history
            .into_iter()
            .map(|(name, (samples, unavailable))| {
                (name, MemoryStats::from_samples(samples, unavailable))
            })
            .collect(),
        repeats,
        divergent_scenarios: divergent,
        all_passed,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn cancellation_tree_reaches_every_node() {
        let result = cancellation_tree(&BaselineConfig::fast()).await;
        assert!(result.passed, "{}", result.detail);
        assert!(result.latency.samples > 0);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn orphan_prevention_reaps_grandchildren() {
        let result = orphan_prevention(&BaselineConfig::fast()).await;
        assert!(result.passed, "{}", result.detail);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn deadlines_fire_and_record_overshoot() {
        let result = deadline_enforcement(&BaselineConfig::fast()).await;
        assert!(result.passed, "{}", result.detail);
        assert!(result.latency.samples > 0, "overshoot must be recorded");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn backpressure_delivers_exactly_once_under_saturation() {
        let result = backpressure(&BaselineConfig::fast()).await;
        assert!(result.passed, "{}", result.detail);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn drain_completes_in_flight_work() {
        let result = drain(&BaselineConfig::fast()).await;
        assert!(result.passed, "{}", result.detail);
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn child_process_trees_are_reaped_on_timeout() {
        let result = child_process_cleanup(&BaselineConfig::fast()).await;
        assert!(result.passed, "{}", result.detail);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn evidence_is_reproducible_and_quantifies_flakiness() {
        let evidence = run_baseline(&BaselineConfig::fast()).await;
        assert_eq!(evidence.schema, "hsm.runtime_baseline_evidence.v4");
        assert_eq!(evidence.runtime, "tokio-stable");
        assert_eq!(evidence.repeats, 2);
        assert!(evidence.generated_at_unix > 0);
        assert!(!evidence.target.is_empty());
        // Verdicts stable across repeats and all scenarios green on the
        // incumbent → the baseline is comparison-valid.
        assert!(
            evidence.divergent_scenarios.is_empty(),
            "{:?}",
            evidence.divergent_scenarios
        );
        assert!(evidence.all_passed);
        assert_eq!(evidence.scenario_memory.len(), evidence.scenarios.len());
        assert!(evidence
            .scenario_memory
            .values()
            .all(|memory| memory.samples + memory.unavailable_samples == evidence.repeats));
        // Round-trips as JSON for artifact persistence.
        let raw = serde_json::to_string(&evidence).expect("serialize");
        let back: BaselineEvidence = serde_json::from_str(&raw).expect("deserialize");
        assert_eq!(back.scenarios.len(), evidence.scenarios.len());
    }

    #[cfg(not(feature = "asupersync-runtime"))]
    #[tokio::test]
    async fn stable_build_refuses_candidate_evidence_instead_of_relabelling_tokio() {
        let error = run_baseline_for_runtime(
            &BaselineConfig::fast(),
            RuntimeUnderTest::AsupersyncCandidate,
        )
        .await
        .expect_err("stable build must reject candidate evidence");
        assert!(error.contains("requires a nightly build"));
    }
}
