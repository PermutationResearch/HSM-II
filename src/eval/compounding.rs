//! Compounding benchmark — measures the core HSM-II thesis directly.
//!
//! The headline claim is *"every task your agents run makes the next one cheaper —
//! the system compounds, it doesn't reset."* The existing A/B harness
//! ([`crate::eval::runner`]) only measures a **one-shot** baseline-vs-HSM snapshot;
//! it has no time axis, so it cannot prove or falsify compounding.
//!
//! This harness runs the **same task distribution `N` times in sequence on a single
//! persistent [`HsmRunner`] instance**. Because `HsmRunner::run` accumulates beliefs,
//! session summaries, and skill reputation on `&mut self`, epoch 1 is a cold start and
//! epoch `N` is warm with `N-1` epochs of prior accumulation. The per-epoch curve is
//! the evidence: if quality rises and cost falls as cumulative prior work grows, the
//! thesis holds; if the curve is flat, it does not.
//!
//! No pre-committed single pass/fail metric: all three axes (quality, token/call cost,
//! latency) plus belief/skill growth are recorded per epoch and the curve speaks.

use std::time::Instant;

use serde::{Deserialize, Serialize};

use super::runner::HsmRunner;
use super::tasks::EvalTask;
use crate::personal::{gateway, EnhancedPersonalAgent};

/// One sequential pass over the full task distribution on the persistent runner.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CompoundingEpoch {
    /// 1-based epoch index (epoch 1 = cold start; later epochs are warm).
    pub epoch: usize,
    pub avg_keyword_score: f64,
    pub avg_recall_score: f64,
    pub avg_cold_score: f64,
    pub total_tokens: usize,
    /// Provider-reported total. `None` means at least one call lacked prompt usage.
    #[serde(default)]
    pub total_prompt_tokens: Option<usize>,
    pub total_llm_calls: u32,
    pub avg_latency_ms: f64,
    pub error_rate: f64,
    pub duration_ms: u64,
    /// Persistent belief store size at the end of this epoch (accumulation proxy).
    pub belief_count: usize,
    /// Skill bank size at the end of this epoch (accumulation proxy).
    pub skill_count: usize,
}

/// First-vs-last delta for one scalar metric across the epoch series.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MetricTrend {
    pub first: f64,
    pub last: f64,
    pub delta: f64,
    pub pct: f64,
    /// True if the series never moved in the "worse" direction between consecutive
    /// epochs. For quality: non-decreasing. For cost/latency: non-increasing.
    pub monotonic: bool,
}

fn trend(series: &[f64], higher_is_better: bool) -> MetricTrend {
    let first = series.first().copied().unwrap_or(0.0);
    let last = series.last().copied().unwrap_or(0.0);
    let delta = last - first;
    let pct = if first.abs() > f64::EPSILON {
        (delta / first.abs()) * 100.0
    } else {
        0.0
    };
    let mut monotonic = true;
    for w in series.windows(2) {
        let step = w[1] - w[0];
        if higher_is_better && step < -f64::EPSILON {
            monotonic = false;
            break;
        }
        if !higher_is_better && step > f64::EPSILON {
            monotonic = false;
            break;
        }
    }
    MetricTrend {
        first,
        last,
        delta,
        pct,
        monotonic,
    }
}

/// Trend summary across the whole run. Descriptive, not a single verdict.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CompoundingTrend {
    pub quality_keyword: MetricTrend,
    pub quality_recall: MetricTrend,
    pub cost_tokens: MetricTrend,
    pub cost_llm_calls: MetricTrend,
    pub latency_ms: MetricTrend,
    pub belief_growth: MetricTrend,
    pub skill_growth: MetricTrend,
}

/// Full compounding report: config, per-epoch curve, and first→last trends.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CompoundingReport {
    pub model: String,
    pub epochs: usize,
    pub task_count: usize,
    pub turns_per_epoch: usize,
    pub series: Vec<CompoundingEpoch>,
    pub trend: CompoundingTrend,
}

