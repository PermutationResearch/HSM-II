//! AutoContext Agent Loop — Competitor → Analyst → Coach → Curator
//!
//! Orchestrates the closed-loop learning cycle:
//!   1. **Competitor**: Generates or mutates strategies for a scenario
//!   2. **Analyst**: Evaluates strategies, scores runs, produces feedback
//!   3. **Coach**: Refines top strategies based on analysis
//!   4. **Curator**: Persists validated playbooks & hints, prunes the weak
//!
//! Each `tick()` advances one generation for a given scenario.

use std::collections::HashMap;
use tokio::time::Instant;
use tracing::{debug, info, warn};

use crate::ollama_client::OllamaClient;
use crate::tools::ToolRegistry;

use super::harness::PlaybookHarness;
use super::storage::AutoContextStore;
use super::validation::{ValidationPipeline, ValidationResult};
use super::{
    current_timestamp, finite_unit_or, Generation, Hint, KnowledgeBase, Playbook, RunRecord, Step,
    Strategy, StrategySource,
};

fn preview_chars(text: &str, max_chars: usize) -> String {
    text.chars().take(max_chars).collect()
}

/// Merge a freshly re-validated playbook `candidate` (a fresh `Playbook::new`: quality_score,
/// steps, description, validation_stage and last_validated from THIS validation pass, but
/// success_count 0, created_at now, and no tags/related_skill_ids) with the accumulated stats
/// of the `existing` stored entry it is about to replace. `upsert_playbook` replaces the stored
/// row wholesale, so without this every re-validation would reset success_count to 1 and lose
/// created_at/tags/related_skill_ids (review finding).
fn carry_forward_playbook_stats(mut candidate: Playbook, existing: &Playbook) -> Playbook {
    candidate.id = existing.id.clone();
    candidate.success_count = existing.success_count + 1;
    candidate.failure_count = existing.failure_count;
    candidate.created_at = existing.created_at;
    candidate.tags = existing.tags.clone();
    candidate.related_skill_ids = existing.related_skill_ids.clone();
    candidate
}

/// `success_threshold` above which the (expensive, multi-scenario) Staged
/// validation stage is enabled in `AutoContextLoop::new`. This piggybacks on
/// the scoring threshold instead of adding a second config knob; with the
/// shipped `LoopConfig` default (`success_threshold = 0.65`), Staged
/// validation is off by default.
const STAGED_VALIDATION_SUCCESS_THRESHOLD: f64 = 0.7;

// ── Configuration ───────────────────────────────────────────────────────────

/// Configuration for the autocontext loop.
#[derive(Clone, Debug)]
pub struct LoopConfig {
    /// Maximum strategies generated per generation
    pub strategies_per_gen: usize,
    /// Minimum composite score to consider a run successful
    pub success_threshold: f64,
    /// Number of top strategies to refine (Coach phase)
    pub top_k_for_coaching: usize,
    /// Enable LLM-powered strategy generation (vs template-only)
    pub llm_strategy_gen: bool,
    /// Hint confidence threshold for promotion
    pub hint_confidence_threshold: f64,
    /// Max playbooks to keep per scenario pattern
    pub max_playbooks_per_scenario: usize,
    /// Max hints to keep per trigger pattern (curator_phase prunes past this
    /// on every tick; without a cap, hints.json grows every generation since
    /// hints are never deduplicated, which eventually trips storage's
    /// MAX_KB_JSON_BYTES and makes every subsequent save() fail).
    pub max_hints_per_scenario: usize,
}

impl Default for LoopConfig {
    fn default() -> Self {
        Self {
            strategies_per_gen: 4,
            success_threshold: 0.65,
            top_k_for_coaching: 2,
            llm_strategy_gen: true,
            hint_confidence_threshold: 0.5,
            max_playbooks_per_scenario: 5,
            max_hints_per_scenario: 50,
        }
    }
}

// ── Context retrieved for a scenario ────────────────────────────────────────

/// Context retrieved from the knowledge base for a scenario.
#[derive(Clone, Debug, Default)]
pub struct RetrievedContext {
    pub playbooks: Vec<Playbook>,
    pub hints: Vec<Hint>,
    pub scenario: String,
}

// ── Loop result ─────────────────────────────────────────────────────────────

/// Result of one generation tick.
#[derive(Clone, Debug)]
pub struct LoopResult {
    pub generation_id: u64,
    pub scenario: String,
    pub strategies_generated: usize,
    pub strategies_evaluated: usize,
    pub best_score: f64,
    pub playbooks_created: usize,
    pub playbooks_updated: usize,
    pub hints_created: usize,
    pub validated: bool,
    pub duration_ms: u64,
}

