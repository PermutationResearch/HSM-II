//! Deterministic, read-only descriptive statistics for governed Company OS runs.

use std::collections::BTreeMap;

use serde_json::{json, Value};

use super::{Tool, ToolOutput};

const MAX_VALUES: usize = 100_000;

pub struct DescriptiveStatisticsTool;

impl DescriptiveStatisticsTool {
    pub fn new() -> Self {
        Self
    }
}

impl Default for DescriptiveStatisticsTool {
    fn default() -> Self {
        Self::new()
    }
}

fn finite_numbers(value: Option<&Value>, field: &str) -> Result<Vec<f64>, String> {
    let values = value
        .and_then(Value::as_array)
        .ok_or_else(|| format!("{field} must be an array of numbers"))?;
    if values.is_empty() || values.len() > MAX_VALUES {
        return Err(format!("{field} must contain 1..={MAX_VALUES} values"));
    }
    values
        .iter()
        .enumerate()
        .map(|(index, value)| {
            value
                .as_f64()
                .filter(|number| number.is_finite())
                .ok_or_else(|| format!("{field}[{index}] must be a finite number"))
        })
        .collect()
}

fn percentile(sorted: &[f64], requested: f64) -> f64 {
    let rank = (requested / 100.0) * (sorted.len().saturating_sub(1) as f64);
    let lower = rank.floor() as usize;
    let upper = rank.ceil() as usize;
    if lower == upper {
        sorted[lower]
    } else {
        sorted[lower] + (sorted[upper] - sorted[lower]) * (rank - lower as f64)
    }
}

fn correlation(left: &[f64], right: &[f64]) -> Option<f64> {
    if left.len() != right.len() || left.len() < 2 {
        return None;
    }
    let left_mean = left.iter().sum::<f64>() / left.len() as f64;
    let right_mean = right.iter().sum::<f64>() / right.len() as f64;
    let mut numerator = 0.0;
    let mut left_square = 0.0;
    let mut right_square = 0.0;
    for (left, right) in left.iter().zip(right) {
        let left_delta = left - left_mean;
        let right_delta = right - right_mean;
        numerator += left_delta * right_delta;
        left_square += left_delta * left_delta;
        right_square += right_delta * right_delta;
    }
    let denominator = (left_square * right_square).sqrt();
    (denominator > 0.0).then_some(numerator / denominator)
}

#[async_trait::async_trait]
impl Tool for DescriptiveStatisticsTool {
    fn name(&self) -> &str {
        "descriptive_statistics"
    }

    fn description(&self) -> &str {
        "Compute deterministic descriptive statistics, percentiles, frequency distributions, and optional Pearson correlation"
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "values": {"type":"array","minItems":1,"maxItems":MAX_VALUES,"items":{"type":"number"}},
                "percentiles": {"type":"array","maxItems":101,"items":{"type":"number","minimum":0,"maximum":100},"default":[25,50,75]},
                "paired_values": {"type":"array","minItems":2,"maxItems":MAX_VALUES,"items":{"type":"number"}}
            },
            "required": ["values"]
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let values = match finite_numbers(params.get("values"), "values") {
            Ok(values) => values,
            Err(error) => return ToolOutput::error(error),
        };
        let mut sorted = values.clone();
        sorted.sort_by(f64::total_cmp);
        let count = sorted.len();
        let sum = sorted.iter().sum::<f64>();
        let mean = sum / count as f64;
        let squared_deviations = sorted
            .iter()
            .map(|value| (value - mean).powi(2))
            .sum::<f64>();
        let population_variance = squared_deviations / count as f64;
        let sample_variance = (count > 1).then(|| squared_deviations / (count - 1) as f64);

        let requested_percentiles: Vec<f64> = match params.get("percentiles") {
            None => vec![25.0, 50.0, 75.0],
            Some(Value::Array(values)) if values.len() <= 101 => {
                let parsed: Option<Vec<_>> = values
                    .iter()
                    .map(Value::as_f64)
                    .map(|value| {
                        value.filter(|value| value.is_finite() && (0.0..=100.0).contains(value))
                    })
                    .collect();
                match parsed {
                    Some(values) => values,
                    None => {
                        return ToolOutput::error(
                            "percentiles must contain only numbers from 0 through 100",
                        );
                    }
                }
            }
            _ => return ToolOutput::error("percentiles must be an array with at most 101 values"),
        };
        let percentiles: BTreeMap<String, f64> = requested_percentiles
            .into_iter()
            .map(|requested| {
                let label = if requested.fract() == 0.0 {
                    format!("p{}", requested as u64)
                } else {
                    format!("p{requested}")
                };
                (label, percentile(&sorted, requested))
            })
            .collect();
        let frequencies = sorted
            .iter()
            .fold(BTreeMap::<String, u64>::new(), |mut map, value| {
                *map.entry(value.to_string()).or_default() += 1;
                map
            });
        let paired = match params.get("paired_values") {
            None => None,
            Some(value) => match finite_numbers(Some(value), "paired_values") {
                Ok(paired) if paired.len() == values.len() => correlation(&values, &paired),
                Ok(_) => {
                    return ToolOutput::error("paired_values must have the same length as values");
                }
                Err(error) => return ToolOutput::error(error),
            },
        };
        let data = json!({
            "count": count,
            "sum": sum,
            "min": sorted[0],
            "max": sorted[count - 1],
            "mean": mean,
            "population_variance": population_variance,
            "population_standard_deviation": population_variance.sqrt(),
            "sample_variance": sample_variance,
            "sample_standard_deviation": sample_variance.map(f64::sqrt),
            "percentiles": percentiles,
            "frequencies": frequencies,
            "pearson_correlation": paired
        });
        ToolOutput::success(format!(
            "Computed descriptive statistics for {count} values"
        ))
        .with_data(data.clone())
        .with_metadata(json!({"effect_class":"read_only","deterministic":true,"result":data}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn computes_distribution_percentiles_and_correlation() {
        let output = DescriptiveStatisticsTool::new()
            .execute(json!({
                "values":[1,2,2,4],
                "percentiles":[0,50,100],
                "paired_values":[2,4,4,8]
            }))
            .await;
        assert!(output.success);
        let data = output.data.expect("structured statistics");
        assert_eq!(data["count"], 4);
        assert_eq!(data["mean"], 2.25);
        assert_eq!(data["percentiles"]["p50"], 2.0);
        assert_eq!(data["frequencies"]["2"], 2);
        assert_eq!(data["pearson_correlation"], 1.0);
    }

    #[tokio::test]
    async fn rejects_non_finite_or_misaligned_input() {
        let tool = DescriptiveStatisticsTool::new();
        assert!(!tool.execute(json!({"values":[]})).await.success);
        assert!(
            !tool
                .execute(json!({"values":[1,2],"paired_values":[1,2,3]}))
                .await
                .success
        );
    }
}