impl CompoundingReport {
    fn from_series(
        model: String,
        task_count: usize,
        turns_per_epoch: usize,
        series: Vec<CompoundingEpoch>,
    ) -> Self {
        let kw: Vec<f64> = series.iter().map(|e| e.avg_keyword_score).collect();
        let rc: Vec<f64> = series.iter().map(|e| e.avg_recall_score).collect();
        let tok: Vec<f64> = series.iter().map(|e| e.total_tokens as f64).collect();
        let calls: Vec<f64> = series.iter().map(|e| e.total_llm_calls as f64).collect();
        let lat: Vec<f64> = series.iter().map(|e| e.avg_latency_ms).collect();
        let bel: Vec<f64> = series.iter().map(|e| e.belief_count as f64).collect();
        let skl: Vec<f64> = series.iter().map(|e| e.skill_count as f64).collect();
        let trend = CompoundingTrend {
            quality_keyword: trend(&kw, true),
            quality_recall: trend(&rc, true),
            cost_tokens: trend(&tok, false),
            cost_llm_calls: trend(&calls, false),
            latency_ms: trend(&lat, false),
            belief_growth: trend(&bel, true),
            skill_growth: trend(&skl, true),
        };
        Self {
            model,
            epochs: series.len(),
            task_count,
            turns_per_epoch,
            series,
            trend,
        }
    }

    /// CSV with one row per epoch — the plottable curve.
    pub fn to_csv(&self) -> String {
        let mut out = String::from(
            "epoch,keyword,recall,cold,tokens,prompt_tokens,llm_calls,latency_ms,error_rate,duration_ms,beliefs,skills\n",
        );
        for e in &self.series {
            let prompt_tokens = e
                .total_prompt_tokens
                .map_or_else(String::new, |tokens| tokens.to_string());
            out.push_str(&format!(
                "{},{:.6},{:.6},{:.6},{},{},{},{:.3},{:.6},{},{},{}\n",
                e.epoch,
                e.avg_keyword_score,
                e.avg_recall_score,
                e.avg_cold_score,
                e.total_tokens,
                prompt_tokens,
                e.total_llm_calls,
                e.avg_latency_ms,
                e.error_rate,
                e.duration_ms,
                e.belief_count,
                e.skill_count,
            ));
        }
        out
    }

    /// Human-readable table + trend lines for stdout.
    pub fn render_table(&self) -> String {
        let mut s = String::new();
        s.push_str(&format!(
            "\nCompounding curve — {} epochs × {} tasks ({} turns/epoch), model {}\n",
            self.epochs, self.task_count, self.turns_per_epoch, self.model
        ));
        s.push_str("epoch  keyword  recall   tokens   calls  latency_ms  err   beliefs  skills\n");
        for e in &self.series {
            s.push_str(&format!(
                "{:>5}  {:>7.3}  {:>6.3}  {:>7}  {:>5}  {:>10.0}  {:>4.2}  {:>7}  {:>6}\n",
                e.epoch,
                e.avg_keyword_score,
                e.avg_recall_score,
                e.total_tokens,
                e.total_llm_calls,
                e.avg_latency_ms,
                e.error_rate,
                e.belief_count,
                e.skill_count,
            ));
        }
        let t = &self.trend;
        s.push_str("\nfirst → last (Δ, %, monotonic):\n");
        s.push_str(&format!(
            "  keyword : {:.3} → {:.3}  ({:+.3}, {:+.1}%)  monotonic_up={}\n",
            t.quality_keyword.first,
            t.quality_keyword.last,
            t.quality_keyword.delta,
            t.quality_keyword.pct,
            t.quality_keyword.monotonic
        ));
        s.push_str(&format!(
            "  recall  : {:.3} → {:.3}  ({:+.3}, {:+.1}%)  monotonic_up={}\n",
            t.quality_recall.first,
            t.quality_recall.last,
            t.quality_recall.delta,
            t.quality_recall.pct,
            t.quality_recall.monotonic
        ));
        s.push_str(&format!(
            "  tokens  : {:.0} → {:.0}  ({:+.0}, {:+.1}%)  monotonic_down={}\n",
            t.cost_tokens.first,
            t.cost_tokens.last,
            t.cost_tokens.delta,
            t.cost_tokens.pct,
            t.cost_tokens.monotonic
        ));
        s.push_str(&format!(
            "  calls   : {:.0} → {:.0}  ({:+.0}, {:+.1}%)  monotonic_down={}\n",
            t.cost_llm_calls.first,
            t.cost_llm_calls.last,
            t.cost_llm_calls.delta,
            t.cost_llm_calls.pct,
            t.cost_llm_calls.monotonic
        ));
        s.push_str(&format!(
            "  latency : {:.0} → {:.0}  ({:+.0}, {:+.1}%)  monotonic_down={}\n",
            t.latency_ms.first,
            t.latency_ms.last,
            t.latency_ms.delta,
            t.latency_ms.pct,
            t.latency_ms.monotonic
        ));
        s.push_str(&format!(
            "  beliefs : {:.0} → {:.0}   skills : {:.0} → {:.0}\n",
            t.belief_growth.first, t.belief_growth.last, t.skill_growth.first, t.skill_growth.last
        ));
        s
    }
}

