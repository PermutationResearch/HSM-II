//! Projected-spend admission and the cost degradation ladder.
//!
//! The company caps in `model_gateway` compare spend already *recorded*
//! against a ceiling, so one large call admitted just under a cap can land
//! well past it. This module prices the call about to be dispatched — its
//! estimated prompt tokens at the model's input rate plus its output bound at
//! the output rate — and compares recorded-plus-projected spend against the
//! tightest remaining headroom.
//!
//! When the call would cross a ceiling, [`decide`] may step it down a
//! configured ladder of cheaper models (Frontier → Mid → Local) instead of
//! refusing. Whether stepping down is permitted at all is the caller's
//! decision: attended host bindings deny model substitution, so their calls
//! refuse.
//!
//! Everything here is pure; the gateway reads prices and headroom inside its
//! admission transaction and passes them in.

/// Environment list of degradation rungs, most to least expensive, e.g.
/// `anthropic/claude-opus-5,anthropic/claude-sonnet-5,qwen3:8b` (a bare tag is a local Ollama model).
pub const DEGRADATION_LADDER_ENV: &str = "HSM_GATEWAY_DEGRADATION_LADDER";

/// Opt-in per-run projected spend cap in USD. Unset means no per-run cap.
pub const RUN_PROJECTED_CAP_ENV: &str = "HSM_GATEWAY_RUN_PROJECTED_CAP_USD";

/// Output tokens projected for a request that sets no `max_tokens`. It is a
/// pricing assumption, not a cap: the provider default decides the real
/// length, and the response is charged at what it actually cost.
pub const UNBOUNDED_OUTPUT_PROJECTION_TOKENS: u64 = 4_096;

/// Token volume of one call about to cross the provider boundary.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ProjectedUsage {
    pub prompt_tokens: u64,
    pub max_output_tokens: u64,
}

impl ProjectedUsage {
    /// `max_output_tokens: None` projects [`UNBOUNDED_OUTPUT_PROJECTION_TOKENS`].
    pub fn new(prompt_tokens: u64, max_output_tokens: Option<u64>) -> Self {
        Self {
            prompt_tokens,
            max_output_tokens: max_output_tokens.unwrap_or(UNBOUNDED_OUTPUT_PROJECTION_TOKENS),
        }
    }
}

/// Where a model's price came from, recorded on every receipt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PriceSource {
    /// A `model_pricing` row.
    ModelPricing,
    /// `HSM_LLM_PRICE_PER_1K_OUTPUT_TOKENS_USD`, output tokens only.
    GlobalOutputPrice,
    /// A local provider (Ollama) with no per-token charge.
    LocalProvider,
    /// OpenCode's explicitly selected no-charge CLI model.
    OpenCodeFree,
}

impl PriceSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ModelPricing => "model_pricing",
            Self::GlobalOutputPrice => "global_output_price",
            Self::LocalProvider => "local_provider",
            Self::OpenCodeFree => "opencode_free",
        }
    }
}

/// USD per million tokens.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ModelPrice {
    pub input_usd_per_mtok: f64,
    pub output_usd_per_mtok: f64,
    pub source: PriceSource,
}

impl ModelPrice {
    pub const LOCAL: Self = Self {
        input_usd_per_mtok: 0.0,
        output_usd_per_mtok: 0.0,
        source: PriceSource::LocalProvider,
    };

    pub fn from_global_output_price_per_1k(price_per_1k_usd: f64) -> Self {
        Self {
            input_usd_per_mtok: 0.0,
            output_usd_per_mtok: price_per_1k_usd * 1_000.0,
            source: PriceSource::GlobalOutputPrice,
        }
    }

    pub fn project_usd(&self, usage: ProjectedUsage) -> f64 {
        (usage.prompt_tokens as f64 * self.input_usd_per_mtok
            + usage.max_output_tokens as f64 * self.output_usd_per_mtok)
            / 1_000_000.0
    }
}

/// The ceiling that leaves the least room for the next call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeadroomLimit {
    CompanyDay,
    CompanyMonth,
    RunTree,
    Run,
}