// ── The Loop ────────────────────────────────────────────────────────────────

/// Orchestrates the Competitor → Analyst → Coach → Curator cycle.
pub struct AutoContextLoop {
    pub config: LoopConfig,
    pub knowledge_base: KnowledgeBase,
    pub store: AutoContextStore,
    pub harness: PlaybookHarness,
    pub validation: ValidationPipeline,
    pub generation_counter: u64,
    /// Best score of the most recently completed generation, used to decide
    /// whether the next generation actually improved on it (see `tick`).
    last_best_score: Option<f64>,
}

impl AutoContextLoop {
    pub fn new(store: AutoContextStore, config: LoopConfig) -> Self {
        let validation = if config.success_threshold > STAGED_VALIDATION_SUCCESS_THRESHOLD {
            ValidationPipeline::full_pipeline()
        } else {
            ValidationPipeline::default_pipeline()
        };

        Self {
            config,
            knowledge_base: KnowledgeBase::new(),
            store,
            harness: PlaybookHarness::new(),
            validation,
            generation_counter: 0,
            last_best_score: None,
        }
    }

    /// Load knowledge base from disk.
    pub async fn load(&mut self) -> anyhow::Result<()> {
        self.knowledge_base = self.store.load().await?;
        let generations = self.store.load_generations().await?;
        self.generation_counter = generations.last().map(|g| g.id + 1).unwrap_or(0);
        self.last_best_score = generations.last().map(|g| g.best_score);
        info!(
            "AutoContext loaded: {} playbooks, {} hints, gen #{}",
            self.knowledge_base.playbooks.len(),
            self.knowledge_base.hints.len(),
            self.generation_counter
        );
        Ok(())
    }

    /// Save knowledge base to disk.
    pub async fn save(&self) -> anyhow::Result<()> {
        self.store.save(&self.knowledge_base).await
    }

    /// Retrieve context for a scenario (playbooks + hints).
    pub fn retrieve_context(&self, scenario: &str) -> RetrievedContext {
        RetrievedContext {
            playbooks: self
                .knowledge_base
                .find_playbooks(scenario, 5)
                .into_iter()
                .cloned()
                .collect(),
            hints: self
                .knowledge_base
                .find_hints(scenario, 10)
                .into_iter()
                .cloned()
                .collect(),
            scenario: scenario.to_string(),
        }
    }

    /// Run one full generation: Competitor → Analyst → Coach → Curator.
    pub async fn tick(
        &mut self,
        scenario: &str,
        tool_registry: &mut ToolRegistry,
        llm: &OllamaClient,
    ) -> anyhow::Result<LoopResult> {
        let start = Instant::now();
        let gen_id = self.generation_counter;
        self.generation_counter += 1;
        let mut generation = Generation::new(gen_id, scenario);

        info!("AutoContext gen #{}: scenario='{}'", gen_id, scenario);

        // ── Phase 1: COMPETITOR — generate strategies ───────────────────
        let context = self.retrieve_context(scenario);
        let strategies = self.competitor_phase(scenario, &context, llm).await;
        let strat_count = strategies.len();
        info!("  Competitor: {} strategies generated", strat_count);

        // ── Phase 2: ANALYST — evaluate each strategy ───────────────────
        let mut run_records = Vec::new();
        for strategy in &strategies {
            let record = self
                .analyst_phase(strategy, scenario, tool_registry, llm)
                .await;
            run_records.push(record);
        }

        // Sort by composite score (best first)
        run_records.sort_by(|a, b| {
            finite_unit_or(b.composite_score, 0.0)
                .total_cmp(&finite_unit_or(a.composite_score, 0.0))
        });

        let best_score = run_records
            .first()
            .map(|r| finite_unit_or(r.composite_score, 0.0))
            .unwrap_or(0.0);
        let evaluated_count = run_records.len();
        info!(
            "  Analyst: {} runs evaluated, best={:.3}",
            evaluated_count, best_score
        );

        // ── Phase 3: COACH — refine top strategies ──────────────────────
        let top_runs: Vec<&RunRecord> = run_records
            .iter()
            .take(self.config.top_k_for_coaching)
            .collect();

        let coached_strategies = self.coach_phase(&top_runs, scenario, llm).await;
        info!("  Coach: {} refined strategies", coached_strategies.len());

        // Evaluate coached strategies too
        for coached in &coached_strategies {
            let record = self
                .analyst_phase(coached, scenario, tool_registry, llm)
                .await;
            run_records.push(record);
        }

        // Re-sort after adding coached results
        run_records.sort_by(|a, b| {
            finite_unit_or(b.composite_score, 0.0)
                .total_cmp(&finite_unit_or(a.composite_score, 0.0))
        });

        let best_score = run_records
            .first()
            .map(|r| finite_unit_or(r.composite_score, 0.0))
            .unwrap_or(0.0);
        generation.best_score = best_score;
        generation.run_records = run_records;

        // ── Phase 4: CURATOR — persist validated playbooks & hints ──────
        let (playbooks_created, playbooks_updated, hints_created, validated) = self
            .curator_phase(&mut generation, tool_registry, llm)
            .await;

        generation.playbooks_affected = playbooks_created + playbooks_updated;
        generation.hints_affected = hints_created;
        generation.completed_at = Some(current_timestamp());
        // `improved` means "improved on the previous generation": compare
        // against the last generation's best score, not a static threshold.
        // With no prior generation to compare against, fall back to the
        // success threshold so the very first generation can still be
        // marked improved.
        generation.improved = match self.last_best_score {
            Some(prev_best) => best_score > prev_best,
            None => best_score > self.config.success_threshold,
        };
        self.last_best_score = Some(best_score);

        // Save generation record
        self.store.save_generation(&generation).await?;
        self.save().await?;

        let duration_ms = start.elapsed().as_millis() as u64;
        info!(
            "  AutoContext gen #{} complete: best={:.3}, pb_new={}, pb_upd={}, hints={}, took={}ms",
            gen_id, best_score, playbooks_created, playbooks_updated, hints_created, duration_ms
        );

        Ok(LoopResult {
            generation_id: gen_id,
            scenario: scenario.to_string(),
            strategies_generated: strat_count + coached_strategies.len(),
            strategies_evaluated: generation.run_records.len(),
            best_score,
            playbooks_created,
            playbooks_updated,
            hints_created,
            validated,
            duration_ms,
        })
    }

