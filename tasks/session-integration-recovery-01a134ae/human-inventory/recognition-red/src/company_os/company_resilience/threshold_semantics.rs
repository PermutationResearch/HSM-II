//! Pure threshold-side semantics shared by the registry and crossing producer.
//!
//! Keeping this logic free of database dependencies gives the resilience module
//! one small internal seam for exact comparator and crossing-direction tests.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ComparisonOperator {
    GreaterOrEqual,
    LessOrEqual,
}

impl ComparisonOperator {
    pub(super) fn parse(value: &str) -> Result<Self, String> {
        match value {
            ">=" => Ok(Self::GreaterOrEqual),
            "<=" => Ok(Self::LessOrEqual),
            _ => Err(format!(
                "unsupported projected threshold operator {value:?}"
            )),
        }
    }

    pub(super) fn is_on_condition_side(self, observed: f64, boundary: f64) -> bool {
        match self {
            Self::GreaterOrEqual => observed >= boundary,
            Self::LessOrEqual => observed <= boundary,
        }
    }

    /// Positive means the observation is on the condition-satisfying side.
    pub(super) fn signed_distance(self, observed: f64, boundary: f64) -> f64 {
        match self {
            Self::GreaterOrEqual => observed - boundary,
            Self::LessOrEqual => boundary - observed,
        }
    }

    pub(super) fn crossing_label(
        self,
        prior_side: Option<bool>,
        current_side: bool,
    ) -> &'static str {
        match (prior_side, current_side, self) {
            (None, true, _) => "entered",
            (None, false, _) => "exited",
            (Some(false), true, Self::GreaterOrEqual) => "crossed_up",
            (Some(false), true, Self::LessOrEqual) => "crossed_down",
            (Some(true), false, Self::GreaterOrEqual) => "crossed_down",
            (Some(true), false, Self::LessOrEqual) => "crossed_up",
            (Some(_), _, _) => unreachable!("equal side is filtered before labeling"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn greater_is_better_uses_numeric_crossing_directions() {
        let operator = ComparisonOperator::GreaterOrEqual;
        assert!(!operator.is_on_condition_side(0.7, 0.8));
        assert!(operator.is_on_condition_side(0.8, 0.8));
        assert!((operator.signed_distance(0.9, 0.8) - 0.1).abs() < f64::EPSILON);
        assert_eq!(operator.crossing_label(Some(false), true), "crossed_up");
        assert_eq!(operator.crossing_label(Some(true), false), "crossed_down");
    }

    #[test]
    fn lower_is_better_reverses_condition_and_crossing_direction() {
        let operator = ComparisonOperator::LessOrEqual;
        assert!(operator.is_on_condition_side(0.1, 0.2));
        assert!(!operator.is_on_condition_side(0.3, 0.2));
        assert!((operator.signed_distance(0.1, 0.2) - 0.1).abs() < f64::EPSILON);
        assert_eq!(operator.crossing_label(Some(false), true), "crossed_down");
        assert_eq!(operator.crossing_label(Some(true), false), "crossed_up");
        assert!(ComparisonOperator::parse("<").is_err());
    }
}
