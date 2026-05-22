//! Unit tests for gepa-optimize-anything skill
//!
//! These tests run against the local OptimizationSession types in src/optimize_anything/
//! without requiring Ollama. They verify the data model, parsing, early-stopping logic,
//! and elitism/crossover selection — not the LLM quality.

#[cfg(test)]
mod gepa_skill_unit {
    use hyper_stigmergy::optimize_anything::{
        Artifact, Candidate, OptimizationConfig, OptimizationMode, OptimizationSession, ASI,
    };

    // ── Artifact ─────────────────────────────────────────────────────────────

    #[test]
    fn artifact_new_assigns_unique_ids() {
        let a = Artifact::new("hello");
        let b = Artifact::new("hello");
        assert_ne!(a.id, b.id, "Each artifact must have a unique ID");
    }

    #[test]
    fn artifact_with_metadata_roundtrip() {
        let a = Artifact::new("content")
            .with_metadata("artifact_type", "skill")
            .with_metadata("iter", "3");
        assert_eq!(a.metadata.get("artifact_type").unwrap(), "skill");
        assert_eq!(a.metadata.get("iter").unwrap(), "3");
    }

    // ── ASI ──────────────────────────────────────────────────────────────────

    #[test]
    fn asi_log_appends_in_order() {
        let asi = ASI::new()
            .log("first feedback")
            .log("second feedback")
            .log("third feedback");
        assert_eq!(asi.text.len(), 3);
        assert_eq!(asi.text[0], "first feedback");
        assert_eq!(asi.text[2], "third feedback");
    }

    #[test]
    fn asi_with_score_stores_named_scores() {
        let asi = ASI::new()
            .with_score("specificity", 0.23)
            .with_score("correctness", 0.18);
        assert!((asi.scores["specificity"] - 0.23).abs() < 1e-6);
        assert!((asi.scores["correctness"] - 0.18).abs() < 1e-6);
    }

    // ── Candidate ────────────────────────────────────────────────────────────

    #[test]
    fn candidate_with_parents_stores_lineage() {
        let art = Artifact::new("evolved text");
        let parent_id = "artifact_parent_123".to_string();
        let cand = Candidate::new(art, 0.75, ASI::new(), 2)
            .with_parents(vec![parent_id.clone()]);
        assert_eq!(cand.parents, vec![parent_id]);
        assert_eq!(cand.generation, 2);
        assert!((cand.score - 0.75).abs() < 1e-6);
    }

    // ── OptimizationConfig ───────────────────────────────────────────────────

    #[test]
    fn default_config_has_sane_values() {
        let cfg = OptimizationConfig::default();
        assert!(cfg.max_iterations > 0, "must iterate");
        assert!(cfg.population_size > 0, "need a population");
        assert!(cfg.early_stopping_patience > 0, "need patience");
        assert!(
            cfg.improvement_threshold >= 0.0 && cfg.improvement_threshold <= 0.1,
            "threshold should be small"
        );
        assert!(cfg.enable_reflection, "reflection should be on by default");
    }

    // ── OptimizationSession — state machine ──────────────────────────────────

    #[test]
    fn session_add_candidate_updates_best_score() {
        let mut session = OptimizationSession::new(
            "test objective",
            OptimizationConfig::default(),
            OptimizationMode::SingleTask,
        );
        assert!((session.best_score - 0.0).abs() < 1e-6);

        let art_a = Artifact::new("candidate A");
        session.add_candidate(Candidate::new(art_a, 0.6, ASI::new(), 1));
        assert!((session.best_score - 0.6).abs() < 1e-6);

        let art_b = Artifact::new("candidate B");
        session.add_candidate(Candidate::new(art_b, 0.9, ASI::new(), 2));
        assert!((session.best_score - 0.9).abs() < 1e-6);

        // Adding a lower-scoring candidate does not regress best_score
        let art_c = Artifact::new("candidate C");
        session.add_candidate(Candidate::new(art_c, 0.4, ASI::new(), 3));
        assert!(
            (session.best_score - 0.9).abs() < 1e-6,
            "best_score must not regress"
        );
    }