    // ═════════════════════════════════════════════════════════════════════════
    // Phase Implementations
    // ═════════════════════════════════════════════════════════════════════════

    /// COMPETITOR: Generate candidate strategies for a scenario.
    async fn competitor_phase(
        &self,
        scenario: &str,
        context: &RetrievedContext,
        llm: &OllamaClient,
    ) -> Vec<Strategy> {
        let mut strategies = Vec::new();

        // Strategy 1: Mutate existing playbooks
        for pb in context.playbooks.iter().take(2) {
            strategies.push(self.mutate_playbook(pb));
        }

        // Strategy 2: LLM-generated strategies
        if self.config.llm_strategy_gen {
            if let Some(llm_strat) = self.generate_strategy_via_llm(scenario, context, llm).await {
                strategies.push(llm_strat);
            }
        }

        // Strategy 3: Crossover of top two playbooks
        if context.playbooks.len() >= 2 {
            strategies.push(self.crossover(&context.playbooks[0], &context.playbooks[1]));
        }

        // Strategy 4: Fresh proposal (simple template)
        strategies.push(self.fresh_proposal(scenario));

        // `strategies_per_gen` is a ceiling (see LoopConfig doc comment), not
        // a floor: fresh_proposal(scenario) is a pure function of `scenario`
        // alone, so padding further with more copies here only produced
        // byte-identical strategies (only the UUID id differed), each still
        // independently executed and scored by the Analyst for no added
        // diversity. It's fine to end a generation with fewer strategies
        // than the configured maximum.
        strategies.truncate(self.config.strategies_per_gen);
        strategies
    }

    /// ANALYST: Execute and evaluate a single strategy.
    async fn analyst_phase(
        &self,
        strategy: &Strategy,
        scenario: &str,
        tool_registry: &mut ToolRegistry,
        llm: &OllamaClient,
    ) -> RunRecord {
        let start = Instant::now();
        let mut record = RunRecord::new(strategy.clone());

        // Build a temporary playbook to execute via harness
        let temp_pb = Playbook::new(&strategy.description, &strategy.description, scenario)
            .with_steps(strategy.steps.clone());

        // Execute through harness
        let mut context = HashMap::new();
        context.insert("query".to_string(), scenario.to_string());

        let result = self
            .harness
            .execute(&temp_pb, tool_registry, llm, &context)
            .await;
        record.artifacts = result.artifacts;
        record.duration_ms = start.elapsed().as_millis() as u64;

        // Score dimensions
        let completion_score = result.steps_completed as f64 / result.steps_total.max(1) as f64;
        let success_score = if result.success { 1.0 } else { 0.0 };
        let speed_score = (1.0 - (record.duration_ms as f64 / 30_000.0).min(1.0)).max(0.0);

        record
            .scores
            .insert("completion".to_string(), completion_score);
        record.scores.insert("success".to_string(), success_score);
        record.scores.insert("speed".to_string(), speed_score);

        // Composite: weighted average
        record.composite_score = completion_score * 0.4 + success_score * 0.4 + speed_score * 0.2;

        // Generate feedback via LLM
        record.feedback = self.generate_feedback(&record, llm).await;

        debug!(
            "  Analyst: '{}' → score={:.3} (completion={:.2}, success={:.2}, speed={:.2})",
            strategy.description,
            record.composite_score,
            completion_score,
            success_score,
            speed_score
        );

        record
    }

