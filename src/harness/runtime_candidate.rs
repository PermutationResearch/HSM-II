//! Six-scenario evidence runner for the removable asupersync candidate.
//!
//! This module exists only under `asupersync-runtime`. It deliberately uses
//! upstream Runtime/Cx task trees, bounded channels, and the production
//! owned-process supervisor. It must never silently fall back to Tokio while
//! labelling the resulting artifact as candidate evidence, and it must never
//! measure `LabRuntime` — the deterministic simulator — against production
//! Tokio, which is what the cancellation-tree and orphan-prevention lanes did
//! before 2026-08-06.

//! ## Why two lanes measure `LabRuntime` and not the production `Runtime`
//!
//! `cancellation_tree_propagation` and `orphan_prevention` exercise region-tree
//! cancellation, and in asupersync 0.3.9 that is **only reachable through the
//! lab surface**. `Cx::cancel_with` mutates one `Cx`'s own inner state and
//! wakes only that context's cancel waker — it is self-cancellation, not region
//! cancellation. Region-wide cancellation is `RuntimeState::cancel_request`,
//! and `RuntimeState` is exposed as a public field on `LabRuntime` but has no
//! accessor on the production `Runtime`.
//!
//! Verified 2026-08-06 by porting both lanes to nested `cx.spawn` task trees on
//! a real `Runtime` with each node parked on a cx-aware `recv(&cx)`: after
//! `cx.cancel_with` on the root, **0 of 12** nodes observed cancellation within
//! ten seconds. The port was reverted.
//!
//! Consequence for the promotion gate: these two scenarios are **correctness
//! evidence only**. Their wall-clock latency measures the deterministic
//! simulator — trace recording, oracle checks, obligation tracking, step-by-step
//! dispatch — and must never be compared against the Tokio baseline's
//! production-runtime numbers. The 266x and 56x p99 "regressions" in
//! `runs/runtime-candidate-held-out-039.json` are that category error, not a
//! cost of asupersync.

use std::sync::mpsc;
use std::time::{Duration, Instant};

use asupersync::lab::LabRuntime;
use asupersync::types::{Budget, CancelReason};

use asupersync::channel::mpsc as asupersync_mpsc;
use asupersync::runtime::RuntimeBuilder;
use hsm_asupersync_runtime_adapter::{
    AsupersyncAdmissionPool, AsupersyncCancellationSource, AsupersyncWorkerRegion,
    WorkerRegionOutcome,
};

use super::runtime_baseline::{measure_scenario, BaselineConfig, LatencyStats, ScenarioResult};

const CHANNEL_CAPACITY: usize = 4;
const CANDIDATE_SEED: u64 = 0x3c8_cafe;
const DEADLINE: Duration = Duration::from_millis(25);

fn passed(name: &str, detail: String, samples: Vec<u64>) -> ScenarioResult {
    ScenarioResult {
        name: name.to_string(),
        passed: true,
        detail,
        latency: LatencyStats::from_samples(samples),
    }
}

fn failed(name: &str, detail: String, samples: Vec<u64>) -> ScenarioResult {
    ScenarioResult {
        name: name.to_string(),
        passed: false,
        detail,
        latency: LatencyStats::from_samples(samples),
    }
}

fn build_region_tree(
    runtime: &mut LabRuntime,
    parent: asupersync::types::RegionId,
    width: usize,
    depth: usize,
    tasks: &mut Vec<asupersync::types::TaskId>,
) -> Result<(), String> {
    if depth == 0 {
        return Ok(());
    }
    for _ in 0..width {
        let child = runtime
            .state
            .create_child_region(parent, Budget::INFINITE)
            .map_err(|error| format!("create candidate child region: {error}"))?;
        let (task, _) = runtime
            .state
            .create_task(child, Budget::INFINITE, async {
                asupersync::runtime::yield_now().await;
            })
            .map_err(|error| format!("create candidate region task: {error}"))?;
        tasks.push(task);
        build_region_tree(runtime, child, width, depth - 1, tasks)?;
    }
    Ok(())
}

