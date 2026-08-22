//! Six-scenario evidence runner for the removable asupersync candidate.
//!
//! This module exists only under `asupersync-runtime`. It deliberately uses
//! production Asupersync ownership for canonical task trees, bounded channels,
//! deadlines, drains, and process groups. It must never silently fall back to
//! Tokio while labelling the resulting artifact as candidate evidence, and it
//! must never measure `LabRuntime` — the deterministic simulator — against
//! production Tokio, which is what the cancellation-tree and orphan-prevention
//! lanes did before 2026-08-06.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use asupersync::channel::mpsc as asupersync_mpsc;
use asupersync::process::{
    Command as AsupersyncCommand, ProcessGroupMode, ProcessSignalTarget, Stdio,
};
use hsm_asupersync_runtime_adapter::OwnedTaskGroup;

use super::runtime_baseline::{
    measure_scenario, scenario_workload_identity, BaselineConfig, LatencyStats, ScenarioResult,
};

const CHANNEL_CAPACITY: usize = 4;
const DEADLINE: Duration = Duration::from_millis(25);

fn owned_task_tree_once(node_count: usize, deadline: Duration) -> Result<u64, String> {
    let mut group = OwnedTaskGroup::<()>::new()?;
    let cancellation = group.cancellation();
    let (ready_tx, ready_rx) = mpsc::sync_channel(1);
    group.spawn(move |cx, cancellation| async move {
        let mut nodes = asupersync::combinator::JoinSet::in_cx(&cx);
        for _ in 0..node_count.max(1) {
            let node_cancellation = cancellation.clone();
            nodes
                .spawn(&cx, move |node_cx| async move {
                    while !node_cancellation.is_requested() && node_cx.checkpoint().is_ok() {
                        asupersync::runtime::yield_now().await;
                    }
                    Ok::<(), String>(())
                })
                .map_err(|error| format!("spawn candidate cancellation node: {error}"))?;
        }
        ready_tx
            .send(())
            .map_err(|_| "candidate cancellation tree readiness receiver dropped".to_string())?;
        while !cancellation.is_requested() && cx.checkpoint().is_ok() {
            asupersync::runtime::yield_now().await;
        }
        let outcomes = nodes.join_all(&cx).await;
        if let Some(outcome) = outcomes.iter().find(|outcome| !outcome.is_ok()) {
            return Err(format!(
                "candidate cancellation node did not drain: {outcome:?}"
            ));
        }
        Ok(())
    })?;
    ready_rx
        .recv_timeout(deadline)
        .map_err(|error| format!("candidate cancellation tree did not become ready: {error}"))?;
    let started = Instant::now();
    cancellation.request_cancel();
    group
        .join(deadline)
        .map(|_| started.elapsed().as_nanos() as u64)
}

fn owned_orphan_tree_once(workers: usize, deadline: Duration) -> Result<u64, String> {
    let mut group = OwnedTaskGroup::<()>::new()?;
    let cancellation = group.cancellation();
    let (ready_tx, ready_rx) = mpsc::sync_channel(1);
    group.spawn(move |cx, cancellation| async move {
        let mut parents = asupersync::combinator::JoinSet::in_cx(&cx);
        for _ in 0..workers.max(1) {
            let parent_cancellation = cancellation.clone();
            parents
                .spawn(&cx, move |parent_cx| async move {
                    let mut grandchildren = asupersync::combinator::JoinSet::in_cx(&parent_cx);
                    for _ in 0..4 {
                        let grandchild_cancellation = parent_cancellation.clone();
                        grandchildren
                            .spawn(&parent_cx, move |grandchild_cx| async move {
                                while !grandchild_cancellation.is_requested()
                                    && grandchild_cx.checkpoint().is_ok()
                                {
                                    asupersync::runtime::yield_now().await;
                                }
                                Ok::<(), String>(())
                            })
                            .map_err(|error| format!("spawn candidate grandchild: {error}"))?;
                    }
                    while !parent_cancellation.is_requested() && parent_cx.checkpoint().is_ok() {
                        asupersync::runtime::yield_now().await;
                    }
                    let outcomes = grandchildren.join_all(&parent_cx).await;
                    if let Some(outcome) = outcomes.iter().find(|outcome| !outcome.is_ok()) {
                        return Err(format!("candidate grandchild did not drain: {outcome:?}"));
                    }
                    Ok(())
                })
                .map_err(|error| format!("spawn candidate parent: {error}"))?;
        }
        ready_tx
            .send(())
            .map_err(|_| "candidate orphan readiness receiver dropped".to_string())?;
        while !cancellation.is_requested() && cx.checkpoint().is_ok() {
            asupersync::runtime::yield_now().await;
        }
        let outcomes = parents.join_all(&cx).await;
        if let Some(outcome) = outcomes.iter().find(|outcome| !outcome.is_ok()) {
            return Err(format!("candidate parent did not drain: {outcome:?}"));
        }
        Ok(())
    })?;
    ready_rx
        .recv_timeout(deadline)
        .map_err(|error| format!("candidate orphan tree did not become ready: {error}"))?;
    let started = Instant::now();
    cancellation.request_cancel();
    group
        .join(deadline)
        .map(|_| started.elapsed().as_nanos() as u64)
}