    /// COACH: Refine the top strategies based on analyst feedback.
    async fn coach_phase(
        &self,
        top_runs: &[&RunRecord],
        scenario: &str,
        llm: &OllamaClient,
    ) -> Vec<Strategy> {
        let mut coached = Vec::new();

        for run in top_runs {
            if run.composite_score < 0.3 {
                continue; // Not worth coaching
            }

            let prompt = format!(
                "You are an expert strategy coach. Refine this approach based on the feedback.\n\n\
                 Scenario: {}\n\
                 Strategy: {}\n\
                 Score: {:.2}\n\
                 Feedback: {}\n\n\
                 Provide ONLY an improved step-by-step plan. Each line should be one step.\n\
                 Format: STEP_NUMBER. DESCRIPTION (tool:TOOL_NAME if applicable)\n\
                 Keep it to 2-5 steps.",
                scenario, run.strategy.description, run.composite_score, run.feedback,
            );

            let result = llm.generate(&prompt).await;
            if result.timed_out || result.text.trim().is_empty() {
                continue;
            }

            let steps = self.parse_steps_from_llm(&result.text);
            if !steps.is_empty() {
                // Strip an existing "Coached: " prefix first so coaching the
                // same lineage repeatedly doesn't nest ("Coached: Coached:
                // ..."), for the same reason mutate_playbook strips
                // "Mutated: " -- an unbounded prefix defeats the name-based
                // upsert lookup in curator_phase.
                let base_desc = run
                    .strategy
                    .description
                    .strip_prefix("Coached: ")
                    .unwrap_or(&run.strategy.description);
                coached.push(
                    Strategy::new(
                        format!("Coached: {}", base_desc),
                        steps,
                        StrategySource::Coached {
                            original_id: run.strategy.id.clone(),
                        },
                    )
                    .with_parents(vec![run.strategy.id.clone()]),
                );
            }
        }

        coached
    }

    /// CURATOR: Validate and persist top strategies as playbooks + hints.
    async fn curator_phase(
        &mut self,
        generation: &mut Generation,
        tool_registry: &mut ToolRegistry,
        llm: &OllamaClient,
    ) -> (usize, usize, usize, bool) {
        let mut playbooks_created = 0usize;
        let mut playbooks_updated = 0usize;
        let mut hints_created = 0usize;
        let mut any_validated = false;

        let scenario = generation.scenario.clone();
        let gen_id = generation.id;

        // Identify winning runs
        let winners: Vec<RunRecord> = generation
            .run_records
            .iter()
            .filter(|r| {
                finite_unit_or(r.composite_score, 0.0)
                    >= finite_unit_or(self.config.success_threshold, 1.0)
            })
            .cloned()
            .collect();

        for winner in &winners {
            // Build a playbook candidate
            let mut pb = Playbook::new(
                &winner.strategy.description,
                format!(
                    "Auto-generated from gen #{} score {:.3}",
                    gen_id, winner.composite_score
                ),
                &scenario,
            )
            .with_steps(winner.strategy.steps.clone());
            pb.quality_score = finite_unit_or(winner.composite_score, 0.0);
            pb.origin_generation = gen_id;

            // Validate through pipeline
            let vr: ValidationResult = self.validation.validate(&pb, tool_registry, llm).await;
            if vr.passed {
                pb.validation_stage = vr.stage_reached;
                pb.last_validated = current_timestamp();

                // Check if this updates an existing playbook or creates a new one. `pb` is a
                // fresh Playbook::new (success_count 0, created_at now, no tags/related
                // skills), and upsert_playbook replaces the stored row wholesale, so on an
                // update we must carry the existing row's accumulated stats forward instead
                // of wiping them on every re-validation.
                let existing = self
                    .knowledge_base
                    .playbooks
                    .iter()
                    .find(|p| p.scenario_pattern == scenario && p.name == pb.name)
                    .cloned();

                if let Some(existing) = existing {
                    pb = carry_forward_playbook_stats(pb, &existing);
                    self.knowledge_base.upsert_playbook(pb);
                    playbooks_updated += 1;
                } else {
                    pb.success_count = 1;
                    self.knowledge_base.upsert_playbook(pb);
                    playbooks_created += 1;
                }
                any_validated = true;
            } else if vr.rollback_needed {
                warn!(
                    "Playbook '{}' failed staged validation; discarding the candidate",
                    winner.strategy.description
                );
                // The candidate playbook was never persisted to the
                // knowledge base, so there is nothing to roll back -- just
                // drop it here.
            }
        }

        // Extract hints from ALL runs (even failures have lessons)
        for run in &generation.run_records {
            if let Some(hint) = self.extract_hint(run, &scenario) {
                if finite_unit_or(hint.confidence, 0.0)
                    >= finite_unit_or(self.config.hint_confidence_threshold, 1.0)
                {
                    self.knowledge_base.upsert_hint(hint);
                    hints_created += 1;
                }
            }
        }

        // Prune: keep only top N playbooks / hints per scenario. Hints get a
        // fresh UUID every generation and are never deduplicated, so without
        // this the knowledge base grows every tick until hints.json exceeds
        // storage's MAX_KB_JSON_BYTES and every subsequent save() starts
        // failing.
        self.prune_playbooks(&scenario);
        self.prune_hints(&scenario);

        // Update KB stats
        self.knowledge_base.total_generations = gen_id + 1;
        self.knowledge_base.total_runs += generation.run_records.len() as u64;
        self.knowledge_base.last_updated = current_timestamp();

        (
            playbooks_created,
            playbooks_updated,
            hints_created,
            any_validated,
        )
    }