impl HeadroomLimit {
    /// Reason code on a projected refusal receipt.
    pub fn refusal_reason_code(self) -> &'static str {
        match self {
            Self::CompanyDay => "projected_daily_spend_cap",
            Self::CompanyMonth => "projected_monthly_spend_cap",
            Self::RunTree => "projected_run_tree_ceiling",
            Self::Run => "projected_run_spend_cap",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::CompanyDay => "daily company",
            Self::CompanyMonth => "monthly company",
            Self::RunTree => "run tree",
            Self::Run => "per-run",
        }
    }
}

/// Recorded spend and ceiling, in USD, for each ceiling that applies.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SpendHeadroom {
    pub company_day: Option<(f64, f64)>,
    pub company_month: Option<(f64, f64)>,
    pub run_tree: Option<(f64, f64)>,
    pub run: Option<(f64, f64)>,
}

impl SpendHeadroom {
    /// The smallest `cap - spent` across the ceilings that apply, never
    /// negative. `None` when no ceiling applies.
    pub fn tightest(&self) -> Option<(HeadroomLimit, f64)> {
        [
            (HeadroomLimit::CompanyDay, self.company_day),
            (HeadroomLimit::CompanyMonth, self.company_month),
            (HeadroomLimit::RunTree, self.run_tree),
            (HeadroomLimit::Run, self.run),
        ]
        .into_iter()
        .filter_map(|(limit, pair)| pair.map(|(spent, cap)| (limit, (cap - spent).max(0.0))))
        .min_by(|a, b| a.1.total_cmp(&b.1))
    }
}

/// One rung of the degradation ladder with its resolved price.
#[derive(Clone, Debug, PartialEq)]
pub struct PricedRung {
    pub model: String,
    pub price: ModelPrice,
}

#[derive(Clone, Debug, PartialEq)]
pub enum SpendDecision {
    Admit {
        projected_usd: f64,
    },
    StepDown {
        model: String,
        price: ModelPrice,
        projected_usd: f64,
        /// What the original model would have cost.
        original_projected_usd: f64,
        limit: HeadroomLimit,
        remaining_usd: f64,
    },
    Refuse {
        projected_usd: f64,
        limit: HeadroomLimit,
        remaining_usd: f64,
    },
}

impl SpendDecision {
    pub fn refusal_message(
        model: &str,
        projected_usd: f64,
        limit: HeadroomLimit,
        remaining_usd: f64,
    ) -> String {
        format!(
            "projected LLM spend for {model} ({projected_usd:.4} USD) exceeds the {} headroom ({remaining_usd:.4} USD); \
             lower max_tokens, configure {DEGRADATION_LADDER_ENV}, or raise the ceiling",
            limit.label()
        )
    }
}

/// Decide one call. A call fits when its projected cost does not exceed the
/// tightest headroom. A call that does not fit steps down to the first rung,
/// in ladder order, that is strictly cheaper for this usage and fits; with no
/// such rung, or when `may_step_down` is false, it is refused.
pub fn decide(
    model: &str,
    price: ModelPrice,
    usage: ProjectedUsage,
    headroom: &SpendHeadroom,
    ladder: &[PricedRung],
    may_step_down: bool,
) -> SpendDecision {
    let projected_usd = price.project_usd(usage);
    let Some((limit, remaining_usd)) = headroom.tightest() else {
        return SpendDecision::Admit { projected_usd };
    };
    if projected_usd <= remaining_usd {
        return SpendDecision::Admit { projected_usd };
    }
    if may_step_down {
        let rung = ladder
            .iter()
            .filter(|rung| rung.model != model)
            .map(|rung| (rung, rung.price.project_usd(usage)))
            .find(|(_, cost)| *cost < projected_usd && *cost <= remaining_usd);
        if let Some((rung, cost)) = rung {
            return SpendDecision::StepDown {
                model: rung.model.clone(),
                price: rung.price,
                projected_usd: cost,
                original_projected_usd: projected_usd,
                limit,
                remaining_usd,
            };
        }
    }
    SpendDecision::Refuse {
        projected_usd,
        limit,
        remaining_usd,
    }
}

