//! Complete, instrument-bound keyword measurement. No model or credential defaults.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::future::Future;

pub(super) const SCORER_VERSION: &str = "answer-keywords-complete-v2";
const MAX_PROMPT_BYTES: usize = 16 * 1024;
const MAX_INPUT_BYTES: usize = 64 * 1024;
const MAX_KEYWORDS: usize = 100;
const MAX_KEYWORD_BYTES: usize = 256;
const MAX_ALL_KEYWORD_BYTES: usize = 16 * 1024;

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(super) struct Pack {
    pub label: String,
    pub prompt: String,
    pub scorer: String,
    pub kpis: serde_json::Value,
}

pub(super) struct Response {
    pub model: String,
    pub provider: String,
    pub answer: String,
}

#[derive(Debug, Serialize)]
pub(super) struct TaskMeasurement {
    label: String,
    prompt: String,
    keywords: Vec<String>,
    answer: String,
    answer_digest: String,
    model: String,
    provider: String,
    score: f64,
}

#[derive(Debug, Serialize)]
pub(super) struct Measurement {
    pub dataset_content_hash: String,
    pub n_tasks: i32,
    pub mean_score: f64,
    pub tasks: Vec<TaskMeasurement>,
}

pub(super) fn require_current_instrument(frozen: &str, current: &str) -> Result<(), &'static str> {
    if frozen.len() != 64
        || !frozen
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    {
        return Err("probe_instrument_invalid");
    }
    if frozen != current {
        return Err("probe_instrument_changed");
    }
    Ok(())
}