fn cancellation_tree_once(width: usize, depth: usize) -> Result<(usize, u64), String> {
    let mut runtime = LabRuntime::with_seed(CANDIDATE_SEED);
    let root = runtime.state.create_root_region(Budget::INFINITE);
    let mut tasks = Vec::new();
    build_region_tree(&mut runtime, root, width, depth, &mut tasks)?;
    let expected = tasks.len();

    let started = Instant::now();
    let scheduled = runtime.state.cancel_request(
        root,
        &CancelReason::user("held-out cancellation tree"),
        None,
    );
    if scheduled.len() != expected {
        return Err(format!(
            "cancellation reached {}/{} region tasks",
            scheduled.len(),
            expected
        ));
    }
    {
        let mut scheduler = runtime.scheduler.lock();
        for (task, priority) in scheduled {
            scheduler.schedule_cancel(task, priority);
        }
    }
    let steps = runtime.run_until_quiescent();
    let elapsed = started.elapsed().as_nanos() as u64;
    if runtime.state.live_task_count() != 0 {
        let live = runtime
            .state
            .tasks_iter()
            .map(|(_, task)| format!("{:?}:{:?}", task.id, task.state))
            .collect::<Vec<_>>();
        return Err(format!(
            "{} candidate tasks remained live after cancellation (runtime_quiescent={}, steps={steps}, tasks={live:?})",
            runtime.state.live_task_count(),
            runtime.is_quiescent(),
        ));
    }
    Ok((expected, elapsed))
}

async fn cancellation_tree(config: &BaselineConfig) -> ScenarioResult {
    let mut latencies = Vec::with_capacity(config.samples.max(1));
    let mut nodes = 0;
    for _ in 0..config.samples.max(1) {
        match cancellation_tree_once(config.tree_width, config.tree_depth) {
            Ok((count, elapsed)) => {
                nodes = count;
                latencies.push(elapsed);
            }
            Err(error) => {
                return failed("cancellation_tree_propagation", error, latencies);
            }
        }
    }
    passed(
        "cancellation_tree_propagation",
        format!(
            "{} runs x {nodes} real LabRuntime region tasks received root cancellation and reached zero live tasks",
            config.samples.max(1)
        ),
        latencies,
    )
}

fn orphan_prevention_once(workers: usize) -> Result<u64, String> {
    let mut runtime = LabRuntime::with_seed(CANDIDATE_SEED ^ 0x0f0f);
    let root = runtime.state.create_root_region(Budget::INFINITE);
    let mut tasks = Vec::with_capacity(workers.saturating_mul(5));
    for _ in 0..workers.max(1) {
        let parent = runtime
            .state
            .create_child_region(root, Budget::INFINITE)
            .map_err(|error| format!("create candidate parent region: {error}"))?;
        let (parent_task, _) = runtime
            .state
            .create_task(parent, Budget::INFINITE, async {
                asupersync::runtime::yield_now().await;
            })
            .map_err(|error| format!("create candidate parent task: {error}"))?;
        tasks.push(parent_task);
        for _ in 0..4 {
            let grandchild = runtime
                .state
                .create_child_region(parent, Budget::INFINITE)
                .map_err(|error| format!("create candidate grandchild region: {error}"))?;
            let (task, _) = runtime
                .state
                .create_task(grandchild, Budget::INFINITE, async {
                    asupersync::runtime::yield_now().await;
                })
                .map_err(|error| format!("create candidate grandchild task: {error}"))?;
            tasks.push(task);
        }
    }

    let started = Instant::now();
    let scheduled = runtime.state.cancel_request(
        root,
        &CancelReason::user("held-out orphan prevention"),
        None,
    );
    if scheduled.len() != tasks.len() {
        return Err(format!(
            "cancellation scheduled {}/{} parent/grandchild tasks",
            scheduled.len(),
            tasks.len()
        ));
    }
    {
        let mut scheduler = runtime.scheduler.lock();
        for (task, priority) in scheduled {
            scheduler.schedule_cancel(task, priority);
        }
    }
    let steps = runtime.run_until_quiescent();
    let elapsed = started.elapsed().as_nanos() as u64;
    if runtime.state.live_task_count() != 0 {
        let live = runtime
            .state
            .tasks_iter()
            .map(|(_, task)| format!("{:?}:{:?}", task.id, task.state))
            .collect::<Vec<_>>();
        return Err(format!(
            "{} parent/grandchild tasks remained live (runtime_quiescent={}, steps={steps}, tasks={live:?})",
            runtime.state.live_task_count(),
            runtime.is_quiescent(),
        ));
    }
    Ok(elapsed)
}

