//! Test-Time Self-Reflection orchestration: only proven ephemeral policy
//! adaptation with destruction at settlement counts as TTSR.

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use uuid::Uuid;

const MAX_TTSR_STATE_REF_BYTES: usize = 4096;

mod process_adapter;
pub use process_adapter::OwnedTrainerProcessAdapter;
#[cfg(test)]
use process_adapter::MAX_TTSR_REQUEST_BYTES;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TtsrAdaptationCapability {
    ReflectionOnly,
    EphemeralPolicyUpdate { algorithm: String },
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct TtsrPromptBinding {
    pub student_prompt_receipt_digest: String,
    pub teacher_prompt_receipt_digest: String,
    pub student_prompt: String,
    pub teacher_prompt: String,
}

/// One immutable, server-sealed dataset sample. The runtime derives the
/// content digest from `content`; callers never supply trusted hashes.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct TtsrDatasetSample {
    pub sample_id: String,
    pub content: String,
    pub content_digest: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct IsolatedWorkspaceBinding {
    pub workspace_id: String,
    /// Broker-verified canonical root. Trainer subprocesses launch from this
    /// cwd and receive no ambient Company OS environment.
    canonical_root: PathBuf,
    pub isolation_receipt_digest: String,
    pub base_content_digest: String,
    pub generation: u64,
}

impl IsolatedWorkspaceBinding {
    /// Construct only from a fresh broker-ledger and filesystem revalidation.
    /// The caller supplies no path; the broker resolver owns every field.
    pub(crate) fn from_broker_revalidation(
        workspace_id: String,
        canonical_root: PathBuf,
        isolation_receipt_digest: String,
        base_content_digest: String,
        generation: u64,
    ) -> Self {
        Self {
            workspace_id,
            canonical_root,
            isolation_receipt_digest,
            base_content_digest,
            generation,
        }
    }

    fn canonical_root(&self) -> &Path {
        &self.canonical_root
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct TtsrLimits {
    pub max_rounds: u16,
    pub max_variants_per_round: u16,
    pub min_score_improvement: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct TtsrSessionRequest {
    session_id: Uuid,
    pub base_model_digest: String,
    pub training_snapshot_digest: String,
    pub held_out_snapshot_digest: String,
    pub training_samples: Vec<TtsrDatasetSample>,
    pub held_out_samples: Vec<TtsrDatasetSample>,
    pub prompt_binding: TtsrPromptBinding,
    pub workspace_binding: IsolatedWorkspaceBinding,
    pub limits: TtsrLimits,
}

impl TtsrSessionRequest {
    pub fn new(
        base_model_digest: String,
        training_snapshot_digest: String,
        held_out_snapshot_digest: String,
        training_samples: Vec<TtsrDatasetSample>,
        held_out_samples: Vec<TtsrDatasetSample>,
        prompt_binding: TtsrPromptBinding,
        workspace_binding: IsolatedWorkspaceBinding,
        limits: TtsrLimits,
    ) -> Self {
        Self {
            session_id: Uuid::new_v4(),
            base_model_digest,
            training_snapshot_digest,
            held_out_snapshot_digest,
            training_samples,
            held_out_samples,
            prompt_binding,
            workspace_binding,
            limits,
        }
    }

    pub(crate) fn new_with_session_id(
        session_id: Uuid,
        base_model_digest: String,
        training_snapshot_digest: String,
        held_out_snapshot_digest: String,
        training_samples: Vec<TtsrDatasetSample>,
        held_out_samples: Vec<TtsrDatasetSample>,
        prompt_binding: TtsrPromptBinding,
        workspace_binding: IsolatedWorkspaceBinding,
        limits: TtsrLimits,
    ) -> Self {
        Self {
            session_id,
            base_model_digest,
            training_snapshot_digest,
            held_out_snapshot_digest,
            training_samples,
            held_out_samples,
            prompt_binding,
            workspace_binding,
            limits,
        }
    }

    pub fn session_id(&self) -> Uuid {
        self.session_id
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct TtsrEvaluation {
    pub snapshot_digest: String,
    pub score: f64,
    pub evidence_digest: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct EphemeralPolicyUpdate {
    /// Opaque adapter-owned reference. It is never persisted in governance
    /// receipts; only its digest is retained after destruction.
    #[serde(default)]
    pub state_ref: String,
    pub update_digest: String,
    pub algorithm: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct TtsrRoundEvidence {
    pub base_model_digest: String,
    pub failed_trajectory_digest: String,
    pub teacher_reflection_digest: String,
    pub variant_set_digest: String,
    pub variant_count: u16,
    pub update: Option<EphemeralPolicyUpdate>,
    pub candidate_evaluation: TtsrEvaluation,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct TtsrRoundRequest {
    pub session_id: Uuid,
    pub round: u16,
    pub base_model_digest: String,
    pub training_snapshot_digest: String,
    pub held_out_snapshot_digest: String,
    pub training_samples: Vec<TtsrDatasetSample>,
    pub held_out_samples: Vec<TtsrDatasetSample>,
    pub prompt_binding: TtsrPromptBinding,
    pub workspace_binding: IsolatedWorkspaceBinding,
    pub max_variants: u16,
    /// The same adapter-owned ephemeral lease carried across rounds. The
    /// trainer may change its update digest but not its cleanup identity.
    #[serde(default)]
    pub prior_update: Option<EphemeralPolicyUpdate>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct EphemeralDestructionRequest {
    pub session_id: Uuid,
    pub workspace_binding: IsolatedWorkspaceBinding,
    /// Known adapter leases. This may be empty when cancellation interrupts
    /// the first adaptation before it can return its opaque state reference;
    /// adapters must still reap every resource owned by `session_id`.
    pub updates: Vec<EphemeralPolicyUpdate>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct EphemeralDestructionReceipt {
    pub session_id: Uuid,
    pub workspace_isolation_receipt_digest: String,
    pub state_ref_digests: Vec<String>,
    pub destroyed: bool,
    pub evidence_digest: String,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TtsrStatus {
    UnsupportedAdaptation,
    Improved,
    NoLearnableRegime,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct TtsrSessionOutcome {
    pub status: TtsrStatus,
    pub baseline: Option<TtsrEvaluation>,
    #[serde(serialize_with = "serialize_session_rounds")]
    pub rounds: Vec<TtsrRoundEvidence>,
    pub final_evaluation: Option<TtsrEvaluation>,
    pub destruction: Option<EphemeralDestructionReceipt>,
}

#[derive(Serialize)]
struct SerializableSessionUpdate<'a> {
    state_ref_digest: String,
    update_digest: &'a str,
    algorithm: &'a str,
}

#[derive(Serialize)]
struct SerializableSessionRound<'a> {
    base_model_digest: &'a str,
    failed_trajectory_digest: &'a str,
    teacher_reflection_digest: &'a str,
    variant_set_digest: &'a str,
    variant_count: u16,
    update: Option<SerializableSessionUpdate<'a>>,
    candidate_evaluation: &'a TtsrEvaluation,
}

fn serialize_session_rounds<S>(
    rounds: &[TtsrRoundEvidence],
    serializer: S,
) -> Result<S::Ok, S::Error>
where
    S: serde::Serializer,
{
    let serializable = rounds
        .iter()
        .map(|round| SerializableSessionRound {
            base_model_digest: &round.base_model_digest,
            failed_trajectory_digest: &round.failed_trajectory_digest,
            teacher_reflection_digest: &round.teacher_reflection_digest,
            variant_set_digest: &round.variant_set_digest,
            variant_count: round.variant_count,
            update: round
                .update
                .as_ref()
                .map(|update| SerializableSessionUpdate {
                    state_ref_digest: sha256(update.state_ref.as_bytes()),
                    update_digest: &update.update_digest,
                    algorithm: &update.algorithm,
                }),
            candidate_evaluation: &round.candidate_evaluation,
        })
        .collect::<Vec<_>>();
    serializable.serialize(serializer)
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TtsrAdapterError {
    message: String,
}

impl TtsrAdapterError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TtsrError {
    InvalidRequest(String),
    DatasetOverlap,
    AdapterFailure(String),
    InvalidEvidence(String),
    EphemeralStateLeak,
}

#[async_trait]
pub trait TtsrAdapter: Send + Sync {
    fn capability(&self) -> TtsrAdaptationCapability;

    async fn evaluate_baseline(
        &self,
        request: &TtsrSessionRequest,
    ) -> Result<TtsrEvaluation, TtsrAdapterError>;

    async fn adapt_round(
        &self,
        request: &TtsrRoundRequest,
    ) -> Result<TtsrRoundEvidence, TtsrAdapterError>;

    async fn destroy_ephemeral_state(
        &self,
        request: &EphemeralDestructionRequest,
    ) -> Result<EphemeralDestructionReceipt, TtsrAdapterError>;
}

pub struct TtsrLab<A> {
    adapter: Arc<A>,
}

#[derive(Clone)]
struct CleanupLease {
    session_id: Uuid,
    workspace_binding: IsolatedWorkspaceBinding,
    updates: Arc<Mutex<Vec<EphemeralPolicyUpdate>>>,
}

impl CleanupLease {
    fn new(request: &TtsrSessionRequest) -> Self {
        Self {
            session_id: request.session_id,
            workspace_binding: request.workspace_binding.clone(),
            updates: Arc::new(Mutex::new(Vec::new())),
        }
    }

    fn track(&self, update: &EphemeralPolicyUpdate) {
        let mut updates = self
            .updates
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(existing) = updates
            .iter_mut()
            .find(|existing| existing.state_ref == update.state_ref)
        {
            *existing = update.clone();
        } else {
            updates.push(update.clone());
        }
    }

    fn request(&self) -> EphemeralDestructionRequest {
        let updates = self
            .updates
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        EphemeralDestructionRequest {
            session_id: self.session_id,
            workspace_binding: self.workspace_binding.clone(),
            updates,
        }
    }

    fn clear(&self) {
        self.updates
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clear();
    }
}

/// Async futures have no async destructor. This guard transfers cleanup to a
/// dedicated process-local reaper when `run` is aborted between adaptation and its
/// destruction receipt. Normal settlement disarms it only after validating the
/// receipt, so terminal outcomes can never race ahead of cleanup evidence.
struct CancellationCleanup<A: TtsrAdapter + 'static> {
    adapter: Arc<A>,
    lease: CleanupLease,
    armed: bool,
}

impl<A: TtsrAdapter + 'static> CancellationCleanup<A> {
    fn new(adapter: Arc<A>, lease: CleanupLease) -> Self {
        Self {
            adapter,
            lease,
            armed: true,
        }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl<A: TtsrAdapter + 'static> Drop for CancellationCleanup<A> {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let adapter = self.adapter.clone();
        let request = self.lease.request();
        let session_id = request.session_id;
        let thread_suffix = sha256(session_id.as_bytes())
            .strip_prefix("sha256:")
            .unwrap_or("unknown")
            .chars()
            .take(12)
            .collect::<String>();
        if std::thread::Builder::new()
            .name(format!("ttsr-reaper-{thread_suffix}"))
            .spawn(move || {
                let runtime = match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(runtime) => runtime,
                    Err(_) => {
                        tracing::error!(
                            target: "hsm_ttsr",
                            session_id = %request.session_id,
                            "TTSR cancellation reaper runtime could not start"
                        );
                        return;
                    }
                };
                runtime.block_on(async move {
                    match adapter.destroy_ephemeral_state(&request).await {
                        Ok(receipt) if destruction_receipt_valid(&request, &receipt) => {}
                        Ok(_) => tracing::error!(
                            target: "hsm_ttsr",
                            session_id = %request.session_id,
                            "TTSR cancellation reaper received an invalid destruction receipt"
                        ),
                        Err(_) => tracing::error!(
                            target: "hsm_ttsr",
                            session_id = %request.session_id,
                            "TTSR cancellation reaper failed to destroy ephemeral state"
                        ),
                    }
                });
            })
            .is_err()
        {
            tracing::error!(
                target: "hsm_ttsr",
                %session_id,
                "TTSR cancellation reaper thread could not start"
            );
        }
    }
}

impl<A> TtsrLab<A>
where
    A: TtsrAdapter + 'static,
{
    pub fn new(adapter: A) -> Self {
        Self {
            adapter: Arc::new(adapter),
        }
    }

    async fn destroy_lease(
        &self,
        lease: &CleanupLease,
    ) -> Result<EphemeralDestructionReceipt, TtsrError> {
        let request = lease.request();
        let destroyed = self
            .adapter
            .destroy_ephemeral_state(&request)
            .await
            .map_err(|_| TtsrError::EphemeralStateLeak)?;
        if !destruction_receipt_valid(&request, &destroyed) {
            return Err(TtsrError::EphemeralStateLeak);
        }
        lease.clear();
        Ok(destroyed)
    }

    pub async fn run(&self, request: TtsrSessionRequest) -> Result<TtsrSessionOutcome, TtsrError> {
        self.run_inner(request, true).await
    }

    /// Production owns cleanup in the durable session ledger. On future
    /// cancellation it must leave the persisted obligation pending for the
    /// recovery claimant instead of starting a competing process-local reaper.
    pub(crate) async fn run_durably_managed(
        &self,
        request: TtsrSessionRequest,
    ) -> Result<TtsrSessionOutcome, TtsrError> {
        self.run_inner(request, false).await
    }

    async fn run_inner(
        &self,
        request: TtsrSessionRequest,
        process_local_reaper: bool,
    ) -> Result<TtsrSessionOutcome, TtsrError> {
        validate_request(&request)?;
        let algorithm = match self.adapter.capability() {
            TtsrAdaptationCapability::ReflectionOnly => {
                return Ok(TtsrSessionOutcome {
                    status: TtsrStatus::UnsupportedAdaptation,
                    baseline: None,
                    rounds: Vec::new(),
                    final_evaluation: None,
                    destruction: None,
                });
            }
            TtsrAdaptationCapability::EphemeralPolicyUpdate { algorithm } => {
                if algorithm.trim().is_empty() {
                    return Err(TtsrError::InvalidRequest(
                        "adaptation algorithm is empty".to_owned(),
                    ));
                }
                algorithm
            }
        };

        let cleanup_lease = CleanupLease::new(&request);
        let mut cancellation_cleanup = process_local_reaper
            .then(|| CancellationCleanup::new(self.adapter.clone(), cleanup_lease.clone()));
        let baseline = match self.adapter.evaluate_baseline(&request).await {
            Ok(baseline) => baseline,
            Err(error) => {
                self.destroy_lease(&cleanup_lease).await?;
                if let Some(cleanup) = cancellation_cleanup.as_mut() {
                    cleanup.disarm();
                }
                return Err(TtsrError::AdapterFailure(error.message));
            }
        };
        if let Err(error) = validate_evaluation(&baseline, &request.held_out_snapshot_digest) {
            self.destroy_lease(&cleanup_lease).await?;
            if let Some(cleanup) = cancellation_cleanup.as_mut() {
                cleanup.disarm();
            }
            return Err(error);
        }

        let mut rounds = Vec::new();
        let mut final_evaluation = baseline.clone();
        let mut active_update: Option<EphemeralPolicyUpdate> = None;
        for round in 1..=request.limits.max_rounds {
            let round_result = self
                .adapter
                .adapt_round(&TtsrRoundRequest {
                    session_id: request.session_id,
                    round,
                    base_model_digest: request.base_model_digest.clone(),
                    training_snapshot_digest: request.training_snapshot_digest.clone(),
                    held_out_snapshot_digest: request.held_out_snapshot_digest.clone(),
                    training_samples: request.training_samples.clone(),
                    held_out_samples: request.held_out_samples.clone(),
                    prompt_binding: request.prompt_binding.clone(),
                    workspace_binding: request.workspace_binding.clone(),
                    max_variants: request.limits.max_variants_per_round,
                    prior_update: active_update.clone(),
                })
                .await;
            let evidence = match round_result {
                Ok(evidence) => evidence,
                Err(error) => {
                    self.destroy_lease(&cleanup_lease).await?;
                    if let Some(cleanup) = cancellation_cleanup.as_mut() {
                        cleanup.disarm();
                    }
                    return Err(TtsrError::AdapterFailure(error.message));
                }
            };
            // Once an adapter returns an update, the lab owns settlement even
            // when the remaining evidence is malformed. Any validation error
            // is returned only after every known lease has been destroyed.
            if let Some(update) = evidence.update.as_ref() {
                cleanup_lease.track(update);
            }
            let mut evidence_validation = validate_round(&evidence, &request, &algorithm);
            let returned_update = match evidence.update.as_ref() {
                Some(update) => update,
                None => {
                    self.destroy_lease(&cleanup_lease).await?;
                    if let Some(cleanup) = cancellation_cleanup.as_mut() {
                        cleanup.disarm();
                    }
                    // validate_round() always errs when evidence.update is
                    // None (its own update-is-None check errs if no earlier
                    // check already did), so evidence_validation is
                    // guaranteed Err in this branch.
                    return Err(evidence_validation.unwrap_err());
                }
            };
            if active_update
                .as_ref()
                .is_some_and(|prior| prior.state_ref != returned_update.state_ref)
            {
                evidence_validation = Err(TtsrError::InvalidEvidence(
                    "TTSR trainer replaced the active ephemeral lease".to_owned(),
                ));
            }
            if let Err(error) = evidence_validation {
                self.destroy_lease(&cleanup_lease).await?;
                if let Some(cleanup) = cancellation_cleanup.as_mut() {
                    cleanup.disarm();
                }
                return Err(error);
            }

            final_evaluation = evidence.candidate_evaluation.clone();
            active_update = Some(returned_update.clone());
            rounds.push(evidence);
            if score_improved(
                baseline.score,
                final_evaluation.score,
                request.limits.min_score_improvement,
            ) {
                break;
            }
        }
        let improved = score_improved(
            baseline.score,
            final_evaluation.score,
            request.limits.min_score_improvement,
        );
        let destruction = Some(self.destroy_lease(&cleanup_lease).await?);
        if let Some(cleanup) = cancellation_cleanup.as_mut() {
            cleanup.disarm();
        }
        Ok(TtsrSessionOutcome {
            status: if improved {
                TtsrStatus::Improved
            } else {
                TtsrStatus::NoLearnableRegime
            },
            baseline: Some(baseline),
            rounds,
            final_evaluation: Some(final_evaluation),
            destruction,
        })
    }
}

fn valid_digest(value: &str) -> bool {
    value.strip_prefix("sha256:").is_some_and(|hex| {
        hex.len() == 64
            && hex
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
    })
}

fn dataset_snapshot_digest(samples: &[TtsrDatasetSample]) -> Result<String, TtsrError> {
    let encoded = serde_json::to_vec(samples).map_err(|_| {
        TtsrError::InvalidRequest("TTSR dataset manifest is not serializable".to_owned())
    })?;
    Ok(sha256(&encoded))
}

fn validate_sealed_dataset(request: &TtsrSessionRequest) -> Result<(), TtsrError> {
    if request.training_samples.is_empty() || request.held_out_samples.is_empty() {
        return Err(TtsrError::InvalidRequest(
            "TTSR dataset manifests are empty".to_owned(),
        ));
    }
    let mut training_ids = std::collections::BTreeSet::new();
    let mut training_content = std::collections::BTreeSet::new();
    let mut held_out_ids = std::collections::BTreeSet::new();
    let mut held_out_content = std::collections::BTreeSet::new();
    for (samples, ids, content) in [
        (
            &request.training_samples,
            &mut training_ids,
            &mut training_content,
        ),
        (
            &request.held_out_samples,
            &mut held_out_ids,
            &mut held_out_content,
        ),
    ] {
        for sample in samples {
            if sample.sample_id.is_empty()
                || sample.sample_id != sample.sample_id.trim()
                || sample.sample_id.len() > 512
                || sample.sample_id.chars().any(char::is_control)
                || sample.content.is_empty()
                || sample.content.len() > 64 * 1024
                || sample.content_digest != sha256(sample.content.as_bytes())
                || !ids.insert(sample.sample_id.as_str())
                || !content.insert(sample.content_digest.as_str())
            {
                return Err(TtsrError::InvalidRequest(
                    "TTSR sealed dataset sample is invalid".to_owned(),
                ));
            }
        }
    }
    if !training_ids.is_disjoint(&held_out_ids) || !training_content.is_disjoint(&held_out_content)
    {
        return Err(TtsrError::DatasetOverlap);
    }
    if dataset_snapshot_digest(&request.training_samples)? != request.training_snapshot_digest
        || dataset_snapshot_digest(&request.held_out_samples)? != request.held_out_snapshot_digest
    {
        return Err(TtsrError::InvalidRequest(
            "TTSR dataset snapshot digest does not match sealed samples".to_owned(),
        ));
    }
    Ok(())
}

fn canonical_workspace_root(binding: &IsolatedWorkspaceBinding) -> Result<PathBuf, TtsrError> {
    if !binding.canonical_root.is_absolute() {
        return Err(TtsrError::InvalidRequest(
            "TTSR workspace root is not absolute".to_owned(),
        ));
    }
    let canonical = binding
        .canonical_root
        .canonicalize()
        .map_err(|_| TtsrError::InvalidRequest("TTSR workspace root is unavailable".to_owned()))?;
    if canonical != binding.canonical_root {
        return Err(TtsrError::InvalidRequest(
            "TTSR workspace root is not canonical".to_owned(),
        ));
    }
    let metadata = std::fs::metadata(&canonical).map_err(|_| {
        TtsrError::InvalidRequest("TTSR workspace root metadata is unavailable".to_owned())
    })?;
    if !metadata.is_dir() {
        return Err(TtsrError::InvalidRequest(
            "TTSR workspace root is not a directory".to_owned(),
        ));
    }
    Ok(canonical)
}

pub(crate) fn destruction_receipt_valid(
    request: &EphemeralDestructionRequest,
    receipt: &EphemeralDestructionReceipt,
) -> bool {
    let mut expected = request
        .updates
        .iter()
        .map(|update| sha256(update.state_ref.as_bytes()))
        .collect::<Vec<_>>();
    expected.sort();
    expected.dedup();
    let mut observed = receipt.state_ref_digests.clone();
    if observed.iter().any(|digest| !valid_digest(digest)) {
        return false;
    }
    observed.sort();
    observed.dedup();
    receipt.destroyed
        && receipt.session_id == request.session_id
        && receipt.workspace_isolation_receipt_digest
            == request.workspace_binding.isolation_receipt_digest
        // A session-scoped reaper may discover state created just before a
        // cancellation, before `adapt_round` could return its opaque reference.
        // Every known lease must be covered, but additional discovered leases
        // are legitimate evidence rather than a receipt mismatch.
        && expected.iter().all(|digest| observed.binary_search(digest).is_ok())
        && valid_digest(&receipt.evidence_digest)
}

fn validate_request(request: &TtsrSessionRequest) -> Result<(), TtsrError> {
    if request.training_snapshot_digest == request.held_out_snapshot_digest {
        return Err(TtsrError::DatasetOverlap);
    }
    if request.prompt_binding.student_prompt_receipt_digest
        == request.prompt_binding.teacher_prompt_receipt_digest
        || request.prompt_binding.student_prompt == request.prompt_binding.teacher_prompt
        || request.prompt_binding.student_prompt.trim().is_empty()
        || request.prompt_binding.teacher_prompt.trim().is_empty()
        || request.prompt_binding.student_prompt.len() > 64 * 1024
        || request.prompt_binding.teacher_prompt.len() > 64 * 1024
        || sha256(request.prompt_binding.student_prompt.as_bytes())
            != request.prompt_binding.student_prompt_receipt_digest
        || sha256(request.prompt_binding.teacher_prompt.as_bytes())
            != request.prompt_binding.teacher_prompt_receipt_digest
    {
        return Err(TtsrError::InvalidRequest(
            "Student and Teacher prompt artifacts must be distinct and receipt-bound".to_owned(),
        ));
    }
    if request.session_id.is_nil()
        || request.workspace_binding.workspace_id.trim().is_empty()
        || request.workspace_binding.generation == 0
        || request.limits.max_rounds == 0
        || request.limits.max_rounds > 8
        || request.limits.max_variants_per_round == 0
        || request.limits.max_variants_per_round > 64
        || !request.limits.min_score_improvement.is_finite()
        || !(0.0..=1.0).contains(&request.limits.min_score_improvement)
        || request.limits.min_score_improvement <= 0.0
    {
        return Err(TtsrError::InvalidRequest(
            "TTSR identity or limits are invalid".to_owned(),
        ));
    }
    canonical_workspace_root(&request.workspace_binding)?;
    validate_sealed_dataset(request)?;
    for digest in [
        request.base_model_digest.as_str(),
        request.training_snapshot_digest.as_str(),
        request.held_out_snapshot_digest.as_str(),
        request
            .prompt_binding
            .student_prompt_receipt_digest
            .as_str(),
        request
            .prompt_binding
            .teacher_prompt_receipt_digest
            .as_str(),
        request.workspace_binding.isolation_receipt_digest.as_str(),
        request.workspace_binding.base_content_digest.as_str(),
    ] {
        if !valid_digest(digest) {
            return Err(TtsrError::InvalidRequest(
                "TTSR binding digest is invalid".to_owned(),
            ));
        }
    }
    Ok(())
}

fn validate_evaluation(
    evaluation: &TtsrEvaluation,
    held_out_snapshot_digest: &str,
) -> Result<(), TtsrError> {
    if evaluation.snapshot_digest != held_out_snapshot_digest
        || !evaluation.score.is_finite()
        || !(0.0..=1.0).contains(&evaluation.score)
        || !valid_digest(&evaluation.evidence_digest)
    {
        return Err(TtsrError::InvalidEvidence(
            "held-out evaluation is invalid or changed".to_owned(),
        ));
    }
    Ok(())
}

fn validate_round(
    evidence: &TtsrRoundEvidence,
    request: &TtsrSessionRequest,
    algorithm: &str,
) -> Result<(), TtsrError> {
    if evidence.base_model_digest != request.base_model_digest
        || evidence.variant_count == 0
        || evidence.variant_count > request.limits.max_variants_per_round
    {
        return Err(TtsrError::InvalidEvidence(
            "TTSR round changed model identity or exceeded variant bounds".to_owned(),
        ));
    }
    for digest in [
        evidence.failed_trajectory_digest.as_str(),
        evidence.teacher_reflection_digest.as_str(),
        evidence.variant_set_digest.as_str(),
    ] {
        if !valid_digest(digest) {
            return Err(TtsrError::InvalidEvidence(
                "TTSR round evidence digest is invalid".to_owned(),
            ));
        }
    }
    let update = evidence.update.as_ref().ok_or_else(|| {
        TtsrError::InvalidEvidence("TTSR round has no ephemeral policy update".to_owned())
    })?;
    if update.state_ref.trim().is_empty()
        || update.state_ref.len() > MAX_TTSR_STATE_REF_BYTES
        || update.algorithm != algorithm
        || !valid_digest(&update.update_digest)
    {
        return Err(TtsrError::InvalidEvidence(
            "TTSR ephemeral policy update is invalid".to_owned(),
        ));
    }
    validate_evaluation(
        &evidence.candidate_evaluation,
        &request.held_out_snapshot_digest,
    )
}

fn score_improved(baseline: f64, candidate: f64, minimum_improvement: f64) -> bool {
    candidate > baseline && candidate - baseline >= minimum_improvement
}

pub fn sha256(bytes: &[u8]) -> String {
    format!("sha256:{:x}", Sha256::digest(bytes))
}

#[cfg(test)]
#[path = "ttsr/tests.rs"]
mod tests;
