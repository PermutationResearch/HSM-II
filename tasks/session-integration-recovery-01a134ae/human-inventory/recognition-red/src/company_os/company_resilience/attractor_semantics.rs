//! Pure comparator and temporal classification semantics for attractor evidence.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Direction {
    Gte,
    Lte,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct ConditionSemantics {
    pub(super) satisfied: Option<bool>,
    pub(super) normalized_violation: Option<f64>,
}

pub(super) fn evaluate_condition(
    direction: Direction,
    observed: Option<f64>,
    target: f64,
    tolerance: f64,
) -> ConditionSemantics {
    let Some(observed) = observed else {
        return ConditionSemantics {
            satisfied: None,
            normalized_violation: None,
        };
    };
    let satisfied = match direction {
        Direction::Gte => observed + tolerance >= target,
        Direction::Lte => observed - tolerance <= target,
    };
    let violation = if satisfied {
        0.0
    } else {
        match direction {
            Direction::Gte => (target - tolerance - observed).max(0.0),
            Direction::Lte => (observed - target - tolerance).max(0.0),
        }
    };
    ConditionSemantics {
        satisfied: Some(satisfied),
        normalized_violation: Some(violation / target.abs().max(tolerance).max(1.0)),
    }
}

pub(super) fn convergence_status(
    velocity_per_hour: Option<f64>,
    epsilon_per_hour: f64,
) -> &'static str {
    match velocity_per_hour {
        None => "insufficient_evidence",
        Some(value) if value < -epsilon_per_hour => "converging",
        Some(value) if value > epsilon_per_hour => "diverging",
        Some(_) => "stationary",
    }
}

pub(super) fn stability_status(
    complete: bool,
    eligible: bool,
    stable_observation_count: i64,
    minimum_stable_observations: i64,
    stable_span_seconds: i64,
    sample_interval_seconds: i64,
    stability_window_seconds: i64,
) -> &'static str {
    if !complete {
        return "insufficient_evidence";
    }
    if !eligible {
        return "unstable";
    }
    let window_covered =
        stable_span_seconds.saturating_add(sample_interval_seconds) >= stability_window_seconds;
    if stable_observation_count >= minimum_stable_observations && window_covered {
        "stable"
    } else {
        "provisional"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comparators_respect_tolerance_and_missing_evidence() {
        assert_eq!(
            evaluate_condition(Direction::Lte, Some(1.1), 1.0, 0.1),
            ConditionSemantics {
                satisfied: Some(true),
                normalized_violation: Some(0.0),
            }
        );
        assert_eq!(
            evaluate_condition(Direction::Gte, Some(0.5), 1.0, 0.0),
            ConditionSemantics {
                satisfied: Some(false),
                normalized_violation: Some(0.5),
            }
        );
        assert_eq!(
            evaluate_condition(Direction::Gte, None, 1.0, 0.0),
            ConditionSemantics {
                satisfied: None,
                normalized_violation: None,
            }
        );
    }

    #[test]
    fn convergence_and_stability_require_direction_and_window_evidence() {
        assert_eq!(convergence_status(Some(-0.2), 0.01), "converging");
        assert_eq!(convergence_status(Some(0.2), 0.01), "diverging");
        assert_eq!(convergence_status(Some(0.001), 0.01), "stationary");
        assert_eq!(convergence_status(None, 0.01), "insufficient_evidence");
        assert_eq!(stability_status(true, true, 4, 4, 45, 15, 60), "stable");
        assert_eq!(
            stability_status(true, true, 4, 4, 30, 15, 60),
            "provisional"
        );
        assert_eq!(
            stability_status(false, false, 0, 4, 0, 15, 60),
            "insufficient_evidence"
        );
    }
}