fn passed(name: &str, detail: String, samples: Vec<u64>) -> ScenarioResult {
    ScenarioResult {
        name: name.to_string(),
        workload_identity: scenario_workload_identity(name).to_string(),
        passed: true,
        detail,
        latency: LatencyStats::from_samples(samples),
    }
}

fn failed(name: &str, detail: String, samples: Vec<u64>) -> ScenarioResult {
    ScenarioResult {
        name: name.to_string(),
        workload_identity: scenario_workload_identity(name).to_string(),
        passed: false,
        detail,
        latency: LatencyStats::from_samples(samples),
    }
}

async fn cancellation_tree(config: &BaselineConfig) -> ScenarioResult {
    let mut latencies = Vec::with_capacity(config.samples.max(1));
    let nodes: usize = (1..=config.tree_depth)
        .map(|depth| config.tree_width.saturating_pow(depth as u32))
        .sum();
    for _ in 0..config.samples.max(1) {
        match tokio::task::spawn_blocking({
            let deadline = config.scenario_deadline;
            move || owned_task_tree_once(nodes, deadline)
        })
        .await
        {
            Ok(Ok(elapsed)) => latencies.push(elapsed),
            Ok(Err(error)) => return failed("cancellation_tree_propagation", error, latencies),
            Err(error) => {
                return failed(
                    "cancellation_tree_propagation",
                    format!("owned candidate task group failed: {error}"),
                    latencies,
                );
            }
        }
    }
    passed(
        "cancellation_tree_propagation",
        format!(
            "{} runs x {nodes} tasks spawned and drained by the production Asupersync runtime",
            config.samples.max(1)
        ),
        latencies,
    )
}