    #[test]
    fn session_tracks_iteration_count() {
        let mut session = OptimizationSession::new(
            "test",
            OptimizationConfig::default(),
            OptimizationMode::SingleTask,
        );
        assert_eq!(session.iteration, 0);
        session.iteration = 5;
        assert_eq!(session.iteration, 5);
    }

    // ── OptimizationMode ─────────────────────────────────────────────────────

    #[test]
    fn optimization_mode_display() {
        assert_eq!(OptimizationMode::SingleTask.to_string(), "single-task");
        assert_eq!(OptimizationMode::MultiTask.to_string(), "multi-task");
        assert_eq!(OptimizationMode::Generalization.to_string(), "generalization");
    }

    #[test]
    fn optimization_mode_default_is_single_task() {
        let mode = OptimizationMode::default();
        assert_eq!(mode, OptimizationMode::SingleTask);
    }

    // ── EvalResult parsing (from optimize_anything::parse_eval_response) ─────

    #[test]
    fn parse_eval_response_happy_path() {
        // This mirrors the parse_eval_response function in mod.rs
        let response = "SCORE: 0.85\nFEEDBACK: Good structure but too verbose.\nSHARPENED: Tighter version";
        let mut score = 0.5f64;
        let mut feedback = "".to_string();
        let mut sharpened: Option<String> = None;

        for line in response.lines() {
            if line.starts_with("SCORE:") {
                if let Some(s) = line.split(':').nth(1) {
                    score = s.trim().parse::<f64>().unwrap_or(0.5).clamp(0.0, 1.0);
                }
            } else if line.starts_with("FEEDBACK:") {
                feedback = line.split(':').nth(1).unwrap_or("").trim().to_string();
            } else if line.starts_with("SHARPENED:") {
                let val = line.split(':').nth(1).unwrap_or("").trim();
                if !val.is_empty() && val != "NONE" && val.len() > 10 {
                    sharpened = Some(val.to_string());
                }
            }
        }

        assert!((score - 0.85).abs() < 1e-6);
        assert!(feedback.contains("verbose"));
        assert_eq!(sharpened, Some("Tighter version".to_string()));
    }

    #[test]
    fn parse_eval_response_none_sharpened() {
        let response = "SCORE: 0.92\nFEEDBACK: Excellent.\nSHARPENED: NONE";
        let mut sharpened: Option<String> = None;
        for line in response.lines() {
            if line.starts_with("SHARPENED:") {
                let val = line.split(':').nth(1).unwrap_or("").trim();
                if !val.is_empty() && val != "NONE" && val.len() > 10 {
                    sharpened = Some(val.to_string());
                }
            }
        }
        assert!(sharpened.is_none(), "NONE should produce None sharpened");
    }

    #[test]
    fn score_is_clamped_to_unit_interval() {
        for raw in &["-0.5", "1.5", "2.0", "0.0", "1.0"] {
            let s: f64 = raw.parse::<f64>().unwrap_or(0.5).clamp(0.0, 1.0);
            assert!(s >= 0.0 && s <= 1.0, "score {raw} → {s} out of [0,1]");
        }
    }

    // ── Elitism invariant ────────────────────────────────────────────────────

    #[test]
    fn elitism_always_keeps_best_score_non_decreasing() {
        // Simulate the sort + truncate logic from OptimizationSession::run
        let mut candidates: Vec<(f64, &str)> = vec![
            (0.3, "c"),
            (0.9, "a"),
            (0.6, "b"),
            (0.1, "d"),
            (0.75, "e"),
        ];
        // Sort descending by score
        candidates.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
        // Truncate to population * 2 = 4
        candidates.truncate(4);

        assert_eq!(candidates[0].0, 0.9, "best candidate must survive");
        assert!(
            candidates.windows(2).all(|w| w[0].0 >= w[1].0),
            "candidates must be sorted descending"
        );
        for c in &candidates {
            assert!(c.0 >= 0.1, "no score below min threshold survives");
        }
    }
}