async fn orphan_prevention(config: &BaselineConfig) -> ScenarioResult {
    let mut latencies = Vec::with_capacity(config.samples.max(1));
    for _ in 0..config.samples.max(1) {
        match orphan_prevention_once(config.workers) {
            Ok(elapsed) => latencies.push(elapsed),
            Err(error) => return failed("orphan_prevention", error, latencies),
        }
    }
    passed(
        "orphan_prevention",
        format!(
            "{} runs x {} parents x 4 grandchildren cancelled through real LabRuntime ownership with zero live tasks",
            config.samples.max(1),
            config.workers.max(1)
        ),
        latencies,
    )
}

async fn deadline_enforcement(config: &BaselineConfig) -> ScenarioResult {
    let mut overshoots = Vec::with_capacity(config.samples.max(1));
    for _ in 0..config.samples.max(1) {
        let started = Instant::now();
        let mut region = match AsupersyncWorkerRegion::open_with_deadline(DEADLINE) {
            Ok(region) => region,
            Err(error) => return failed("deadline_enforcement", error, overshoots),
        };
        let cancellation = match region.take_cancellation() {
            Ok(cancellation) => cancellation,
            Err(error) => return failed("deadline_enforcement", error, overshoots),
        };
        let source = tokio::time::timeout(config.scenario_deadline, cancellation).await;
        match source {
            Ok(Ok(AsupersyncCancellationSource::Deadline)) => {}
            Ok(Ok(other)) => {
                return failed(
                    "deadline_enforcement",
                    format!("candidate reported {other:?} instead of deadline cancellation"),
                    overshoots,
                );
            }
            Ok(Err(error)) => {
                return failed(
                    "deadline_enforcement",
                    format!("candidate deadline channel closed: {error}"),
                    overshoots,
                );
            }
            Err(_) => {
                return failed(
                    "deadline_enforcement",
                    format!(
                        "candidate deadline did not fire within {:?}",
                        config.scenario_deadline
                    ),
                    overshoots,
                );
            }
        }
        if let Err(error) = region.complete_external_cleanup() {
            return failed("deadline_enforcement", error, overshoots);
        }
        match region.drain(config.scenario_deadline) {
            Ok(report)
                if report.outcome == WorkerRegionOutcome::Cancelled
                    && report.deadline_triggered
                    && report.runtime_quiescent => {}
            Ok(report) => {
                return failed(
                    "deadline_enforcement",
                    format!("candidate deadline drain report was incomplete: {report:?}"),
                    overshoots,
                );
            }
            Err(error) => return failed("deadline_enforcement", error, overshoots),
        }
        overshoots.push(started.elapsed().saturating_sub(DEADLINE).as_nanos() as u64);
    }
    passed(
        "deadline_enforcement",
        format!(
            "{} real upstream Timeout cancellations fired and drained only after external cleanup",
            config.samples.max(1)
        ),
        overshoots,
    )
}