/// All packs are validated before the first provider call. A partial result can
/// never become a Measurement, and each retained response names the candidate.
pub(super) async fn measure<F, Fut>(
    model: &str,
    dataset_content_hash: String,
    packs: Vec<Pack>,
    mut complete: F,
) -> Result<Measurement, &'static str>
where
    F: FnMut(String) -> Fut,
    Fut: Future<Output = Result<Response, &'static str>>,
{
    require_current_instrument(&dataset_content_hash, &dataset_content_hash)?;
    if model.trim().is_empty() || model.len() > 256 || packs.is_empty() || packs.len() > 20 {
        return Err("probe_instrument_invalid");
    }
    let mut prepared = Vec::new();
    let mut input_bytes = 0usize;
    let mut keyword_bytes = 0usize;
    for pack in packs {
        if pack.scorer != "answer_keywords" {
            return Err("probe_scorer_unsupported");
        }
        input_bytes = input_bytes.saturating_add(pack.prompt.len());
        if pack.prompt.len() > MAX_PROMPT_BYTES || input_bytes > MAX_INPUT_BYTES {
            return Err("probe_input_budget_exceeded");
        }
        let values = pack
            .kpis
            .get("answer_keywords")
            .and_then(serde_json::Value::as_array)
            .ok_or("probe_keywords_invalid")?;
        if values.len() > MAX_KEYWORDS {
            return Err("probe_input_budget_exceeded");
        }
        let mut keywords = Vec::new();
        for value in values {
            let keyword = value
                .as_str()
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .ok_or("probe_keywords_invalid")?
                .to_lowercase();
            keyword_bytes = keyword_bytes.saturating_add(keyword.len());
            if keyword.len() > MAX_KEYWORD_BYTES || keyword_bytes > MAX_ALL_KEYWORD_BYTES {
                return Err("probe_input_budget_exceeded");
            }
            if keywords.contains(&keyword) {
                return Err("probe_keywords_invalid");
            }
            keywords.push(keyword);
        }
        if keywords.is_empty() || pack.prompt.trim().is_empty() {
            return Err("probe_keywords_invalid");
        }
        prepared.push((pack, keywords));
    }
    let mut tasks = Vec::new();
    for (pack, keywords) in prepared {
        let response = complete(pack.prompt.clone()).await?;
        if response.model != model || response.provider.trim().is_empty() {
            return Err("probe_model_identity_mismatch");
        }
        if response.answer.trim().is_empty() || response.answer.len() > 32 * 1024 {
            return Err("probe_response_invalid");
        }
        let answer_lower = response.answer.to_lowercase();
        let hits = keywords
            .iter()
            .filter(|keyword| answer_lower.contains(keyword.as_str()))
            .count();
        let score = hits as f64 / keywords.len() as f64;
        tasks.push(TaskMeasurement {
            label: pack.label,
            prompt: pack.prompt,
            keywords,
            answer_digest: format!("sha256:{:x}", Sha256::digest(response.answer.as_bytes())),
            answer: response.answer,
            model: response.model,
            provider: response.provider,
            score,
        });
    }
    let n_tasks = tasks.len() as i32;
    let mean_score = tasks.iter().map(|task| task.score).sum::<f64>() / f64::from(n_tasks);
    Ok(Measurement {
        dataset_content_hash,
        n_tasks,
        mean_score,
        tasks,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn pack(label: &str) -> Pack {
        Pack {
            label: label.into(),
            prompt: format!("State the {label} color"),
            scorer: "answer_keywords".into(),
            kpis: json!({"answer_keywords":["blue","green"]}),
        }
    }
    fn response(answer: &str) -> Result<Response, &'static str> {
        Ok(Response {
            model: "candidate".into(),
            provider: "test-provider".into(),
            answer: answer.into(),
        })
    }
    fn hash() -> String {
        "a".repeat(64)
    }

    #[tokio::test]
    async fn complete_measurement_retains_actual_count_content_and_digest() {
        let mut count = 0;
        let result = measure(
            "candidate",
            hash(),
            vec![pack("first"), pack("second")],
            |_| {
                count += 1;
                std::future::ready(response(if count == 1 { "Blue green" } else { "blue" }))
            },
        )
        .await
        .unwrap();
        assert_eq!(result.n_tasks, 2);
        assert_eq!(result.mean_score, 0.75);
        assert_eq!(result.dataset_content_hash, hash());
        let value = serde_json::to_value(result).unwrap();
        assert_eq!(value["tasks"][0]["answer"], "Blue green");
        assert_eq!(
            value["tasks"][0]["answer_digest"],
            format!("sha256:{:x}", Sha256::digest(b"Blue green"))
        );
    }

    #[tokio::test]
    async fn failed_second_response_cannot_publish_partial_score() {
        let mut count = 0;
        let result = measure(
            "candidate",
            hash(),
            vec![pack("first"), pack("second")],
            |_| {
                count += 1;
                std::future::ready(if count == 2 {
                    Err("provider_failed")
                } else {
                    response("blue green")
                })
            },
        )
        .await;
        assert_eq!(result.unwrap_err(), "provider_failed");
        assert_eq!(count, 2);
    }

    #[tokio::test]
    async fn unsupported_pack_refuses_before_any_provider_call() {
        let mut other = pack("second");
        other.scorer = "state_assertions".into();
        let result = measure("candidate", hash(), vec![pack("first"), other], |_| {
            panic!("unsupported instrument must not call the provider");
            #[allow(unreachable_code)]
            std::future::ready(response("blue"))
        })
        .await;
        assert_eq!(result.unwrap_err(), "probe_scorer_unsupported");
    }

    #[tokio::test]
    async fn wrong_effective_model_cannot_label_requested_candidate() {
        let result = measure("candidate", hash(), vec![pack("first")], |_| {
            let mut value = response("blue green").unwrap();
            value.model = "fallback".into();
            std::future::ready(Ok(value))
        })
        .await;
        assert_eq!(result.unwrap_err(), "probe_model_identity_mismatch");
    }

    #[tokio::test]
    async fn invalid_keywords_and_oversized_instrument_refuse_without_calls() {
        let mut invalid = pack("first");
        invalid.kpis = json!({"answer_keywords":["blue",null]});
        for packs in [vec![invalid], vec![pack("first"); 21], vec![]] {
            assert!(measure("candidate", hash(), packs, |_| {
                panic!("invalid instrument must not call the provider");
                #[allow(unreachable_code)]
                std::future::ready(response("blue"))
            })
            .await
            .is_err());
        }
    }

    #[tokio::test]
    async fn prompt_and_aggregate_input_budgets_refuse_before_provider_work() {
        let mut oversized = pack("oversized");
        oversized.prompt = "x".repeat(16 * 1024 + 1);
        let mut bounded = pack("bounded");
        bounded.prompt = "x".repeat(16 * 1024);
        for packs in [vec![oversized], vec![bounded; 5]] {
            let result = measure("candidate", hash(), packs, |_| {
                panic!("oversized input must not spend provider work");
                #[allow(unreachable_code)]
                std::future::ready(response("blue"))
            })
            .await;
            assert_eq!(result.unwrap_err(), "probe_input_budget_exceeded");
        }
    }

    #[tokio::test]
    async fn keyword_count_size_and_aggregate_budgets_refuse_before_provider_work() {
        let mut too_many = pack("many");
        too_many.kpis =
            json!({"answer_keywords": (0..101).map(|i|format!("keyword-{i}")).collect::<Vec<_>>()});
        let mut too_long = pack("long");
        too_long.kpis = json!({"answer_keywords": ["x".repeat(257)]});
        let mut bounded = pack("bounded");
        bounded.kpis = json!({"answer_keywords": (0..100).map(|i|format!("{i:03}{}", "x".repeat(197))).collect::<Vec<_>>()});
        for packs in [vec![too_many], vec![too_long], vec![bounded]] {
            let result = measure("candidate", hash(), packs, |_| {
                panic!("oversized keywords must not spend provider work");
                #[allow(unreachable_code)]
                std::future::ready(response("blue"))
            })
            .await;
            assert_eq!(result.unwrap_err(), "probe_input_budget_exceeded");
        }
    }

    #[test]
    fn changed_or_invalid_instrument_cannot_bind_a_completed_measurement() {
        assert_eq!(
            require_current_instrument(&hash(), &"b".repeat(64)),
            Err("probe_instrument_changed")
        );
        assert_eq!(
            require_current_instrument("", ""),
            Err("probe_instrument_invalid")
        );
        assert_eq!(require_current_instrument(&hash(), &hash()), Ok(()));
    }
}