    // ═════════════════════════════════════════════════════════════════════════
    // Strategy Generation Helpers
    // ═════════════════════════════════════════════════════════════════════════

    /// Mutate an existing playbook into a new strategy.
    fn mutate_playbook(&self, playbook: &Playbook) -> Strategy {
        let mut steps = playbook.steps.clone();

        // Mutation: deterministically swap the first step with the middle
        // step (no parameter mutation is implemented). Mutating the same
        // playbook always produces this same swap.
        if steps.len() >= 2 {
            let i = steps.len() / 2;
            steps.swap(0, i);
        }

        // Strip any existing "Mutated: " prefix before re-adding it so
        // repeated mutation converges to a stable "Mutated: <base name>"
        // instead of nesting ("Mutated: Mutated: ..."), which otherwise
        // stops the name-based upsert lookup in curator_phase from ever
        // matching this lineage back to itself.
        let base_name = playbook
            .name
            .strip_prefix("Mutated: ")
            .unwrap_or(&playbook.name);

        Strategy::new(
            format!("Mutated: {}", base_name),
            steps,
            StrategySource::Mutated {
                parent_playbook_id: playbook.id.clone(),
            },
        )
        .with_parents(vec![playbook.id.clone()])
    }

    /// Crossover two playbooks by interleaving steps.
    fn crossover(&self, a: &Playbook, b: &Playbook) -> Strategy {
        let mut steps = Vec::new();
        let max_len = a.steps.len().max(b.steps.len());

        for i in 0..max_len {
            if i % 2 == 0 {
                if let Some(step) = a.steps.get(i) {
                    let mut s = step.clone();
                    s.index = steps.len();
                    steps.push(s);
                }
            } else if let Some(step) = b.steps.get(i) {
                let mut s = step.clone();
                s.index = steps.len();
                steps.push(s);
            }
        }

        Strategy::new(
            format!("Crossover: {} × {}", a.name, b.name),
            steps,
            StrategySource::Crossover {
                parent_ids: vec![a.id.clone(), b.id.clone()],
            },
        )
        .with_parents(vec![a.id.clone(), b.id.clone()])
    }

    /// Generate a strategy from scratch via LLM.
    async fn generate_strategy_via_llm(
        &self,
        scenario: &str,
        context: &RetrievedContext,
        llm: &OllamaClient,
    ) -> Option<Strategy> {
        let hint_text = context
            .hints
            .iter()
            .take(3)
            .map(|h| format!("- {}", h.content))
            .collect::<Vec<_>>()
            .join("\n");

        // This is a fixed baseline list, not read from ToolRegistry (this fn
        // has no registry handle), so it can drift from what is actually
        // registered at runtime: a name it lists may not be registered
        // (parse_steps_from_llm's tool step then simply fails at execution),
        // and a registered tool it omits will never be suggested here. Keep
        // it in sync by hand with the tool names parse_steps_from_llm knows
        // how to build parameters for.
        let prompt = format!(
            "Generate a step-by-step strategy to accomplish this task.\n\n\
             Scenario: {}\n\
             {}\n\
             Available tools: web_search, grep, read_file, write_file, bash, list_directory\n\n\
             Provide ONLY steps, one per line.\n\
             Format: STEP_NUMBER. DESCRIPTION (tool:TOOL_NAME if applicable)\n\
             Keep it to 2-5 steps.",
            scenario,
            if hint_text.is_empty() {
                String::new()
            } else {
                format!("Hints from past experience:\n{}\n", hint_text)
            }
        );

        let result = llm.generate(&prompt).await;
        if result.timed_out || result.text.trim().is_empty() {
            return None;
        }

        let steps = self.parse_steps_from_llm(&result.text);
        if steps.is_empty() {
            return None;
        }

        Some(Strategy::new(
            format!("LLM-generated for: {}", scenario),
            steps,
            StrategySource::Proposed,
        ))
    }

