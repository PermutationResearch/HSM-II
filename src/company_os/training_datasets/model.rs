//! Deterministic training data assembled from exact company curation and ontology pins.

use hsm_api_contract::extension::canonical_input_digest;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

pub(super) const MAX_CASES: usize = 128;
pub(super) const MAX_RULES: usize = 32;
const MAX_DATASET_BYTES: usize = 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SourceCase {
    pub(super) curation_id: Uuid,
    pub(super) episode_id: Uuid,
    pub(super) task_id: Option<Uuid>,
    pub(super) source_head_sequence: i64,
    pub(super) source_head_hash: String,
    pub(super) curation_digest: String,
    pub(super) prompt: String,
    pub(super) conditions: Vec<String>,
    pub(super) completion: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct OntologyRule {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) state_digest: Option<String>,
    pub(super) name: String,
    pub(super) version_id: Uuid,
    pub(super) source_sha256: String,
    pub(super) source: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Split {
    Train,
    HeldOut,
}

#[derive(Debug, Serialize, Deserialize)]
enum DatasetSchema {
    #[serde(rename = "hsm.company_os.training_dataset.v1")]
    V1,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Purpose {
    ModelTraining,
}

#[derive(Debug, Serialize, Deserialize)]
enum SplitAlgorithm {
    #[serde(rename = "sha256-task-or-episode-v1")]
    TaskOrEpisodeV1,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Dataset {
    schema: DatasetSchema,
    purpose: Purpose,
    split_algorithm: SplitAlgorithm,
    pub(super) company_id: Uuid,
    pub(super) rules: Vec<OntologyRule>,
    pub(super) train: Vec<SourceCase>,
    pub(super) held_out: Vec<SourceCase>,
}

impl Dataset {
    pub(super) fn digest(&self) -> String {
        canonical_input_digest(&json!(self))
    }

    pub(super) fn manifest(&self) -> Value {
        let rules: Vec<_> = self
            .rules
            .iter()
            .map(|rule| {
                let mut pin=json!({"name":rule.name,"version_id":rule.version_id,"source_sha256":rule.source_sha256});
                if let Some(digest)=&rule.state_digest {pin["state_digest"]=json!(digest);}
                pin
            })
            .collect();
        json!({
            "schema":"hsm.company_os.training_dataset_manifest.v1",
            "dataset_schema":self.schema,
            "purpose":self.purpose,
            "split_algorithm":self.split_algorithm,
            "company_id":self.company_id,
            "dataset_digest":self.digest(),
            "ontology":{"digest":canonical_input_digest(&json!(rules)),"rules":rules},
            "train":self.split_manifest(Split::Train),
            "held_out":self.split_manifest(Split::HeldOut),
        })
    }

    pub(super) fn shard(&self, split: Split) -> Value {
        let content = self.shard_content(split);
        json!({
            "dataset_digest":self.digest(),
            "digest":canonical_input_digest(&content),
            "content":content,
        })
    }

    fn examples(&self, split: Split) -> &[SourceCase] {
        match split {
            Split::Train => &self.train,
            Split::HeldOut => &self.held_out,
        }
    }

    fn shard_content(&self, split: Split) -> Value {
        json!({
            "schema":"hsm.company_os.training_dataset_shard.v1",
            "purpose":self.purpose,
            "split_algorithm":self.split_algorithm,
            "company_id":self.company_id,
            "split":split,
            "rules":self.rules,
            "examples":self.examples(split),
        })
    }

    fn split_manifest(&self, split: Split) -> Value {
        let cases: Vec<_> = self
            .examples(split)
            .iter()
            .map(|example| {
                json!({
                    "curation_id":example.curation_id,
                    "episode_id":example.episode_id,
                    "task_id":example.task_id,
                    "source_head_sequence":example.source_head_sequence,
                    "source_head_hash":example.source_head_hash,
                    "curation_digest":example.curation_digest,
                })
            })
            .collect();
        json!({
            "digest":canonical_input_digest(&self.shard_content(split)),
            "count":cases.len(),
            "cases":cases,
        })
    }
}

pub(super) fn assemble(
    company_id: Uuid,
    mut rules: Vec<OntologyRule>,
    mut cases: Vec<SourceCase>,
) -> Result<Dataset, &'static str> {
    if company_id.is_nil() {
        return Err("invalid_training_company");
    }
    if !(1..=MAX_RULES).contains(&rules.len()) {
        return Err("invalid_training_rule_count");
    }
    if !(2..=MAX_CASES).contains(&cases.len()) {
        return Err("invalid_training_case_count");
    }
    rules.sort_unstable_by(|left, right| left.name.cmp(&right.name));
    if rules.windows(2).any(|pair| pair[0].name == pair[1].name) {
        return Err("duplicate_training_rule");
    }
    let mut versions = BTreeSet::new();
    for rule in &rules {
        if rule.name.trim().is_empty()
            || rule.version_id.is_nil()
            || !versions.insert(rule.version_id)
            || rule.source.trim().is_empty()
            || rule.source_sha256 != format!("{:x}", Sha256::digest(rule.source.as_bytes()))
        {
            return Err("invalid_training_rule_pin");
        }
    }

    cases.sort_unstable_by_key(|case| case.curation_id);
    if cases
        .windows(2)
        .any(|pair| pair[0].curation_id == pair[1].curation_id)
    {
        return Err("duplicate_training_curation");
    }
    validate_cases(company_id, &cases)?;
    let (train, held_out): (Vec<_>, Vec<_>) = cases
        .into_iter()
        .partition(|case| split_for(company_id, case) == Split::Train);
    if train.is_empty() || held_out.is_empty() {
        return Err("training_split_needs_both_groups");
    }
    let dataset = Dataset {
        schema: DatasetSchema::V1,
        purpose: Purpose::ModelTraining,
        split_algorithm: SplitAlgorithm::TaskOrEpisodeV1,
        company_id,
        rules,
        train,
        held_out,
    };
    if serde_json::to_vec(&dataset)
        .map_err(|_| "invalid_training_dataset")?
        .len()
        > MAX_DATASET_BYTES
    {
        return Err("training_dataset_too_large");
    }
    Ok(dataset)
}

fn validate_cases(company_id: Uuid, cases: &[SourceCase]) -> Result<(), &'static str> {
    let mut episodes = BTreeMap::new();
    let mut prompts = BTreeMap::new();
    for case in cases {
        if case.curation_id.is_nil()
            || case.episode_id.is_nil()
            || case.task_id.is_some_and(|task| task.is_nil())
            || case.source_head_sequence <= 0
            || !valid_digest(&case.source_head_hash)
            || !valid_digest(&case.curation_digest)
            || case.prompt.trim().is_empty()
            || case.completion.trim().is_empty()
        {
            return Err("invalid_training_case_pin");
        }
        let pin = (
            case.task_id,
            case.source_head_sequence,
            &case.source_head_hash,
        );
        if episodes
            .insert(case.episode_id, pin)
            .is_some_and(|previous| previous != pin)
        {
            return Err("conflicting_training_episode_pin");
        }
        let split = split_for(company_id, case);
        if prompts
            .insert(case.prompt.trim(), split)
            .is_some_and(|previous| previous != split)
        {
            return Err("training_prompt_crosses_splits");
        }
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

fn split_for(company_id: Uuid, case: &SourceCase) -> Split {
    let mut hasher = Sha256::new();
    hasher.update(b"hsm.company_os.training_dataset.split.v1\0");
    hasher.update(company_id.as_bytes());
    hasher.update([u8::from(case.task_id.is_some())]);
    hasher.update(case.task_id.unwrap_or(case.episode_id).as_bytes());
    // Fixed 20% bucket. Adding other cases cannot move a task or episode between splits.
    if hasher.finalize()[0] < 51 {
        Split::HeldOut
    } else {
        Split::Train
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(id: u128, name: &str) -> OntologyRule {
        let source = format!("rule {name}");
        OntologyRule {
            state_digest: None,
            name: name.to_string(),
            version_id: Uuid::from_u128(id),
            source_sha256: format!("{:x}", Sha256::digest(source.as_bytes())),
            source,
        }
    }

    fn case(curation: u128, episode: u128, task: Option<u128>) -> SourceCase {
        SourceCase {
            curation_id: Uuid::from_u128(curation),
            episode_id: Uuid::from_u128(episode),
            task_id: task.map(Uuid::from_u128),
            source_head_sequence: 5,
            source_head_hash: format!("sha256:{}", "a".repeat(64)),
            curation_digest: format!("sha256:{curation:064x}"),
            prompt: format!("Resolve synthetic case {curation}"),
            conditions: vec!["An approved example".to_string()],
            completion: format!("Expected answer for synthetic case {curation}"),
        }
    }

    #[test]
    fn grouped_split_is_stable_and_train_shard_has_no_held_out_text() {
        let company = Uuid::from_u128(1);
        let mut rules = vec![rule(300, "triage"), rule(301, "intake")];
        // Without the shared task, episode 105 belongs to held-out and 101 to train.
        let mut cases = vec![
            case(201, 101, Some(101)),
            case(202, 105, Some(101)),
            case(203, 108, None),
        ];
        let dataset = assemble(company, rules.clone(), cases.clone()).expect("both groups");
        rules.reverse();
        cases.reverse();
        let reordered = assemble(company, rules, cases).expect("reordered input");
        assert_eq!(dataset.digest(), reordered.digest());

        let manifest = dataset.manifest();
        assert_eq!(manifest["train"]["count"], 2);
        assert_eq!(manifest["held_out"]["count"], 1);
        let train = dataset.shard(Split::Train);
        let held_out = dataset.shard(Split::HeldOut);
        assert_eq!(train["digest"], manifest["train"]["digest"]);
        assert_eq!(held_out["digest"], manifest["held_out"]["digest"]);
        assert_eq!(train["dataset_digest"], manifest["dataset_digest"]);
        assert_eq!(
            train["content"]["examples"][1]["curation_id"],
            json!(Uuid::from_u128(202))
        );
        assert_eq!(
            held_out["content"]["examples"][0]["curation_id"],
            json!(Uuid::from_u128(203))
        );
        assert!(!train
            .to_string()
            .contains("Expected answer for synthetic case 203"));
        assert!(!manifest.to_string().contains("Expected answer"));
    }

    #[test]
    fn refuses_prompt_leakage_across_groups() {
        let mut held_out = case(202, 105, None);
        let train = case(201, 101, None);
        held_out.prompt = format!("\n {} \t", train.prompt);
        assert_eq!(
            assemble(
                Uuid::from_u128(1),
                vec![rule(300, "triage")],
                vec![train, held_out]
            )
            .unwrap_err(),
            "training_prompt_crosses_splits"
        );
    }

    #[test]
    fn refuses_empty_holdout_and_contradictory_episode_pins() {
        let company = Uuid::from_u128(1);
        let rules = vec![rule(300, "triage")];
        assert_eq!(
            assemble(
                company,
                rules.clone(),
                vec![case(201, 101, None), case(202, 101, None)]
            )
            .unwrap_err(),
            "training_split_needs_both_groups"
        );
        assert_eq!(
            assemble(
                company,
                rules,
                vec![case(201, 101, None), case(202, 101, Some(108))]
            )
            .unwrap_err(),
            "conflicting_training_episode_pin"
        );
    }

    #[test]
    fn refuses_changed_ontology_content_and_oversize_payloads() {
        let company = Uuid::from_u128(1);
        let cases = vec![case(201, 101, None), case(202, 105, None)];
        let mut altered_rule = rule(300, "triage");
        altered_rule.source.push_str(" modified");
        assert_eq!(
            assemble(company, vec![altered_rule], cases.clone()).unwrap_err(),
            "invalid_training_rule_pin"
        );
        let mut oversized = cases;
        oversized[0].completion = "x".repeat(MAX_DATASET_BYTES);
        assert_eq!(
            assemble(company, vec![rule(300, "triage")], oversized).unwrap_err(),
            "training_dataset_too_large"
        );
    }
}
