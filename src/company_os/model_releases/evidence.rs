//! Link host-staged training and evaluation receipts to the approved dataset.
//!
//! These checks establish content identity. The receipts carry operator-staged
//! measurements and do not themselves attest their origin or authorize a release.

use hsm_api_contract::extension::canonical_input_digest;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use uuid::Uuid;

const TRAINING_SCHEMA: &str = "hsm.company_os.local_lora_training.v1";
const EVALUATION_SCHEMA: &str = "hsm.company_os.local_lora_evaluation.v2";
const MANIFEST_SCHEMA: &str = "hsm.company_os.training_dataset_manifest.v1";
const DATASET_SCHEMA: &str = "hsm.company_os.training_dataset.v1";
const SCORER: &str = "completion_token_mean_cross_entropy";
const MAX_EXAMPLES: u32 = 128;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct ReleaseEvidence {
    pub(super) company_id: Uuid,
    pub(super) dataset_digest: String,
    pub(super) manifest_digest: String,
    pub(super) base_digest: String,
    pub(super) ontology_digest: String,
    pub(super) train_shard_digest: String,
    pub(super) held_out_shard_digest: String,
    pub(super) training_receipt_digest: String,
    pub(super) evaluation_receipt_digest: String,
    pub(super) checkpoint_digest: String,
    pub(super) config_digest: String,
    pub(super) weights_digest: String,
    pub(super) train_examples: u32,
    pub(super) held_out_examples: u32,
    pub(super) held_out_tokens: u64,
    pub(super) base_loss: f64,
    pub(super) adapter_loss: f64,
}

#[derive(Deserialize)]
struct Manifest {
    schema: String,
    dataset_schema: String,
    purpose: String,
    split_algorithm: String,
    company_id: Uuid,
    dataset_digest: String,
    ontology: Ontology,
    train: Split,
    held_out: Split,
}

#[derive(Deserialize)]
struct Ontology {
    digest: String,
    rules: Vec<Value>,
}

#[derive(Deserialize)]
struct Split {
    digest: String,
    count: u32,
}

#[derive(Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Binding {
    company_id: Uuid,
    dataset_digest: String,
    manifest_digest: String,
    base_digest: String,
    ontology_digest: String,
    train_shard_digest: String,
}

#[derive(Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Engine {
    mlx: String,
    mlx_lm: String,
}

#[derive(Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Adapter {
    checkpoint_digest: String,
    config_digest: String,
    weights_digest: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    max_seq_length: u32,
    #[serde(rename = "seed")]
    _seed: u32,
    steps: u32,
    learning_rate: f64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TrainingReceipt {
    schema: String,
    engine: Engine,
    binding: Binding,
    settings: Settings,
    examples: u32,
    adapter: Adapter,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EvaluationReceipt {
    #[serde(default)]
    cases: Vec<CaseLoss>,
    schema: String,
    engine: Engine,
    binding: Binding,
    training_receipt_digest: String,
    adapter: Adapter,
    held_out_shard_digest: String,
    scorer: String,
    examples: u32,
    tokens: u64,
    base_loss: f64,
    adapter_loss: f64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CaseLoss {
    tokens: u32,
    base_loss: f64,
    adapter_loss: f64,
}

fn verify_quality(eval: &EvaluationReceipt, limit: u32) -> Result<(), &'static str> {
    if eval.examples < 2 || eval.cases.len() != eval.examples as usize {
        return Err("model_release_needs_multiple_held_out_cases");
    }
    if eval.adapter_loss > 0.95 * eval.base_loss {
        return Err("model_release_gain_below_five_percent");
    }
    let mut count = 0_u64;
    let (mut base, mut adapter) = (0.0, 0.0);
    for case in &eval.cases {
        if !(1..limit).contains(&case.tokens)
            || ![case.base_loss, case.adapter_loss]
                .into_iter()
                .all(|v| v.is_finite() && v >= 0.0)
        {
            return Err("invalid_model_evaluation_case");
        }
        if case.adapter_loss > case.base_loss {
            return Err("model_release_held_out_case_regressed");
        }
        count += u64::from(case.tokens);
        base += case.base_loss * f64::from(case.tokens);
        adapter += case.adapter_loss * f64::from(case.tokens);
    }
    if count != eval.tokens
        || (base / count as f64 - eval.base_loss).abs() > 1e-9
        || (adapter / count as f64 - eval.adapter_loss).abs() > 1e-9
    {
        return Err("model_release_case_totals_mismatch");
    }
    Ok(())
}

fn valid_digest(value: &str) -> bool {
    value.strip_prefix("sha256:").is_some_and(|hex| {
        hex.len() == 64
            && hex
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    })
}

fn valid_engine_version(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value.bytes().any(|byte| byte.is_ascii_digit())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'+' | b'-' | b'_'))
}