    /// Create a simple template-based strategy.
    fn fresh_proposal(&self, scenario: &str) -> Strategy {
        let steps = vec![
            Step::llm_step(
                0,
                "Analyze the scenario",
                format!(
                    "Analyze this scenario and break it into sub-tasks: {}",
                    scenario
                ),
                "analysis produced",
            ),
            Step::llm_step(
                1,
                "Generate solution",
                format!(
                    "Based on the analysis, provide a solution for: {}",
                    scenario
                ),
                "solution produced",
            ),
        ];

        Strategy::new(
            format!("Fresh proposal: {}", scenario),
            steps,
            StrategySource::Proposed,
        )
    }

    // ═════════════════════════════════════════════════════════════════════════
    // Analysis & Feedback Helpers
    // ═════════════════════════════════════════════════════════════════════════

    /// Generate analyst feedback for a run.
    async fn generate_feedback(&self, record: &RunRecord, llm: &OllamaClient) -> String {
        let artifact_summary: String = record
            .artifacts
            .iter()
            .take(3)
            .map(|a| {
                let preview = preview_chars(&a.content, 100);
                format!("[{}] {}", a.step_index, preview)
            })
            .collect::<Vec<_>>()
            .join("\n");

        let prompt = format!(
            "Briefly evaluate this strategy execution (1-2 sentences).\n\
             Strategy: {}\n\
             Score: {:.2}\n\
             Steps completed: {}\n\
             Artifacts:\n{}\n\
             What worked? What could improve?",
            record.strategy.description,
            record.composite_score,
            record.artifacts.len(),
            artifact_summary,
        );

        let result = llm.generate(&prompt).await;
        if result.timed_out {
            format!(
                "Score: {:.2}. {} artifacts collected.",
                record.composite_score,
                record.artifacts.len()
            )
        } else {
            result.text.lines().take(3).collect::<Vec<_>>().join(" ")
        }
    }

    /// Extract a hint from a run record.
    fn extract_hint(&self, run: &RunRecord, scenario: &str) -> Option<Hint> {
        // Only extract hints from runs with meaningful feedback
        if run.feedback.is_empty() || run.feedback.len() < 10 {
            return None;
        }

        let composite_score = finite_unit_or(run.composite_score, 0.0);
        let success_threshold = finite_unit_or(self.config.success_threshold, 1.0);
        let confidence = if composite_score > success_threshold {
            0.7 + (composite_score - success_threshold) * 0.5
        } else {
            // Failure hints are less confident but still useful. Scale
            // relative to success_threshold (rather than a fixed 0.3 + x*0.3,
            // which topped out at 0.3 + success_threshold*0.3 -- below the
            // 0.5 default hint_confidence_threshold under the shipped
            // defaults, so a near-miss failure could never actually clear
            // the gate applied in curator_phase) so a composite score right
            // at the threshold can still reach hint_confidence_threshold.
            let hint_gate = finite_unit_or(self.config.hint_confidence_threshold, 0.5);
            let ratio = if success_threshold > 0.0 {
                (composite_score / success_threshold).min(1.0)
            } else {
                1.0
            };
            hint_gate * ratio
        };

        Some(Hint::new(&run.feedback, scenario, confidence.min(1.0)))
    }

    /// Parse step descriptions from LLM output.
    fn parse_steps_from_llm(&self, text: &str) -> Vec<Step> {
        let mut steps = Vec::new();

        for line in text.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }

            // Try to match "N. Description (tool:TOOL_NAME)"
            let (desc, tool_name) = if let Some(paren_idx) = trimmed.rfind("(tool:") {
                let desc = trimmed[..paren_idx].trim();
                let tool_part = &trimmed[paren_idx + 6..];
                let tool = tool_part.trim_end_matches(')').trim();
                (desc.to_string(), Some(tool.to_string()))
            } else {
                (trimmed.to_string(), None)
            };

            // Strip leading number + period
            let desc = desc
                .trim_start_matches(|c: char| c.is_ascii_digit() || c == '.' || c == ' ')
                .to_string();

            if desc.is_empty() {
                continue;
            }