fn backpressure_once(messages: usize, deadline: Duration) -> Result<Vec<u64>, String> {
    let runtime = RuntimeBuilder::new()
        .worker_threads(1)
        .thread_name_prefix("hsm-held-out-backpressure")
        .build()
        .map_err(|error| format!("build candidate backpressure runtime: {error}"))?;
    let (sender, mut receiver) = asupersync_mpsc::channel(CHANNEL_CAPACITY);
    let (producer_tx, producer_rx) = mpsc::sync_channel(1);
    let (consumer_tx, consumer_rx) = mpsc::sync_channel(1);

    runtime
        .handle()
        .try_spawn_with_cx(move |cx| async move {
            let mut stalls = Vec::with_capacity(messages);
            let mut result = Ok(());
            for value in 0..messages {
                let started = Instant::now();
                if let Err(error) = sender.send(&cx, value).await {
                    result = Err(format!("candidate producer send failed: {error}"));
                    break;
                }
                stalls.push(started.elapsed().as_nanos() as u64);
            }
            let _ = producer_tx.send(result.map(|()| stalls));
        })
        .map_err(|error| format!("spawn candidate producer: {error}"))?;
    runtime
        .handle()
        .try_spawn_with_cx(move |cx| async move {
            let mut received = Vec::with_capacity(messages);
            for _ in 0..messages {
                match receiver.recv(&cx).await {
                    Ok(value) => received.push(value),
                    Err(error) => {
                        let _ = consumer_tx
                            .send(Err(format!("candidate consumer receive failed: {error}")));
                        return;
                    }
                }
                asupersync::runtime::yield_now().await;
            }
            let _ = consumer_tx.send(Ok(received));
        })
        .map_err(|error| format!("spawn candidate consumer: {error}"))?;

    let stalls = producer_rx
        .recv_timeout(deadline)
        .map_err(|error| format!("candidate producer timed out: {error}"))??;
    let received = consumer_rx
        .recv_timeout(deadline)
        .map_err(|error| format!("candidate consumer timed out: {error}"))??;
    let expected: Vec<usize> = (0..messages).collect();
    if received != expected {
        return Err(format!(
            "candidate delivered an out-of-order, missing, or duplicate sequence: {}/{} messages",
            received.len(),
            messages
        ));
    }
    let quiescence_deadline = Instant::now() + deadline;
    while !runtime.is_quiescent() && Instant::now() < quiescence_deadline {
        std::thread::yield_now();
    }
    if !runtime.is_quiescent() {
        return Err("candidate channel runtime did not become quiescent".to_string());
    }
    Ok(stalls)
}

async fn backpressure(config: &BaselineConfig) -> ScenarioResult {
    let messages = config.workers.max(1).saturating_mul(8);
    match tokio::task::spawn_blocking({
        let deadline = config.scenario_deadline;
        move || backpressure_once(messages, deadline)
    })
    .await
    {
        Ok(Ok(stalls)) => passed(
            "backpressure",
            format!(
                "{messages} messages traversed a real {CHANNEL_CAPACITY}-slot asupersync channel exactly once and in order"
            ),
            stalls,
        ),
        Ok(Err(error)) => failed("backpressure", error, Vec::new()),
        Err(error) => failed(
            "backpressure",
            format!("candidate backpressure worker failed: {error}"),
            Vec::new(),
        ),
    }
}

fn drain_once(workers: usize, deadline: Duration) -> Result<u64, String> {
    let workers = workers.max(1);
    let pool = AsupersyncAdmissionPool::new(workers);
    let mut regions = Vec::with_capacity(workers);
    for _ in 0..workers {
        regions.push(AsupersyncWorkerRegion::open_with_admission(
            pool.clone(),
            deadline,
            None,
        )?);
    }
    let started = Instant::now();
    for region in &mut regions {
        region.complete_external_cleanup()?;
    }
    for region in regions {
        let report = region.drain(deadline)?;
        if report.outcome != WorkerRegionOutcome::Completed || !report.runtime_quiescent {
            return Err(format!("candidate drain report was incomplete: {report:?}"));
        }
    }
    if pool.snapshot().in_use != 0 {
        return Err(format!(
            "{} candidate admission permits remained live after drain",
            pool.snapshot().in_use
        ));
    }
    Ok(started.elapsed().as_nanos() as u64)
}

