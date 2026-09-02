//! Governed production admission and durable execution for TTSR sessions.

mod http;
mod worker;

pub(crate) use http::router;
pub use worker::start_worker;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::PathBuf;
use std::time::Duration;
use uuid::Uuid;

use super::ttsr::{
    IsolatedWorkspaceBinding, OwnedTrainerProcessAdapter, TtsrAdapter, TtsrDatasetSample,
    TtsrError, TtsrLab, TtsrLimits, TtsrPromptBinding, TtsrSessionOutcome, TtsrSessionRequest,
};

const MAX_DATASET_SAMPLES_PER_SPLIT: usize = 100_000;
const MAX_DATASET_EVIDENCE_BYTES: usize = 4 * 1024 * 1024;

#[derive(Clone, Debug, Eq, PartialEq)]
enum TtsrAdmissionError {
    InvalidDatasetEvidence,
    DatasetIdOverlap,
    DatasetContentOverlap,
    PromptRolesNotDistinct,
    InvalidPromptReceipt,
    InvalidTrainerPolicy,
    DuplicateTrainerPolicy,
    TrainerExecutableDigestMismatch,
}

#[derive(Debug, PartialEq)]
enum TtsrRuntimeError {
    Admission(TtsrAdmissionError),
    Broker(String),
    Ledger(String),
    Execution(TtsrError),
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
struct TtsrDatasetInputSample {
    sample_id: String,
    content: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
struct TtsrDatasetSplitEvidence {
    training: Vec<TtsrDatasetInputSample>,
    held_out: Vec<TtsrDatasetInputSample>,
}

#[derive(Clone, Debug)]
struct ValidatedDatasetSplit {
    receipt: TtsrDatasetSplitReceipt,
    training: Vec<TtsrDatasetSample>,
    held_out: Vec<TtsrDatasetSample>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
struct TtsrDatasetSplitReceipt {
    training_snapshot_digest: String,
    held_out_snapshot_digest: String,
    evidence_digest: String,
    training_sample_count: usize,
    held_out_sample_count: usize,
}

impl TtsrDatasetSplitEvidence {
    fn validate(&self) -> Result<ValidatedDatasetSplit, TtsrAdmissionError> {
        if self.training.is_empty()
            || self.held_out.is_empty()
            || self.training.len() > MAX_DATASET_SAMPLES_PER_SPLIT
            || self.held_out.len() > MAX_DATASET_SAMPLES_PER_SPLIT
            || serde_json::to_vec(self)
                .map(|encoded| encoded.len() > MAX_DATASET_EVIDENCE_BYTES)
                .unwrap_or(true)
        {
            return Err(TtsrAdmissionError::InvalidDatasetEvidence);
        }
        let training = canonical_samples(&self.training)?;
        let held_out = canonical_samples(&self.held_out)?;
        let training_ids = training
            .iter()
            .map(|sample| sample.sample_id.as_str())
            .collect::<BTreeSet<_>>();
        let held_out_ids = held_out
            .iter()
            .map(|sample| sample.sample_id.as_str())
            .collect::<BTreeSet<_>>();
        if !training_ids.is_disjoint(&held_out_ids) {
            return Err(TtsrAdmissionError::DatasetIdOverlap);
        }
        let training_content = training
            .iter()
            .map(|sample| sample.content_digest.as_str())
            .collect::<BTreeSet<_>>();
        let held_out_content = held_out
            .iter()
            .map(|sample| sample.content_digest.as_str())
            .collect::<BTreeSet<_>>();
        if training_content.len() != training.len() || held_out_content.len() != held_out.len() {
            return Err(TtsrAdmissionError::InvalidDatasetEvidence);
        }
        if !training_content.is_disjoint(&held_out_content) {
            return Err(TtsrAdmissionError::DatasetContentOverlap);
        }
        let training_snapshot_digest = digest_json(&training)?;
        let held_out_snapshot_digest = digest_json(&held_out)?;
        let evidence_digest = digest_json(&(
            "company_os.ttsr.dataset_split.v1",
            &training_snapshot_digest,
            &held_out_snapshot_digest,
        ))?;
        Ok(ValidatedDatasetSplit {
            receipt: TtsrDatasetSplitReceipt {
                training_snapshot_digest,
                held_out_snapshot_digest,
                evidence_digest,
                training_sample_count: training.len(),
                held_out_sample_count: held_out.len(),
            },
            training,
            held_out,
        })
    }
}

fn canonical_samples(
    samples: &[TtsrDatasetInputSample],
) -> Result<Vec<TtsrDatasetSample>, TtsrAdmissionError> {
    let mut canonical = samples
        .iter()
        .map(|sample| TtsrDatasetSample {
            sample_id: sample.sample_id.clone(),
            content: sample.content.clone(),
            content_digest: super::ttsr::sha256(sample.content.as_bytes()),
        })
        .collect::<Vec<_>>();
    canonical.sort_by(|left, right| {
        left.sample_id
            .cmp(&right.sample_id)
            .then(left.content_digest.cmp(&right.content_digest))
    });
    let mut ids = BTreeSet::new();
    for sample in &canonical {
        if sample.sample_id.is_empty()
            || sample.sample_id != sample.sample_id.trim()
            || sample.sample_id.len() > 512
            || sample.sample_id.chars().any(char::is_control)
            || sample.content.is_empty()
            || sample.content.len() > 64 * 1024
            || !ids.insert(sample.sample_id.as_str())
        {
            return Err(TtsrAdmissionError::InvalidDatasetEvidence);
        }
    }
    Ok(canonical)
}

fn validate_prompt_binding(binding: &TtsrPromptBinding) -> Result<(), TtsrAdmissionError> {
    if !valid_sha256(&binding.student_prompt_receipt_digest)
        || !valid_sha256(&binding.teacher_prompt_receipt_digest)
    {
        return Err(TtsrAdmissionError::InvalidPromptReceipt);
    }
    if binding.student_prompt_receipt_digest == binding.teacher_prompt_receipt_digest {
        return Err(TtsrAdmissionError::PromptRolesNotDistinct);
    }
    if binding.student_prompt.trim().is_empty()
        || binding.teacher_prompt.trim().is_empty()
        || binding.student_prompt.len() > 64 * 1024
        || binding.teacher_prompt.len() > 64 * 1024
        || binding.student_prompt == binding.teacher_prompt
    {
        return Err(TtsrAdmissionError::PromptRolesNotDistinct);
    }
    if super::ttsr::sha256(binding.student_prompt.as_bytes())
        != binding.student_prompt_receipt_digest
        || super::ttsr::sha256(binding.teacher_prompt.as_bytes())
            != binding.teacher_prompt_receipt_digest
    {
        return Err(TtsrAdmissionError::InvalidPromptReceipt);
    }
    Ok(())
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
struct TtsrTrainerPolicy {
    key: String,
    revision: u64,
    executable: PathBuf,
    executable_digest: String,
    #[serde(default)]
    arguments: Vec<String>,
    algorithm: String,
    base_model_digest: String,
    student_prompt_receipt_digest: String,
    teacher_prompt_receipt_digest: String,
    student_prompt: String,
    teacher_prompt: String,
    timeout_seconds: u64,
    max_rounds: u16,
    max_variants_per_round: u16,
    min_score_improvement: f64,
}

#[derive(Clone, Debug)]
struct ResolvedTrainerPolicy {
    policy: TtsrTrainerPolicy,
    policy_digest: String,
}

#[derive(Clone, Debug)]
struct TtsrTrainerAllowlist {
    policies: BTreeMap<(String, u64), ResolvedTrainerPolicy>,
}

impl TtsrTrainerAllowlist {
    fn from_policies(policies: Vec<TtsrTrainerPolicy>) -> Result<Self, TtsrAdmissionError> {
        let mut resolved = BTreeMap::new();
        for mut policy in policies {
            validate_trainer_policy(&policy)?;
            let metadata = std::fs::symlink_metadata(&policy.executable)
                .map_err(|_| TtsrAdmissionError::InvalidTrainerPolicy)?;
            if policy.executable.is_relative()
                || metadata.file_type().is_symlink()
                || !metadata.is_file()
            {
                return Err(TtsrAdmissionError::InvalidTrainerPolicy);
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                if metadata.permissions().mode() & 0o111 == 0 {
                    return Err(TtsrAdmissionError::InvalidTrainerPolicy);
                }
            }
            let canonical = policy
                .executable
                .canonicalize()
                .map_err(|_| TtsrAdmissionError::InvalidTrainerPolicy)?;
            if canonical != policy.executable {
                return Err(TtsrAdmissionError::InvalidTrainerPolicy);
            }
            if digest_file(&canonical)? != policy.executable_digest {
                return Err(TtsrAdmissionError::TrainerExecutableDigestMismatch);
            }
            policy.executable = canonical;
            let policy_digest = digest_json(&policy)?;
            let identity = (policy.key.clone(), policy.revision);
            if resolved
                .insert(
                    identity,
                    ResolvedTrainerPolicy {
                        policy,
                        policy_digest,
                    },
                )
                .is_some()
            {
                return Err(TtsrAdmissionError::DuplicateTrainerPolicy);
            }
        }
        if resolved.is_empty() {
            return Err(TtsrAdmissionError::InvalidTrainerPolicy);
        }
        Ok(Self { policies: resolved })
    }

    fn from_json(raw: &str) -> Result<Self, TtsrAdmissionError> {
        let policies = serde_json::from_str::<Vec<TtsrTrainerPolicy>>(raw)
            .map_err(|_| TtsrAdmissionError::InvalidTrainerPolicy)?;
        Self::from_policies(policies)
    }

    fn from_environment() -> Result<Self, TtsrAdmissionError> {
        let raw = std::env::var("HSM_TTSR_TRAINER_ALLOWLIST_JSON")
            .map_err(|_| TtsrAdmissionError::InvalidTrainerPolicy)?;
        Self::from_json(&raw)
    }

    fn resolve_exact(
        &self,
        key: &str,
        revision: u64,
        expected_policy_digest: &str,
    ) -> Result<&ResolvedTrainerPolicy, TtsrAdmissionError> {
        let resolved = self
            .policies
            .get(&(key.to_owned(), revision))
            .ok_or(TtsrAdmissionError::InvalidTrainerPolicy)?;
        if resolved.policy_digest != expected_policy_digest {
            return Err(TtsrAdmissionError::InvalidTrainerPolicy);
        }
        // Detect replacement after the allowlist was loaded but before this
        // exact invocation reaches the executable boundary.
        if digest_file(&resolved.policy.executable)? != resolved.policy.executable_digest {
            return Err(TtsrAdmissionError::TrainerExecutableDigestMismatch);
        }
        Ok(resolved)
    }

    fn resolve_identity(
        &self,
        key: &str,
        revision: u64,
    ) -> Result<&ResolvedTrainerPolicy, TtsrAdmissionError> {
        let resolved = self
            .policies
            .get(&(key.to_owned(), revision))
            .ok_or(TtsrAdmissionError::InvalidTrainerPolicy)?;
        if digest_file(&resolved.policy.executable)? != resolved.policy.executable_digest {
            return Err(TtsrAdmissionError::TrainerExecutableDigestMismatch);
        }
        Ok(resolved)
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
struct GovernedTtsrInvocation {
    schema: String,
    session_id: Uuid,
    company_id: Uuid,
    run_id: Uuid,
    workspace_slug: String,
    trainer_key: String,
    trainer_revision: u64,
    trainer_policy_digest: String,
    /// Immutable recovery snapshot. Execution still requires the deployment
    /// allowlist; cleanup may use this pinned copy after allowlist rotation.
    trainer_policy: TtsrTrainerPolicy,
    prompt_binding: TtsrPromptBinding,
    dataset_evidence: TtsrDatasetSplitEvidence,
    authenticated_actor: String,
}

#[async_trait]
trait TtsrWorkspaceRevalidator: Send + Sync {
    async fn revalidate(
        &self,
        invocation: &GovernedTtsrInvocation,
    ) -> Result<IsolatedWorkspaceBinding, String>;
}

#[async_trait]
trait TtsrDurableLedger: Send + Sync {
    /// Must commit before the adapter can create any ephemeral state.
    async fn arm_cleanup(
        &self,
        invocation: &GovernedTtsrInvocation,
        request: &TtsrSessionRequest,
        dataset_receipt: &TtsrDatasetSplitReceipt,
        trainer_policy_digest: &str,
    ) -> Result<(), String>;

    async fn settle(
        &self,
        invocation: &GovernedTtsrInvocation,
        outcome: &TtsrSessionOutcome,
    ) -> Result<(), String>;

    async fn record_failure(
        &self,
        invocation: &GovernedTtsrInvocation,
        error: &TtsrError,
    ) -> Result<(), String>;
}

async fn run_governed_ttsr_with_factory<A, B, L, F>(
    invocation: GovernedTtsrInvocation,
    resolved: &ResolvedTrainerPolicy,
    adapter_factory: F,
    broker: &B,
    ledger: &L,
) -> Result<TtsrSessionOutcome, TtsrRuntimeError>
where
    A: TtsrAdapter + 'static,
    B: TtsrWorkspaceRevalidator,
    L: TtsrDurableLedger,
    F: FnOnce() -> Result<A, TtsrRuntimeError>,
{
    if invocation.schema != "company_os.ttsr.invocation.v1"
        || invocation.session_id.is_nil()
        || invocation.company_id.is_nil()
        || invocation.run_id.is_nil()
        || invocation.workspace_slug.trim().is_empty()
        || invocation.authenticated_actor.trim().is_empty()
        || invocation.trainer_key != resolved.policy.key
        || invocation.trainer_revision != resolved.policy.revision
        || invocation.trainer_policy_digest != resolved.policy_digest
        || invocation.trainer_policy != resolved.policy
        || invocation.prompt_binding.student_prompt_receipt_digest
            != resolved.policy.student_prompt_receipt_digest
        || invocation.prompt_binding.teacher_prompt_receipt_digest
            != resolved.policy.teacher_prompt_receipt_digest
    {
        return Err(TtsrRuntimeError::Admission(
            TtsrAdmissionError::InvalidTrainerPolicy,
        ));
    }
    validate_prompt_binding(&invocation.prompt_binding).map_err(TtsrRuntimeError::Admission)?;
    let dataset = invocation
        .dataset_evidence
        .validate()
        .map_err(TtsrRuntimeError::Admission)?;
    let dataset_receipt = &dataset.receipt;

    // Revalidation deliberately happens here, after all pure admission checks
    // and immediately before the durable cleanup arm and adapter invocation.
    let workspace_binding = broker
        .revalidate(&invocation)
        .await
        .map_err(TtsrRuntimeError::Broker)?;
    let request = TtsrSessionRequest::new_with_session_id(
        invocation.session_id,
        resolved.policy.base_model_digest.clone(),
        dataset_receipt.training_snapshot_digest.clone(),
        dataset_receipt.held_out_snapshot_digest.clone(),
        dataset.training,
        dataset.held_out,
        invocation.prompt_binding.clone(),
        workspace_binding,
        TtsrLimits {
            max_rounds: resolved.policy.max_rounds,
            max_variants_per_round: resolved.policy.max_variants_per_round,
            min_score_improvement: resolved.policy.min_score_improvement,
        },
    );
    ledger
        .arm_cleanup(
            &invocation,
            &request,
            &dataset_receipt,
            &resolved.policy_digest,
        )
        .await
        .map_err(TtsrRuntimeError::Ledger)?;

    // Construct the adapter only after the broker check and durable cleanup
    // arm. Production uses this seam to re-hash the pinned executable as the
    // final operation before the trainer can create ephemeral state.
    let adapter = adapter_factory()?;
    let result = TtsrLab::new(adapter).run_durably_managed(request).await;
    match result {
        Ok(outcome) => {
            ledger
                .settle(&invocation, &outcome)
                .await
                .map_err(TtsrRuntimeError::Ledger)?;
            Ok(outcome)
        }
        Err(error) => {
            ledger
                .record_failure(&invocation, &error)
                .await
                .map_err(TtsrRuntimeError::Ledger)?;
            Err(TtsrRuntimeError::Execution(error))
        }
    }
}

async fn run_allowlisted_ttsr<B, L>(
    invocation: GovernedTtsrInvocation,
    allowlist: &TtsrTrainerAllowlist,
    broker: &B,
    ledger: &L,
) -> Result<TtsrSessionOutcome, TtsrRuntimeError>
where
    B: TtsrWorkspaceRevalidator,
    L: TtsrDurableLedger,
{
    let resolved = allowlist
        .resolve_exact(
            &invocation.trainer_key,
            invocation.trainer_revision,
            &invocation.trainer_policy_digest,
        )
        .map_err(TtsrRuntimeError::Admission)?;
    let trainer_key = invocation.trainer_key.clone();
    let trainer_revision = invocation.trainer_revision;
    let trainer_policy_digest = invocation.trainer_policy_digest.clone();
    run_governed_ttsr_with_factory(
        invocation,
        resolved,
        || {
            let revalidated = allowlist
                .resolve_exact(&trainer_key, trainer_revision, &trainer_policy_digest)
                .map_err(TtsrRuntimeError::Admission)?;
            OwnedTrainerProcessAdapter::new_pinned(
                &revalidated.policy.executable,
                &revalidated.policy.executable_digest,
                revalidated.policy.arguments.clone(),
                revalidated.policy.algorithm.clone(),
                Duration::from_secs(revalidated.policy.timeout_seconds),
            )
            .map_err(|_| TtsrRuntimeError::Admission(TtsrAdmissionError::InvalidTrainerPolicy))
        },
        broker,
        ledger,
    )
    .await
}

fn validate_trainer_policy(policy: &TtsrTrainerPolicy) -> Result<(), TtsrAdmissionError> {
    let valid_key = !policy.key.is_empty()
        && policy.key.len() <= 128
        && policy
            .key
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'));
    let valid_algorithm = !policy.algorithm.is_empty()
        && policy.algorithm.len() <= 128
        && policy
            .algorithm
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'));
    if !valid_key
        || !valid_algorithm
        || policy.revision == 0
        || !valid_sha256(&policy.executable_digest)
        || !valid_sha256(&policy.base_model_digest)
        || !valid_sha256(&policy.student_prompt_receipt_digest)
        || !valid_sha256(&policy.teacher_prompt_receipt_digest)
        || policy.student_prompt_receipt_digest == policy.teacher_prompt_receipt_digest
        || validate_prompt_binding(&TtsrPromptBinding {
            student_prompt_receipt_digest: policy.student_prompt_receipt_digest.clone(),
            teacher_prompt_receipt_digest: policy.teacher_prompt_receipt_digest.clone(),
            student_prompt: policy.student_prompt.clone(),
            teacher_prompt: policy.teacher_prompt.clone(),
        })
        .is_err()
        || policy.arguments.len() > 32
        || policy
            .arguments
            .iter()
            .any(|argument| argument.len() > 1024)
        || policy.timeout_seconds == 0
        || policy.timeout_seconds > 6 * 60 * 60
        || policy.max_rounds == 0
        || policy.max_rounds > 8
        || policy.max_variants_per_round == 0
        || policy.max_variants_per_round > 64
        || !policy.min_score_improvement.is_finite()
        || policy.min_score_improvement <= 0.0
        || policy.min_score_improvement > 1.0
    {
        return Err(TtsrAdmissionError::InvalidTrainerPolicy);
    }
    Ok(())
}

fn valid_sha256(value: &str) -> bool {
    value.strip_prefix("sha256:").is_some_and(|hex| {
        hex.len() == 64
            && hex
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
    })
}

fn digest_json(value: &impl Serialize) -> Result<String, TtsrAdmissionError> {
    let bytes =
        serde_json::to_vec(value).map_err(|_| TtsrAdmissionError::InvalidDatasetEvidence)?;
    Ok(format!("sha256:{:x}", Sha256::digest(bytes)))
}

fn digest_file(path: &std::path::Path) -> Result<String, TtsrAdmissionError> {
    let mut file =
        std::fs::File::open(path).map_err(|_| TtsrAdmissionError::InvalidTrainerPolicy)?;
    let mut hasher = Sha256::new();
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|_| TtsrAdmissionError::InvalidTrainerPolicy)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(format!("sha256:{:x}", hasher.finalize()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use std::fs;
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };

    use super::super::ttsr::{
        EphemeralDestructionReceipt, EphemeralDestructionRequest, EphemeralPolicyUpdate,
        TtsrAdaptationCapability, TtsrAdapterError, TtsrEvaluation, TtsrRoundEvidence,
        TtsrRoundRequest,
    };

    fn digest(character: char) -> String {
        // Same contract as `ttsr::tests::digest`: `valid_digest` demands exactly
        // 64 lowercase hex characters, so repeating a non-hex label ('m', 'u',
        // ...) yields a digest the validator rejects before the assertion under
        // test is ever reached. Encode the label's byte as hex instead.
        debug_assert!(character.is_ascii(), "digest labels are ASCII");
        format!("sha256:{}", format!("{:02x}", character as u8).repeat(32))
    }

    const STUDENT_PROMPT: &str = "Solve the governed training sample as the Student.";
    const TEACHER_PROMPT: &str = "Diagnose the Student trajectory and synthesize variants.";

    fn student_prompt_digest() -> String {
        super::super::ttsr::sha256(STUDENT_PROMPT.as_bytes())
    }

    fn teacher_prompt_digest() -> String {
        super::super::ttsr::sha256(TEACHER_PROMPT.as_bytes())
    }

    fn sample(id: &str, character: char) -> TtsrDatasetInputSample {
        TtsrDatasetInputSample {
            sample_id: id.to_owned(),
            content: character.to_string(),
        }
    }

    #[test]
    fn sample_level_overlap_is_rejected_even_when_snapshot_names_differ() {
        let evidence = TtsrDatasetSplitEvidence {
            training: vec![sample("train-1", 'a')],
            held_out: vec![sample("held-out-1", 'a')],
        };

        assert!(matches!(
            evidence.validate(),
            Err(TtsrAdmissionError::DatasetContentOverlap)
        ));
    }

    #[test]
    fn student_and_teacher_prompt_receipts_must_be_distinct() {
        assert_eq!(
            validate_prompt_binding(&super::super::ttsr::TtsrPromptBinding {
                student_prompt_receipt_digest: student_prompt_digest(),
                teacher_prompt_receipt_digest: student_prompt_digest(),
                student_prompt: STUDENT_PROMPT.to_owned(),
                teacher_prompt: STUDENT_PROMPT.to_owned(),
            }),
            Err(TtsrAdmissionError::PromptRolesNotDistinct)
        );
    }

    #[test]
    fn trainer_policy_is_allowlisted_only_when_file_digest_matches() {
        let fixture =
            std::env::temp_dir().join(format!("hsm-ttsr-trainer-policy-{}", uuid::Uuid::new_v4()));
        fs::write(&fixture, b"pinned trainer fixture").expect("trainer fixture");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut permissions = fs::metadata(&fixture).unwrap().permissions();
            permissions.set_mode(0o700);
            fs::set_permissions(&fixture, permissions).expect("make trainer fixture executable");
        }
        let canonical = fixture.canonicalize().expect("canonical fixture");
        let policy = TtsrTrainerPolicy {
            key: "grpo-local".to_owned(),
            revision: 1,
            executable: canonical.clone(),
            executable_digest: super::super::ttsr::sha256(b"different bytes"),
            arguments: Vec::new(),
            algorithm: "grpo_lora".to_owned(),
            base_model_digest: digest('m'),
            student_prompt_receipt_digest: student_prompt_digest(),
            teacher_prompt_receipt_digest: teacher_prompt_digest(),
            student_prompt: STUDENT_PROMPT.to_owned(),
            teacher_prompt: TEACHER_PROMPT.to_owned(),
            timeout_seconds: 60,
            max_rounds: 2,
            max_variants_per_round: 8,
            min_score_improvement: 0.05,
        };

        assert!(matches!(
            TtsrTrainerAllowlist::from_policies(vec![policy]),
            Err(TtsrAdmissionError::TrainerExecutableDigestMismatch)
        ));
        fs::remove_file(canonical).expect("remove trainer fixture");
    }

    #[derive(Clone)]
    struct OrderingAdapter(Arc<AtomicUsize>);

    #[async_trait]
    impl TtsrAdapter for OrderingAdapter {
        fn capability(&self) -> TtsrAdaptationCapability {
            TtsrAdaptationCapability::EphemeralPolicyUpdate {
                algorithm: "grpo_lora".to_owned(),
            }
        }

        async fn evaluate_baseline(
            &self,
            request: &TtsrSessionRequest,
        ) -> Result<TtsrEvaluation, TtsrAdapterError> {
            assert_eq!(self.0.load(Ordering::SeqCst), 3);
            Ok(TtsrEvaluation {
                snapshot_digest: request.held_out_snapshot_digest.clone(),
                score: 0.4,
                evidence_digest: digest('b'),
            })
        }

        async fn adapt_round(
            &self,
            request: &TtsrRoundRequest,
        ) -> Result<TtsrRoundEvidence, TtsrAdapterError> {
            Ok(TtsrRoundEvidence {
                base_model_digest: request.base_model_digest.clone(),
                failed_trajectory_digest: digest('f'),
                teacher_reflection_digest: digest('r'),
                variant_set_digest: digest('v'),
                variant_count: 1,
                update: Some(EphemeralPolicyUpdate {
                    state_ref: format!("session/{}/ephemeral", request.session_id),
                    update_digest: digest('u'),
                    algorithm: "grpo_lora".to_owned(),
                }),
                candidate_evaluation: TtsrEvaluation {
                    snapshot_digest: request.held_out_snapshot_digest.clone(),
                    score: 0.7,
                    evidence_digest: digest('e'),
                },
            })
        }

        async fn destroy_ephemeral_state(
            &self,
            request: &EphemeralDestructionRequest,
        ) -> Result<EphemeralDestructionReceipt, TtsrAdapterError> {
            Ok(EphemeralDestructionReceipt {
                session_id: request.session_id,
                workspace_isolation_receipt_digest: request
                    .workspace_binding
                    .isolation_receipt_digest
                    .clone(),
                state_ref_digests: request
                    .updates
                    .iter()
                    .map(|update| super::super::ttsr::sha256(update.state_ref.as_bytes()))
                    .collect(),
                destroyed: true,
                evidence_digest: digest('d'),
            })
        }
    }

    struct OrderingBroker(Arc<AtomicUsize>);

    #[async_trait]
    impl TtsrWorkspaceRevalidator for OrderingBroker {
        async fn revalidate(
            &self,
            _invocation: &GovernedTtsrInvocation,
        ) -> Result<IsolatedWorkspaceBinding, String> {
            assert_eq!(self.0.swap(1, Ordering::SeqCst), 0);
            Ok(IsolatedWorkspaceBinding::from_broker_revalidation(
                "workspace-ordering".to_owned(),
                std::env::current_dir().unwrap().canonicalize().unwrap(),
                digest('i'),
                digest('c'),
                1,
            ))
        }
    }

    struct OrderingLedger(Arc<AtomicUsize>);

    #[async_trait]
    impl TtsrDurableLedger for OrderingLedger {
        async fn arm_cleanup(
            &self,
            _invocation: &GovernedTtsrInvocation,
            _request: &TtsrSessionRequest,
            _dataset_receipt: &TtsrDatasetSplitReceipt,
            _trainer_policy_digest: &str,
        ) -> Result<(), String> {
            assert_eq!(self.0.swap(2, Ordering::SeqCst), 1);
            Ok(())
        }

        async fn settle(
            &self,
            _invocation: &GovernedTtsrInvocation,
            _outcome: &TtsrSessionOutcome,
        ) -> Result<(), String> {
            assert_eq!(self.0.swap(4, Ordering::SeqCst), 3);
            Ok(())
        }

        async fn record_failure(
            &self,
            _invocation: &GovernedTtsrInvocation,
            _error: &TtsrError,
        ) -> Result<(), String> {
            panic!("successful ordering fixture must not record failure")
        }
    }

    #[tokio::test]
    async fn production_runtime_revalidates_then_persists_cleanup_before_training() {
        let stage = Arc::new(AtomicUsize::new(0));
        let policy = TtsrTrainerPolicy {
            key: "grpo-local".to_owned(),
            revision: 1,
            executable: PathBuf::from("/bin/false"),
            executable_digest: digest('x'),
            arguments: Vec::new(),
            algorithm: "grpo_lora".to_owned(),
            base_model_digest: digest('m'),
            student_prompt_receipt_digest: student_prompt_digest(),
            teacher_prompt_receipt_digest: teacher_prompt_digest(),
            student_prompt: STUDENT_PROMPT.to_owned(),
            teacher_prompt: TEACHER_PROMPT.to_owned(),
            timeout_seconds: 60,
            max_rounds: 1,
            max_variants_per_round: 4,
            min_score_improvement: 0.05,
        };
        let resolved = ResolvedTrainerPolicy {
            policy,
            policy_digest: digest('q'),
        };
        let invocation = GovernedTtsrInvocation {
            schema: "company_os.ttsr.invocation.v1".to_owned(),
            session_id: Uuid::new_v4(),
            company_id: Uuid::new_v4(),
            run_id: Uuid::new_v4(),
            workspace_slug: "workspace-ordering".to_owned(),
            trainer_key: "grpo-local".to_owned(),
            trainer_revision: 1,
            trainer_policy_digest: digest('q'),
            trainer_policy: resolved.policy.clone(),
            prompt_binding: TtsrPromptBinding {
                student_prompt_receipt_digest: student_prompt_digest(),
                teacher_prompt_receipt_digest: teacher_prompt_digest(),
                student_prompt: STUDENT_PROMPT.to_owned(),
                teacher_prompt: TEACHER_PROMPT.to_owned(),
            },
            dataset_evidence: TtsrDatasetSplitEvidence {
                training: vec![sample("train-1", 'a')],
                held_out: vec![sample("held-out-1", 'h')],
            },
            authenticated_actor: "operator".to_owned(),
        };

        let factory_stage = stage.clone();
        let outcome = run_governed_ttsr_with_factory(
            invocation,
            &resolved,
            || {
                assert_eq!(factory_stage.swap(3, Ordering::SeqCst), 2);
                Ok(OrderingAdapter(factory_stage))
            },
            &OrderingBroker(stage.clone()),
            &OrderingLedger(stage.clone()),
        )
        .await
        .expect("governed terminal outcome");

        assert_eq!(outcome.status, super::super::ttsr::TtsrStatus::Improved);
        assert_eq!(stage.load(Ordering::SeqCst), 4);
    }
}