            let idx = steps.len();
            if let Some(tool) = tool_name {
                // Map the parsed description onto the parameter name each
                // tool's schema actually reads (see src/tools/shell_tools.rs
                // and src/tools/system_tools.rs), instead of always sending
                // `{"query": desc}` -- which only web_search reads. grep
                // reads `pattern` (with `path` defaulting to "."), bash
                // reads `command`, and the path-taking file tools read
                // `path`. Unknown tool names keep the previous `query`
                // fallback.
                let params = match tool.as_str() {
                    "grep" => serde_json::json!({"pattern": desc.clone(), "path": "."}),
                    "bash" => serde_json::json!({"command": desc.clone()}),
                    "read_file" | "write_file" | "write" | "list_directory" | "file_info" => {
                        serde_json::json!({"path": desc.clone()})
                    }
                    _ => serde_json::json!({"query": desc.clone()}),
                };
                steps.push(Step::tool_step(
                    idx,
                    &desc,
                    &tool,
                    params,
                    "output produced",
                ));
            } else {
                steps.push(Step::llm_step(
                    idx,
                    &desc,
                    format!("Execute: {}", desc),
                    "output produced",
                ));
            }
        }

        steps
    }

    /// Prune playbooks keeping only top N per scenario.
    fn prune_playbooks(&mut self, scenario: &str) {
        let max = self.config.max_playbooks_per_scenario;

        // Separate matching and non-matching
        let (mut matching, other): (Vec<Playbook>, Vec<Playbook>) = self
            .knowledge_base
            .playbooks
            .drain(..)
            .partition(|p| p.scenario_pattern == *scenario);

        // Sort matching by quality (best first)
        matching.sort_by(|a, b| {
            finite_unit_or(b.quality_score, 0.0).total_cmp(&finite_unit_or(a.quality_score, 0.0))
        });

        // Keep top N
        matching.truncate(max);

        // Recombine
        self.knowledge_base.playbooks = other;
        self.knowledge_base.playbooks.extend(matching);
    }

    /// Prune hints keeping only top N per trigger pattern. Mirrors
    /// `prune_playbooks`: hints are never deduplicated (each extracted hint
    /// gets a fresh UUID even when the content repeats), so without this cap
    /// hints.json grows without bound.
    fn prune_hints(&mut self, scenario: &str) {
        let max = self.config.max_hints_per_scenario;

        // Separate matching and non-matching
        let (mut matching, other): (Vec<Hint>, Vec<Hint>) = self
            .knowledge_base
            .hints
            .drain(..)
            .partition(|h| h.trigger_pattern == *scenario);

        // Sort matching by confidence (best first)
        matching.sort_by(|a, b| {
            finite_unit_or(b.confidence, 0.0).total_cmp(&finite_unit_or(a.confidence, 0.0))
        });

        // Keep top N
        matching.truncate(max);

        // Recombine
        self.knowledge_base.hints = other;
        self.knowledge_base.hints.extend(matching);
    }
}