async fn drain(config: &BaselineConfig) -> ScenarioResult {
    let mut latencies = Vec::with_capacity(config.samples.max(1));
    for _ in 0..config.samples.max(1) {
        let workers = config.workers;
        let deadline = config.scenario_deadline;
        match tokio::task::spawn_blocking(move || drain_once(workers, deadline)).await {
            Ok(Ok(elapsed)) => latencies.push(elapsed),
            Ok(Err(error)) => return failed("drain", error, latencies),
            Err(error) => {
                return failed(
                    "drain",
                    format!("candidate drain worker failed: {error}"),
                    latencies,
                );
            }
        }
    }
    passed(
        "drain",
        format!(
            "{} runs x {} admitted upstream regions completed cleanup and became quiescent",
            config.samples.max(1),
            config.workers.max(1)
        ),
        latencies,
    )
}

#[cfg(unix)]
async fn child_process_cleanup(config: &BaselineConfig) -> ScenarioResult {
    use super::owned_process::{run_owned_command, OwnedProcessError};

    let marker = format!("hsm-runtime-candidate-{}", std::process::id());
    let mut region = match AsupersyncWorkerRegion::open() {
        Ok(region) => region,
        Err(error) => return failed("child_process_cleanup", error, Vec::new()),
    };
    let cancellation = match region.take_cancellation() {
        Ok(cancellation) => cancellation,
        Err(error) => return failed("child_process_cleanup", error, Vec::new()),
    };
    let cancellation_handle = region.cancellation_handle();

    let started = Instant::now();
    let mut command = tokio::process::Command::new("sh");
    command
        .arg("-c")
        .arg(format!("sleep 300 & echo {marker}; sleep 300"));
    let outcome = run_owned_command(command, Duration::from_millis(200), 64 * 1024).await;
    if !matches!(outcome, Err(OwnedProcessError::TimedOut)) {
        return failed(
            "child_process_cleanup",
            format!("expected TimedOut from candidate-owned process tree, got {outcome:?}"),
            Vec::new(),
        );
    }
    cancellation_handle.request_cancel();
    match tokio::time::timeout(config.scenario_deadline, cancellation).await {
        Ok(Ok(AsupersyncCancellationSource::External)) => {}
        other => {
            return failed(
                "child_process_cleanup",
                format!("candidate Cx did not observe external cancellation: {other:?}"),
                Vec::new(),
            );
        }
    }
    if let Err(error) = region.complete_external_cleanup() {
        return failed("child_process_cleanup", error, Vec::new());
    }
    match region.drain(config.scenario_deadline) {
        Ok(report)
            if report.outcome == WorkerRegionOutcome::Cancelled
                && report.external_cleanup_confirmed
                && report.runtime_quiescent => {}
        Ok(report) => {
            return failed(
                "child_process_cleanup",
                format!("candidate process cleanup drain was incomplete: {report:?}"),
                Vec::new(),
            );
        }
        Err(error) => return failed("child_process_cleanup", error, Vec::new()),
    }

    let deadline = Instant::now() + config.scenario_deadline;
    loop {
        let survivors = std::process::Command::new("pgrep")
            .args(["-f", &marker])
            .output()
            .map(|output| !output.stdout.is_empty())
            .unwrap_or(false);
        if !survivors {
            return passed(
                "child_process_cleanup",
                "timed-out process tree was reaped before candidate cleanup acknowledgement and quiescent drain"
                    .to_string(),
                vec![started.elapsed().as_nanos() as u64],
            );
        }
        if Instant::now() > deadline {
            return failed(
                "child_process_cleanup",
                "grandchild survived candidate process-group cleanup".to_string(),
                vec![started.elapsed().as_nanos() as u64],
            );
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

pub(crate) async fn run_candidate_scenarios(
    config: &BaselineConfig,
) -> Vec<(ScenarioResult, Option<(u64, u64)>)> {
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