pub(super) fn verify(
    training: &Value,
    evaluation: &Value,
    manifest: &Value,
    company_id: Uuid,
    expected_checkpoint_digest: &str,
    transition: Option<super::Transition>,
) -> Result<ReleaseEvidence, &'static str> {
    let train = TrainingReceipt::deserialize(training).map_err(|_| "invalid_training_receipt")?;
    let eval =
        EvaluationReceipt::deserialize(evaluation).map_err(|_| "invalid_evaluation_receipt")?;
    let dataset = Manifest::deserialize(manifest).map_err(|_| "invalid_training_manifest")?;

    // A human may recover an already served v1 checkpoint with its original,
    // immutable evidence. New proposals and activations always require v2.
    let legacy_rollback = matches!(transition, Some(super::Transition::Rollback))
        && eval.schema == "hsm.company_os.local_lora_evaluation.v1";
    if train.schema != TRAINING_SCHEMA
        || (!legacy_rollback && eval.schema != EVALUATION_SCHEMA)
        || eval.scorer != SCORER
    {
        return Err("unsupported_model_receipt_contract");
    }
    if dataset.schema != MANIFEST_SCHEMA
        || dataset.dataset_schema != DATASET_SCHEMA
        || dataset.purpose != "model_training"
        || dataset.split_algorithm != "sha256-task-or-episode-v1"
        || company_id.is_nil()
        || dataset.company_id != company_id
        || train.binding.company_id != company_id
        || eval.binding.company_id != company_id
    {
        return Err("model_release_manifest_mismatch");
    }

    let manifest_digest = canonical_input_digest(manifest);
    if train.binding != eval.binding
        || train.binding.dataset_digest != dataset.dataset_digest
        || train.binding.manifest_digest != manifest_digest
        || train.binding.ontology_digest != dataset.ontology.digest
        || canonical_input_digest(&json!(dataset.ontology.rules)) != dataset.ontology.digest
        || train.binding.train_shard_digest != dataset.train.digest
        || eval.held_out_shard_digest != dataset.held_out.digest
        || dataset.train.digest == dataset.held_out.digest
        || ![
            &train.binding.base_digest,
            &dataset.dataset_digest,
            &dataset.train.digest,
            &dataset.held_out.digest,
        ]
        .into_iter()
        .all(|digest| valid_digest(digest))
    {
        return Err("model_release_binding_mismatch");
    }

    let training_receipt_digest = canonical_input_digest(training);
    if eval.training_receipt_digest != training_receipt_digest {
        return Err("training_receipt_digest_mismatch");
    }
    if train.engine != eval.engine
        || !valid_engine_version(&train.engine.mlx)
        || !valid_engine_version(&train.engine.mlx_lm)
    {
        return Err("model_release_engine_mismatch");
    }

    let adapter = train.adapter;
    if adapter != eval.adapter
        || !valid_digest(&adapter.config_digest)
        || !valid_digest(&adapter.weights_digest)
        || adapter.checkpoint_digest != expected_checkpoint_digest
        || canonical_input_digest(&json!({
            "config_digest": adapter.config_digest,
            "weights_digest": adapter.weights_digest,
        })) != adapter.checkpoint_digest
    {
        return Err("model_release_checkpoint_mismatch");
    }

    if !(1..=1000).contains(&train.settings.steps)
        || !(32..=4096).contains(&train.settings.max_seq_length)
        || !train.settings.learning_rate.is_finite()
        || train.settings.learning_rate <= 0.0
    {
        return Err("invalid_model_training_settings");
    }
    if train.examples == 0
        || eval.examples == 0
        || train.examples != dataset.train.count
        || eval.examples != dataset.held_out.count
        || train.examples.saturating_add(eval.examples) > MAX_EXAMPLES
        || eval.tokens < u64::from(eval.examples)
        || eval.tokens > u64::from(eval.examples) * u64::from(train.settings.max_seq_length - 1)
    {
        return Err("invalid_model_evaluation_counts");
    }
    if ![eval.base_loss, eval.adapter_loss]
        .into_iter()
        .all(|loss| loss.is_finite() && loss >= 0.0)
    {
        return Err("invalid_model_evaluation_scores");
    }
    if eval.adapter_loss >= eval.base_loss {
        return Err("model_release_no_held_out_improvement");
    }
    if !legacy_rollback {
        verify_quality(&eval, train.settings.max_seq_length)?;
    }

    Ok(ReleaseEvidence {
        company_id,
        dataset_digest: dataset.dataset_digest,
        manifest_digest,
        base_digest: train.binding.base_digest,
        ontology_digest: dataset.ontology.digest,
        train_shard_digest: dataset.train.digest,
        held_out_shard_digest: dataset.held_out.digest,
        training_receipt_digest,
        evaluation_receipt_digest: canonical_input_digest(evaluation),
        checkpoint_digest: adapter.checkpoint_digest,
        config_digest: adapter.config_digest,
        weights_digest: adapter.weights_digest,
        train_examples: train.examples,
        held_out_examples: eval.examples,
        held_out_tokens: eval.tokens,
        base_loss: eval.base_loss,
        adapter_loss: eval.adapter_loss,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn digest(byte: char) -> String {
        format!("sha256:{}", byte.to_string().repeat(64))
    }

    struct Fixture {
        company_id: Uuid,
        checkpoint_digest: String,
        manifest: Value,
        training: Value,
        evaluation: Value,
    }

    impl Fixture {
        fn new() -> Self {
            let company_id = Uuid::from_u128(1);
            let rules = json!([{"name": "test rule", "version_id": Uuid::from_u128(2)}]);
            let manifest = json!({
                "schema": MANIFEST_SCHEMA,
                "dataset_schema": DATASET_SCHEMA,
                "purpose": "model_training",
                "split_algorithm": "sha256-task-or-episode-v1",
                "company_id": company_id,
                "dataset_digest": digest('a'),
                "ontology": {"rules": rules, "digest": canonical_input_digest(&rules)},
                "train": {"digest": digest('b'), "count": 9},
                "held_out": {"digest": digest('c'), "count": 3},
            });
            let binding = json!({
                "company_id": company_id,
                "dataset_digest": manifest["dataset_digest"],
                "manifest_digest": canonical_input_digest(&manifest),
                "base_digest": digest('d'),
                "ontology_digest": manifest["ontology"]["digest"],
                "train_shard_digest": manifest["train"]["digest"],
            });
            let mut adapter = json!({"config_digest": digest('e'), "weights_digest": digest('f')});
            let checkpoint_digest = canonical_input_digest(&adapter);
            adapter["checkpoint_digest"] = json!(checkpoint_digest);
            let engine = json!({"mlx": "0.29.3", "mlx_lm": "0.29.1"});
            let training = json!({
                "schema": TRAINING_SCHEMA,
                "engine": engine,
                "binding": binding,
                "settings": {"max_seq_length": 512, "seed": 42, "steps": 12, "learning_rate": 0.001},
                "examples": 9,
                "adapter": adapter,
            });
            let evaluation = json!({
                "schema": EVALUATION_SCHEMA,
                "engine": engine,
                "binding": binding,
                "training_receipt_digest": canonical_input_digest(&training),
                "adapter": adapter,
                "held_out_shard_digest": manifest["held_out"]["digest"],
                "scorer": SCORER,
                "examples": 3,
                "tokens": 15,
                "cases":vec![json!({"tokens":5,"base_loss":2.36,"adapter_loss":0.38});3],
                "base_loss": 2.36,
                "adapter_loss": 0.38,
            });
            Self {
                company_id,
                checkpoint_digest,
                manifest,
                training,
                evaluation,
            }
        }

        fn verify(&self) -> Result<ReleaseEvidence, &'static str> {
            verify(
                &self.training,
                &self.evaluation,
                &self.manifest,
                self.company_id,
                &self.checkpoint_digest,
                None,
            )
        }
    }

    #[test]
    fn rejects_aggregate_gains_hiding_one_regression() {
        let mut fixture = Fixture::new();
        fixture.evaluation["cases"][0]["adapter_loss"] = json!(2.6);
        fixture.evaluation["adapter_loss"] = json!(1.12);
        assert_eq!(
            fixture.verify().unwrap_err(),
            "model_release_held_out_case_regressed"
        );
    }

    #[test]
    fn refuses_missing_cases_or_inconsistent_means() {
        let mut fixture = Fixture::new();
        fixture.evaluation["adapter_loss"] = json!(0.1);
        assert_eq!(
            fixture.verify().unwrap_err(),
            "model_release_case_totals_mismatch"
        );
        fixture.evaluation["cases"] = json!([]);
        assert_eq!(
            fixture.verify().unwrap_err(),
            "model_release_needs_multiple_held_out_cases"
        );
    }

    #[test]
    fn old_receipts_only_support_recovery() {
        let mut f = Fixture::new();
        f.evaluation["schema"] = json!("hsm.company_os.local_lora_evaluation.v1");
        f.evaluation.as_object_mut().unwrap().remove("cases");
        assert_eq!(
            f.verify().unwrap_err(),
            "unsupported_model_receipt_contract"
        );
        assert!(verify(
            &f.training,
            &f.evaluation,
            &f.manifest,
            f.company_id,
            &f.checkpoint_digest,
            Some(super::super::Transition::Rollback)
        )
        .is_ok());
    }

    #[test]
    fn rejects_a_negligible_gain() {
        let mut fixture = Fixture::new();
        fixture.evaluation["adapter_loss"] = json!(2.359);
        assert_eq!(
            fixture.verify().unwrap_err(),
            "model_release_gain_below_five_percent"
        );
    }

    #[test]
    fn rejects_candidates_that_do_not_improve_held_out_loss() {
        for loss in [2.36, 2.8] {
            let mut fixture = Fixture::new();
            fixture.evaluation["adapter_loss"] = json!(loss);
            assert_eq!(
                fixture.verify().unwrap_err(),
                "model_release_no_held_out_improvement"
            );
        }
    }

    #[test]
    fn exact_improving_evidence_retains_digests_and_scores() {
        let fixture = Fixture::new();
        let evidence = fixture.verify().expect("matching receipts and manifest");
        assert_eq!(evidence.checkpoint_digest, fixture.checkpoint_digest);
        assert_eq!(
            evidence.training_receipt_digest,
            canonical_input_digest(&fixture.training)
        );
        assert_eq!(
            evidence.evaluation_receipt_digest,
            canonical_input_digest(&fixture.evaluation)
        );
        assert_eq!(evidence.held_out_shard_digest, digest('c'));
        assert_eq!(
            (
                evidence.train_examples,
                evidence.held_out_examples,
                evidence.held_out_tokens
            ),
            (9, 3, 15)
        );
        assert!(evidence.adapter_loss < evidence.base_loss);
    }

    #[test]
    fn rejects_receipt_for_different_training_run() {
        let mut fixture = Fixture::new();
        fixture.training["settings"]["steps"] = json!(13);
        assert_eq!(fixture.verify(), Err("training_receipt_digest_mismatch"));
    }

    #[test]
    fn rejects_a_different_company() {
        let mut fixture = Fixture::new();
        fixture.company_id = Uuid::from_u128(10);
        assert_eq!(fixture.verify(), Err("model_release_manifest_mismatch"));
    }

    #[test]
    fn rejects_an_evaluation_of_a_different_split() {
        let mut fixture = Fixture::new();
        fixture.evaluation["held_out_shard_digest"] = json!(digest('b'));
        assert_eq!(fixture.verify(), Err("model_release_binding_mismatch"));
    }

    #[test]
    fn rejects_different_engine_or_checkpoint_bytes() {
        let mut fixture = Fixture::new();
        fixture.evaluation["engine"]["mlx"] = json!("0.30.0");
        assert_eq!(fixture.verify(), Err("model_release_engine_mismatch"));

        let mut fixture = Fixture::new();
        for receipt in [&mut fixture.training, &mut fixture.evaluation] {
            receipt["adapter"]["weights_digest"] = json!(digest('d'));
        }
        fixture.evaluation["training_receipt_digest"] =
            json!(canonical_input_digest(&fixture.training));
        assert_eq!(fixture.verify(), Err("model_release_checkpoint_mismatch"));
    }

    #[test]
    fn rejects_an_impossible_measurement() {
        let mut fixture = Fixture::new();
        fixture.evaluation["tokens"] = json!(1534);
        assert_eq!(fixture.verify(), Err("invalid_model_evaluation_counts"));

        let mut fixture = Fixture::new();
        fixture.evaluation["adapter_loss"] = json!(-0.01);
        assert_eq!(fixture.verify(), Err("invalid_model_evaluation_scores"));
    }
}