// ── Tests ────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_loop_config_defaults() {
        let cfg = LoopConfig::default();
        assert_eq!(cfg.strategies_per_gen, 4);
        assert_eq!(cfg.top_k_for_coaching, 2);
        assert!(cfg.llm_strategy_gen);
    }

    #[test]
    fn test_retrieve_context_empty() {
        let store = AutoContextStore::new("/tmp/test_ac_loop");
        let acl = AutoContextLoop::new(store, LoopConfig::default());
        let ctx = acl.retrieve_context("anything");
        assert!(ctx.playbooks.is_empty());
        assert!(ctx.hints.is_empty());
    }

    #[test]
    fn test_retrieve_context_with_data() {
        let store = AutoContextStore::new("/tmp/test_ac_loop2");
        let mut acl = AutoContextLoop::new(store, LoopConfig::default());

        acl.knowledge_base
            .upsert_playbook(Playbook::new("Search", "desc", "web search"));
        acl.knowledge_base
            .upsert_hint(Hint::new("Use grep first", "code search", 0.8));

        let ctx = acl.retrieve_context("search the web");
        assert_eq!(ctx.playbooks.len(), 1);
    }

    #[test]
    fn test_fresh_proposal() {
        let store = AutoContextStore::new("/tmp/test_ac_loop3");
        let acl = AutoContextLoop::new(store, LoopConfig::default());
        let strat = acl.fresh_proposal("find bugs in code");
        assert_eq!(strat.steps.len(), 2);
        assert!(strat.description.contains("find bugs"));
    }

    #[test]
    fn test_mutate_playbook() {
        let store = AutoContextStore::new("/tmp/test_ac_loop4");
        let acl = AutoContextLoop::new(store, LoopConfig::default());
        let pb = Playbook::new("Test", "desc", "pattern").with_steps(vec![
            Step::llm_step(0, "step A", "prompt A", "ok"),
            Step::llm_step(1, "step B", "prompt B", "ok"),
        ]);
        let strat = acl.mutate_playbook(&pb);
        assert_eq!(strat.steps.len(), 2);
        assert!(matches!(strat.source, StrategySource::Mutated { .. }));
    }

    #[test]
    fn test_crossover() {
        let store = AutoContextStore::new("/tmp/test_ac_loop5");
        let acl = AutoContextLoop::new(store, LoopConfig::default());
        let a = Playbook::new("A", "desc", "pattern").with_steps(vec![
            Step::llm_step(0, "A0", "prompt", "ok"),
            Step::llm_step(1, "A1", "prompt", "ok"),
        ]);
        let b = Playbook::new("B", "desc", "pattern").with_steps(vec![
            Step::llm_step(0, "B0", "prompt", "ok"),
            Step::llm_step(1, "B1", "prompt", "ok"),
        ]);
        let strat = acl.crossover(&a, &b);
        assert_eq!(strat.steps.len(), 2); // interleaved: A0, B1
        assert!(matches!(strat.source, StrategySource::Crossover { .. }));
    }

    #[test]
    fn test_parse_steps_from_llm() {
        let store = AutoContextStore::new("/tmp/test_ac_loop6");
        let acl = AutoContextLoop::new(store, LoopConfig::default());

        let text = "1. Search the web for Rust news (tool:web_search)\n\
                     2. Summarize the findings\n\
                     3. Save results to file (tool:write_file)";

        let steps = acl.parse_steps_from_llm(text);
        assert_eq!(steps.len(), 3);
        assert_eq!(steps[0].tool_name, Some("web_search".to_string()));
        assert!(steps[1].tool_name.is_none());
        assert_eq!(steps[2].tool_name, Some("write_file".to_string()));
    }

    #[test]
    fn test_extract_hint() {
        let store = AutoContextStore::new("/tmp/test_ac_loop7");
        let acl = AutoContextLoop::new(store, LoopConfig::default());

        let mut run = RunRecord::new(Strategy::new("test", vec![], StrategySource::Proposed));
        run.composite_score = 0.8;
        run.feedback = "Search worked well but summarization was too verbose".to_string();

        let hint = acl.extract_hint(&run, "web search");
        assert!(hint.is_some());
        let hint = hint.unwrap();
        assert!(hint.confidence > 0.5);
        assert!(hint.content.contains("summarization"));
    }

    #[test]
    fn test_prune_playbooks() {
        let store = AutoContextStore::new("/tmp/test_ac_loop8");
        let mut acl = AutoContextLoop::new(store, LoopConfig::default());
        acl.config.max_playbooks_per_scenario = 2;

        for i in 0..5 {
            let mut pb = Playbook::new(format!("PB{}", i), "desc", "pattern");
            pb.quality_score = i as f64 / 10.0;
            acl.knowledge_base.upsert_playbook(pb);
        }

        acl.prune_playbooks("pattern");
        let matching: Vec<_> = acl
            .knowledge_base
            .playbooks
            .iter()
            .filter(|p| p.scenario_pattern == "pattern")
            .collect();
        assert_eq!(matching.len(), 2);
        // Best two should remain
        assert!(matching[0].quality_score >= matching[1].quality_score);
    }

    #[test]
    fn carry_forward_playbook_stats_preserves_accumulated_fields() {
        let mut existing = Playbook::new("Search", "old desc", "web search");
        existing.success_count = 7;
        existing.failure_count = 2;
        existing.tags = vec!["reviewed".to_string()];
        existing.related_skill_ids = vec!["skill_42".to_string()];
        let existing_created_at = existing.created_at;

        // A fresh candidate from this validation pass: success_count 0, no tags, and
        // (in real use) a later created_at than the row it is about to replace.
        let mut candidate = Playbook::new("Search", "new desc", "web search");
        candidate.quality_score = 0.91;
        candidate.created_at = existing_created_at + 1;

        let merged = carry_forward_playbook_stats(candidate, &existing);

        assert_eq!(
            merged.success_count, 8,
            "re-validating a playbook must advance its accumulated success_count, not reset it"
        );
        assert_eq!(merged.failure_count, existing.failure_count);
        assert_eq!(merged.created_at, existing_created_at);
        assert_eq!(merged.tags, existing.tags);
        assert_eq!(merged.related_skill_ids, existing.related_skill_ids);
        assert_eq!(merged.id, existing.id);
        // Fields that belong to THIS validation pass are not clobbered by the old row.
        assert_eq!(merged.quality_score, 0.91);
        assert_eq!(merged.description, "new desc");
    }
}