/// Run `epochs` sequential passes over `tasks` on one persistent runner.
///
/// The runner is mutated in place across epochs, so accumulated beliefs, session
/// summaries, and skill reputation carry forward. Returns the full curve.
pub async fn run_compounding(
    runner: &mut HsmRunner,
    tasks: &[EvalTask],
    epochs: usize,
    model: String,
) -> CompoundingReport {
    let epochs = epochs.max(1);
    let turns_per_epoch: usize = tasks.iter().map(|t| t.turns.len()).sum();
    let mut series = Vec::with_capacity(epochs);

    for epoch in 1..=epochs {
        let m = runner.run(tasks).await;
        let snapshot = runner.export_memory_snapshot();
        series.push(CompoundingEpoch {
            epoch,
            avg_keyword_score: m.avg_keyword_score(),
            avg_recall_score: m.avg_recall_score(),
            avg_cold_score: m.avg_cold_score(),
            total_tokens: m.total_tokens(),
            total_prompt_tokens: Some(m.total_prompt_tokens()),
            total_llm_calls: m.total_llm_calls(),
            avg_latency_ms: m.avg_latency_ms(),
            error_rate: m.error_rate(),
            duration_ms: m.total_duration_ms,
            belief_count: snapshot.beliefs.len(),
            skill_count: snapshot.skills.len(),
        });
        tracing::info!(
            target: "hsm_eval",
            epoch,
            keyword = m.avg_keyword_score(),
            tokens = m.total_tokens(),
            beliefs = snapshot.beliefs.len(),
            "compounding epoch complete"
        );
    }

    CompoundingReport::from_series(model, tasks.len(), turns_per_epoch, series)
}