/// Parse a ladder list: comma-separated, blanks dropped, duplicates kept
/// once in first position.
pub fn parse_ladder(raw: &str) -> Vec<String> {
    let mut rungs: Vec<String> = Vec::new();
    for rung in raw
        .split(',')
        .map(str::trim)
        .filter(|rung| !rung.is_empty())
    {
        if !rungs.iter().any(|seen| seen == rung) {
            rungs.push(rung.to_owned());
        }
    }
    rungs
}

pub fn ladder_from_env() -> Vec<String> {
    std::env::var(DEGRADATION_LADDER_ENV)
        .map(|raw| parse_ladder(&raw))
        .unwrap_or_default()
}

/// A positive finite per-run cap, or `None`.
pub fn run_cap_from(raw: Option<&str>) -> Option<f64> {
    raw.and_then(|value| value.trim().parse::<f64>().ok())
        .filter(|value| value.is_finite() && *value > 0.0)
}

pub fn run_cap_from_env() -> Option<f64> {
    run_cap_from(std::env::var(RUN_PROJECTED_CAP_ENV).ok().as_deref())
}

/// The `model_pricing` key for a request model: OpenRouter's `openrouter/`
/// wrapper prefix is not part of the priced id.
pub fn pricing_key(model: &str) -> &str {
    let model = model.trim();
    model.strip_prefix("openrouter/").unwrap_or(model)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRONTIER: ModelPrice = ModelPrice {
        input_usd_per_mtok: 15.0,
        output_usd_per_mtok: 75.0,
        source: PriceSource::ModelPricing,
    };
    const MID: ModelPrice = ModelPrice {
        input_usd_per_mtok: 3.0,
        output_usd_per_mtok: 15.0,
        source: PriceSource::ModelPricing,
    };

    fn usage() -> ProjectedUsage {
        // 10k prompt + 4k output: frontier 0.45 USD, mid 0.09 USD.
        ProjectedUsage::new(10_000, Some(4_000))
    }

    fn ladder() -> Vec<PricedRung> {
        vec![
            PricedRung {
                model: "frontier".into(),
                price: FRONTIER,
            },
            PricedRung {
                model: "mid".into(),
                price: MID,
            },
            PricedRung {
                model: "local".into(),
                price: ModelPrice::LOCAL,
            },
        ]
    }

    fn run_headroom(spent: f64, cap: f64) -> SpendHeadroom {
        SpendHeadroom {
            run: Some((spent, cap)),
            ..SpendHeadroom::default()
        }
    }

    #[test]
    fn projection_prices_input_and_output_per_million_tokens() {
        let cost = FRONTIER.project_usd(usage());
        assert!(
            (cost - 0.45).abs() < 1e-9,
            "10k×15 + 4k×75 per 1M = 0.45, got {cost}"
        );
        assert_eq!(ModelPrice::LOCAL.project_usd(usage()), 0.0);
    }

    #[test]
    fn global_output_price_charges_output_tokens_only() {
        let price = ModelPrice::from_global_output_price_per_1k(0.01);
        let cost = price.project_usd(usage());
        assert!(
            (cost - 0.04).abs() < 1e-9,
            "4k output × 0.01/1k = 0.04, got {cost}"
        );
    }

    #[test]
    fn unbounded_requests_project_the_documented_output_assumption() {
        assert_eq!(
            ProjectedUsage::new(10, None).max_output_tokens,
            UNBOUNDED_OUTPUT_PROJECTION_TOKENS
        );
    }

    #[test]
    fn tightest_headroom_is_the_smallest_remaining_ceiling_and_never_negative() {
        let headroom = SpendHeadroom {
            company_day: Some((20.0, 25.0)),
            company_month: Some((10.0, 250.0)),
            run_tree: Some((0.9, 1.0)),
            run: Some((0.7, 0.5)),
        };
        assert_eq!(headroom.tightest(), Some((HeadroomLimit::Run, 0.0)));
        assert_eq!(SpendHeadroom::default().tightest(), None);
    }

    #[test]
    fn a_call_that_fits_the_headroom_is_admitted() {
        let decision = decide(
            "frontier",
            FRONTIER,
            usage(),
            &run_headroom(0.0, 0.5),
            &ladder(),
            true,
        );
        assert!(
            matches!(decision, SpendDecision::Admit { .. }),
            "{decision:?}"
        );
    }

    #[test]
    fn a_call_exactly_at_the_headroom_is_admitted() {
        // 0.45 projected against 0.45 remaining: the comparison is `<=`.
        let decision = decide(
            "frontier",
            FRONTIER,
            usage(),
            &run_headroom(0.0, 0.45),
            &ladder(),
            true,
        );
        assert!(
            matches!(decision, SpendDecision::Admit { .. }),
            "{decision:?}"
        );
    }

    #[test]
    fn a_call_over_the_headroom_steps_down_to_the_first_cheaper_rung_that_fits() {
        let decision = decide(
            "frontier",
            FRONTIER,
            usage(),
            &run_headroom(0.3, 0.5),
            &ladder(),
            true,
        );
        match decision {
            SpendDecision::StepDown { model, limit, .. } => {
                assert_eq!(
                    model, "mid",
                    "mid (0.09) fits 0.2 headroom and is listed before local"
                );
                assert_eq!(limit, HeadroomLimit::Run);
            }
            other => panic!("expected step-down, got {other:?}"),
        }
    }

    #[test]
    fn an_exhausted_ceiling_falls_through_to_the_local_rung() {
        let decision = decide(
            "frontier",
            FRONTIER,
            usage(),
            &run_headroom(0.5, 0.5),
            &ladder(),
            true,
        );
        assert!(
            matches!(&decision, SpendDecision::StepDown { model, projected_usd, .. } if model == "local" && *projected_usd == 0.0),
            "{decision:?}"
        );
    }

    #[test]
    fn a_call_that_may_not_step_down_is_refused_with_the_limiting_ceiling() {
        let decision = decide(
            "frontier",
            FRONTIER,
            usage(),
            &run_headroom(0.3, 0.5),
            &ladder(),
            false,
        );
        match decision {
            SpendDecision::Refuse {
                limit,
                remaining_usd,
                ..
            } => {
                assert_eq!(limit, HeadroomLimit::Run);
                assert!((remaining_usd - 0.2).abs() < 1e-9);
            }
            other => panic!("expected refusal, got {other:?}"),
        }
    }

    #[test]
    fn no_rung_that_fits_means_refusal() {
        let no_local = &ladder()[..2];
        let decision = decide(
            "frontier",
            FRONTIER,
            usage(),
            &run_headroom(0.45, 0.5),
            no_local,
            true,
        );
        assert!(
            matches!(decision, SpendDecision::Refuse { .. }),
            "{decision:?}"
        );
    }

    #[test]
    fn a_rung_is_never_the_current_model_or_more_expensive_than_it() {
        // Already on mid: frontier is pricier and mid is itself, so only local qualifies.
        let decision = decide(
            "mid",
            MID,
            usage(),
            &run_headroom(0.45, 0.5),
            &ladder(),
            true,
        );
        assert!(
            matches!(&decision, SpendDecision::StepDown { model, .. } if model == "local"),
            "{decision:?}"
        );
    }

    #[test]
    fn ladder_parsing_drops_blanks_and_duplicates() {
        assert_eq!(
            parse_ladder(" a/b , ,ollama/qwen3:8b,a/b,"),
            vec!["a/b".to_string(), "ollama/qwen3:8b".to_string()]
        );
        assert!(parse_ladder("").is_empty());
    }

    #[test]
    fn run_cap_accepts_only_positive_finite_values() {
        assert_eq!(run_cap_from(Some(" 0.5 ")), Some(0.5));
        assert_eq!(run_cap_from(Some("0")), None);
        assert_eq!(run_cap_from(Some("-1")), None);
        assert_eq!(run_cap_from(Some("NaN")), None);
        assert_eq!(run_cap_from(Some("inf")), None);
        assert_eq!(run_cap_from(None), None);
    }

    #[test]
    fn pricing_key_strips_the_openrouter_wrapper() {
        assert_eq!(pricing_key("openrouter/openai/gpt-4o"), "openai/gpt-4o");
        assert_eq!(pricing_key(" openai/gpt-4o "), "openai/gpt-4o");
    }
}