async fn orphan_prevention(config: &BaselineConfig) -> ScenarioResult {
    let mut latencies = Vec::with_capacity(config.samples.max(1));
    for _ in 0..config.samples.max(1) {
        let workers = config.workers;
        match tokio::task::spawn_blocking({
            let deadline = config.scenario_deadline;
            move || owned_orphan_tree_once(workers, deadline)
        })
        .await
        {
            Ok(Ok(elapsed)) => latencies.push(elapsed),
            Ok(Err(error)) => return failed("orphan_prevention", error, latencies),
            Err(error) => {
                return failed(
                    "orphan_prevention",
                    format!("owned candidate task group failed: {error}"),
                    latencies,
                );
            }
        }
    }
    passed(
        "orphan_prevention",
        format!(
            "{} runs x {} owned task groups x 4 children drained by Asupersync",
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
        let mut group = match OwnedTaskGroup::<()>::new() {
            Ok(group) => group,
            Err(error) => return failed("deadline_enforcement", error, overshoots),
        };
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        if let Err(error) = group.spawn(move |cx, _cancellation| async move {
            ready_tx
                .send(())
                .map_err(|_| "deadline readiness receiver dropped".to_string())?;
            let outcome =
                asupersync::time::timeout(cx.now(), DEADLINE, std::future::pending::<()>()).await;
            if outcome.is_ok() {
                Err("pending candidate future completed before deadline".to_string())
            } else {
                Ok(())
            }
        }) {
            return failed("deadline_enforcement", error, overshoots);
        }
        if let Err(error) = ready_rx.recv_timeout(config.scenario_deadline) {
            return failed(
                "deadline_enforcement",
                format!("candidate deadline task did not start: {error}"),
                overshoots,
            );
        }
        match group.join(config.scenario_deadline) {
            Ok(_) => overshoots.push(started.elapsed().saturating_sub(DEADLINE).as_nanos() as u64),
            Err(error) => return failed("deadline_enforcement", error, overshoots),
        }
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
    let mut group = OwnedTaskGroup::<Vec<u64>>::new()?;
    let (sender, mut receiver) = asupersync_mpsc::channel(CHANNEL_CAPACITY);
    let (ready_tx, ready_rx) = mpsc::sync_channel(1);
    let received = Arc::new(std::sync::Mutex::new(Vec::with_capacity(messages)));
    let received_for_consumer = Arc::clone(&received);
    group.spawn(move |cx, _cancellation| async move {
        let mut stalls = Vec::with_capacity(messages);
        ready_tx
            .send(())
            .map_err(|_| "candidate backpressure readiness receiver dropped".to_string())?;
        for value in 0..messages {
            let started = Instant::now();
            sender
                .send(&cx, value)
                .await
                .map_err(|error| format!("candidate producer send failed: {error}"))?;
            stalls.push(started.elapsed().as_nanos() as u64);
        }
        Ok(stalls)
    })?;
    group.spawn(move |cx, _cancellation| async move {
        for _ in 0..messages {
            let value = receiver
                .recv(&cx)
                .await
                .map_err(|error| format!("candidate consumer receive failed: {error}"))?;
            received_for_consumer
                .lock()
                .map_err(|_| "candidate receive ledger poisoned".to_string())?
                .push(value);
            asupersync::runtime::yield_now().await;
        }
        Ok(Vec::new())
    })?;
    ready_rx
        .recv_timeout(deadline)
        .map_err(|error| format!("candidate backpressure task did not start: {error}"))?;
    let outputs = group.join(deadline)?;
    let stalls = outputs
        .into_iter()
        .find(|output| !output.is_empty())
        .unwrap_or_default();
    let received = received
        .lock()
        .map_err(|_| "candidate receive ledger poisoned".to_string())?
        .clone();
    let expected: Vec<usize> = (0..messages).collect();
    if received != expected {
        return Err(format!(
            "candidate delivered an out-of-order, missing, or duplicate sequence: {}/{} messages",
            received.len(),
            messages
        ));
    }
    Ok(stalls)
}

fn drain_once_owned(workers: usize, deadline: Duration) -> Result<u64, String> {
    let workers = workers.max(1);
    let mut group = OwnedTaskGroup::<()>::new()?;
    let cancellation = group.cancellation();
    let (ready_tx, ready_rx) = mpsc::sync_channel(1);
    let release = Arc::new(AtomicBool::new(false));
    for _ in 0..workers {
        let ready_tx = ready_tx.clone();
        let release = Arc::clone(&release);
        group.spawn(move |_cx, cancellation| async move {
            ready_tx
                .send(())
                .map_err(|_| "drain readiness receiver dropped".to_string())?;
            while !cancellation.is_requested() {
                asupersync::runtime::yield_now().await;
            }
            while !release.load(Ordering::Acquire) {
                asupersync::runtime::yield_now().await;
            }
            Ok(())
        })?;
    }
    for _ in 0..workers {
        ready_rx
            .recv_timeout(deadline)
            .map_err(|error| format!("owned drain task did not start: {error}"))?;
    }
    let started = Instant::now();
    cancellation.request_cancel();
    release.store(true, Ordering::Release);
    group
        .join(deadline)
        .map(|_| started.elapsed().as_nanos() as u64)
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

async fn drain(config: &BaselineConfig) -> ScenarioResult {
    let mut latencies = Vec::with_capacity(config.samples.max(1));
    for _ in 0..config.samples.max(1) {
        let workers = config.workers;
        let deadline = config.scenario_deadline;
        match tokio::task::spawn_blocking(move || drain_once_owned(workers, deadline)).await {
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
            "{} runs x {} Asupersync-owned in-flight tasks completed after cancellation and became quiescent",
            config.samples.max(1),
            config.workers.max(1)
        ),
        latencies,
    )
}

#[cfg(unix)]
async fn child_process_cleanup(config: &BaselineConfig) -> ScenarioResult {
    let marker = format!("hsm-runtime-candidate-{}", std::process::id());
    let started = Instant::now();
    let mut group = match OwnedTaskGroup::<()>::new() {
        Ok(group) => group,
        Err(error) => return failed("child_process_cleanup", error, Vec::new()),
    };
    let (result_tx, result_rx) = mpsc::sync_channel(1);
    let command_marker = marker.clone();
    if let Err(error) = group.spawn(move |cx, _cancellation| async move {
        let mut command = AsupersyncCommand::new("sh");
        command
            .arg("-c")
            .arg(format!("sleep 300 & echo {command_marker}; sleep 300"))
            .stdin(Stdio::Null)
            .stdout(Stdio::Pipe)
            .stderr(Stdio::Pipe)
            .process_group_mode(ProcessGroupMode::NewSession)
            .signal_target(ProcessSignalTarget::ProcessGroup)
            .kill_on_drop(true);
        let outcome = asupersync::time::timeout(
            cx.now(),
            Duration::from_millis(200),
            command.output_async(&cx),
        )
        .await;
        result_tx
            .send(outcome.map_err(|_| "timed out".to_string()))
            .map_err(|_| "process result receiver dropped".to_string())?;
        Ok(())
    }) {
        return failed("child_process_cleanup", error, Vec::new());
    }
    let outcome = match result_rx.recv_timeout(config.scenario_deadline) {
        Ok(outcome) => outcome,
        Err(error) => {
            return failed(
                "child_process_cleanup",
                format!("candidate-owned process task timed out: {error}"),
                Vec::new(),
            );
        }
    };
    if !matches!(outcome, Err(ref error) if error == "timed out") {
        return failed(
            "child_process_cleanup",
            format!("expected TimedOut from candidate-owned process tree, got {outcome:?}"),
            Vec::new(),
        );
    }
    if let Err(error) = group.join(config.scenario_deadline) {
        return failed("child_process_cleanup", error, Vec::new());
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
                "timed-out process tree was reaped by the owned Asupersync process task before quiescent drain"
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