/// Run `epochs` sequential passes over `tasks` through a **real
/// [`EnhancedPersonalAgent`]** — the path that actually calls
/// `SkillBank::distill_from_experiences` (enhanced_agent.rs:1913).
///
/// Unlike [`run_compounding`] (which drives the eval [`HsmRunner`] whose skill
/// set is frozen at 14 seeds and never grows), this exercises the genuine
/// trace → experience → distillation → skill-bank flywheel. `skill_count` here
/// is `world.skill_bank.total_skills()`, so an increasing column is the first
/// direct evidence the compounding mechanism actually fires.
///
/// `total_tokens` / `total_llm_calls` are attributed per epoch by diffing
/// `agent.llm.usage_snapshot()` (real LLM round-trips and completion tokens
/// counted in `OllamaClient`, excluding degraded fallbacks). Prompt tokens are
/// reported only when every successful provider call supplied that usage.
pub async fn run_compounding_agent(
    agent: &mut EnhancedPersonalAgent,
    tasks: &[EvalTask],
    epochs: usize,
    model: String,
) -> CompoundingReport {
    let epochs = epochs.max(1);
    let turns_per_epoch: usize = tasks.iter().map(|t| t.turns.len()).sum();
    let mut series = Vec::with_capacity(epochs);

    for epoch in 1..=epochs {
        let mut kw_scores: Vec<f64> = Vec::new();
        let mut recall_scores: Vec<f64> = Vec::new();
        let mut cold_scores: Vec<f64> = Vec::new();
        let mut errors = 0usize;
        let mut total_turns = 0usize;
        let mut latency_sum_ms: u64 = 0;
        let epoch_start = Instant::now();
        let usage_before = agent.llm.detailed_usage_snapshot();

        for task in tasks {
            for turn in &task.turns {
                total_turns += 1;
                let msg = gateway::Message {
                    id: uuid::Uuid::new_v4().to_string(),
                    platform: gateway::Platform::Cli,
                    channel_id: "compounding".to_string(),
                    channel_name: None,
                    user_id: "eval".to_string(),
                    user_name: "Eval".to_string(),
                    content: turn.user.clone(),
                    timestamp: chrono::Utc::now(),
                    attachments: vec![],
                    reply_to: None,
                    thread_workspace_root: None,
                };
                let t0 = Instant::now();
                let result = agent.handle_message(msg).await;
                latency_sum_ms += t0.elapsed().as_millis() as u64;
                let score = match result {
                    Ok(resp) => super::metrics::score_keywords(&resp, &turn.expected_keywords),
                    Err(e) => {
                        tracing::warn!(target: "hsm_eval", epoch, error = %e, "agent turn failed");
                        errors += 1;
                        0.0
                    }
                };
                kw_scores.push(score);
                if turn.requires_recall {
                    recall_scores.push(score);
                } else {
                    cold_scores.push(score);
                }
            }
        }

        let mean = |v: &[f64]| {
            if v.is_empty() {
                0.0
            } else {
                v.iter().sum::<f64>() / v.len() as f64
            }
        };
        let avg_latency_ms = if total_turns > 0 {
            latency_sum_ms as f64 / total_turns as f64
        } else {
            0.0
        };
        let usage_after = agent.llm.detailed_usage_snapshot();
        let epoch_calls = usage_after.calls.saturating_sub(usage_before.calls);
        let epoch_tokens = usage_after
            .completion_tokens
            .saturating_sub(usage_before.completion_tokens);
        let unknown_prompt_calls = usage_after
            .prompt_unknown_calls
            .saturating_sub(usage_before.prompt_unknown_calls);
        let epoch_prompt_tokens = if unknown_prompt_calls == 0 {
            Some(
                usage_after
                    .prompt_tokens
                    .saturating_sub(usage_before.prompt_tokens) as usize,
            )
        } else {
            None
        };
        series.push(CompoundingEpoch {
            epoch,
            avg_keyword_score: mean(&kw_scores),
            avg_recall_score: mean(&recall_scores),
            avg_cold_score: mean(&cold_scores),
            total_tokens: epoch_tokens as usize,
            total_prompt_tokens: epoch_prompt_tokens,
            total_llm_calls: epoch_calls as u32,
            avg_latency_ms,
            error_rate: if total_turns > 0 {
                errors as f64 / total_turns as f64
            } else {
                0.0
            },
            duration_ms: epoch_start.elapsed().as_millis() as u64,
            belief_count: agent.world.beliefs.len(),
            skill_count: agent.world.skill_bank.total_skills(),
        });
        tracing::info!(
            target: "hsm_eval",
            epoch,
            keyword = mean(&kw_scores),
            experiences = agent.world.experiences.len(),
            skills = agent.world.skill_bank.total_skills(),
            skills_distilled = agent.agent_metrics.skills_distilled,
            beliefs = agent.world.beliefs.len(),
            "compounding-agent epoch complete"
        );
    }

    CompoundingReport::from_series(model, tasks.len(), turns_per_epoch, series)
}
