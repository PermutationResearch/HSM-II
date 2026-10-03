use super::*;
use async_trait::async_trait;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
use std::time::Duration;
use tokio::sync::Notify;

#[derive(Clone)]
struct DeterministicAdapter {
    capability: TtsrAdaptationCapability,
    candidate_score: f64,
    destroy: bool,
    state_ref: String,
}

#[async_trait]
impl TtsrAdapter for DeterministicAdapter {
    fn capability(&self) -> TtsrAdaptationCapability {
        self.capability.clone()
    }

    async fn evaluate_baseline(
        &self,
        request: &TtsrSessionRequest,
    ) -> Result<TtsrEvaluation, TtsrAdapterError> {
        Ok(TtsrEvaluation {
            snapshot_digest: request.held_out_snapshot_digest.clone(),
            score: 0.40,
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
            teacher_reflection_digest: digest('t'),
            variant_set_digest: digest('v'),
            variant_count: 4,
            update: Some(EphemeralPolicyUpdate {
                state_ref: self.state_ref.clone(),
                update_digest: digest('u'),
                algorithm: "grpo_lora".to_owned(),
            }),
            candidate_evaluation: TtsrEvaluation {
                snapshot_digest: request.held_out_snapshot_digest.clone(),
                score: self.candidate_score,
                evidence_digest: digest('e'),
            },
        })
    }

    async fn destroy_ephemeral_state(
        &self,
        request: &EphemeralDestructionRequest,
    ) -> Result<EphemeralDestructionReceipt, TtsrAdapterError> {
        if !self.destroy {
            return Err(TtsrAdapterError::new("destruction failed"));
        }
        Ok(destruction_receipt(request))
    }
}

fn digest(character: char) -> String {
    // `valid_digest` requires exactly 64 *lowercase hex* characters, so
    // repeating the label itself produced digests the request validator refuses
    // outright for any label outside 0-9a-f -- 'h', 'i', 'm', 't', 'u', 'v',
    // 'w' and 'x' are all used here. Encode the label's byte as hex instead:
    // still one deterministic digest per character, still distinct between
    // characters, but one the validator will actually accept.
    debug_assert!(character.is_ascii(), "digest labels are ASCII");
    format!("sha256:{}", format!("{:02x}", character as u8).repeat(32))
}

fn sealed_sample(id: &str, content: &str) -> TtsrDatasetSample {
    TtsrDatasetSample {
        sample_id: id.to_owned(),
        content: content.to_owned(),
        content_digest: sha256(content.as_bytes()),
    }
}

fn request() -> TtsrSessionRequest {
    let canonical_root = std::env::current_dir().unwrap().canonicalize().unwrap();
    let training_samples = vec![sealed_sample("train-1", "training example")];
    let held_out_samples = vec![sealed_sample("held-out-1", "held-out example")];
    TtsrSessionRequest::new(
        digest('m'),
        dataset_snapshot_digest(&training_samples).unwrap(),
        dataset_snapshot_digest(&held_out_samples).unwrap(),
        training_samples,
        held_out_samples,
        TtsrPromptBinding {
            student_prompt_receipt_digest: sha256(b"Student prompt"),
            teacher_prompt_receipt_digest: sha256(b"Teacher prompt"),
            student_prompt: "Student prompt".to_owned(),
            teacher_prompt: "Teacher prompt".to_owned(),
        },
        IsolatedWorkspaceBinding {
            workspace_id: "workspace-1".to_owned(),
            canonical_root,
            isolation_receipt_digest: digest('i'),
            base_content_digest: digest('c'),
            generation: 1,
        },
        TtsrLimits {
            max_rounds: 1,
            max_variants_per_round: 4,
            min_score_improvement: 0.05,
        },
    )
}

fn destruction_receipt(request: &EphemeralDestructionRequest) -> EphemeralDestructionReceipt {
    EphemeralDestructionReceipt {
        session_id: request.session_id,
        workspace_isolation_receipt_digest: request
            .workspace_binding
            .isolation_receipt_digest
            .clone(),
        state_ref_digests: request
            .updates
            .iter()
            .map(|update| sha256(update.state_ref.as_bytes()))
            .collect(),
        destroyed: true,
        evidence_digest: digest('d'),
    }
}

#[tokio::test]
async fn reflection_only_adapter_is_not_reported_as_ttsr() {
    let lab = TtsrLab::new(DeterministicAdapter {
        capability: TtsrAdaptationCapability::ReflectionOnly,
        candidate_score: 0.8,
        destroy: true,
        state_ref: "ephemeral/session-1/round-1".to_owned(),
    });

    let outcome = lab.run(request()).await.expect("bounded terminal outcome");
    assert_eq!(outcome.status, TtsrStatus::UnsupportedAdaptation);
    assert!(outcome.rounds.is_empty());
    assert!(outcome.destruction.is_none());
}

#[tokio::test]
async fn real_ephemeral_update_improves_then_is_destroyed() {
    let lab = TtsrLab::new(DeterministicAdapter {
        capability: TtsrAdaptationCapability::EphemeralPolicyUpdate {
            algorithm: "grpo_lora".to_owned(),
        },
        candidate_score: 0.72,
        destroy: true,
        state_ref: "ephemeral/session-1/round-1".to_owned(),
    });

    let outcome = lab.run(request()).await.expect("genuine TTSR session");
    assert_eq!(outcome.status, TtsrStatus::Improved);
    assert_eq!(
        outcome.baseline.as_ref().map(|value| value.score),
        Some(0.40)
    );
    assert_eq!(
        outcome.final_evaluation.as_ref().map(|value| value.score),
        Some(0.72)
    );
    assert_eq!(outcome.rounds.len(), 1);
    assert_eq!(
        outcome.rounds[0]
            .update
            .as_ref()
            .map(|update| update.state_ref.as_str()),
        Some("ephemeral/session-1/round-1"),
        "the cleanup reference remains available inside the in-memory outcome"
    );
    let serialized = serde_json::to_string(&outcome).expect("serializable TTSR outcome");
    assert!(
        !serialized.contains("ephemeral/session-1/round-1"),
        "adapter-owned state references must not escape the serialized outcome"
    );
    assert!(serialized.contains(&sha256(b"ephemeral/session-1/round-1")));
    assert_eq!(
        outcome
            .destruction
            .as_ref()
            .map(|receipt| receipt.destroyed),
        Some(true)
    );
}

#[tokio::test]
async fn overlapping_snapshots_and_ephemeral_state_leaks_fail_closed() {
    let lab = TtsrLab::new(DeterministicAdapter {
        capability: TtsrAdaptationCapability::EphemeralPolicyUpdate {
            algorithm: "grpo_lora".to_owned(),
        },
        candidate_score: 0.72,
        destroy: true,
        state_ref: "ephemeral/session-1/round-1".to_owned(),
    });
    let mut overlap = request();
    overlap.held_out_snapshot_digest = overlap.training_snapshot_digest.clone();
    assert_eq!(lab.run(overlap).await, Err(TtsrError::DatasetOverlap));

    let leaking = TtsrLab::new(DeterministicAdapter {
        capability: TtsrAdaptationCapability::EphemeralPolicyUpdate {
            algorithm: "grpo_lora".to_owned(),
        },
        candidate_score: 0.72,
        destroy: false,
        state_ref: "ephemeral/session-1/round-1".to_owned(),
    });
    assert_eq!(
        leaking.run(request()).await,
        Err(TtsrError::EphemeralStateLeak)
    );
}

#[tokio::test]
async fn sealed_sample_content_cannot_change_after_snapshot_admission() {
    let lab = TtsrLab::new(DeterministicAdapter {
        capability: TtsrAdaptationCapability::EphemeralPolicyUpdate {
            algorithm: "grpo_lora".to_owned(),
        },
        candidate_score: 0.72,
        destroy: true,
        state_ref: "ephemeral/session-1/round-1".to_owned(),
    });
    let mut input = request();
    input.training_samples[0].content = "tampered after sealing".to_owned();

    assert!(matches!(
        lab.run(input).await,
        Err(TtsrError::InvalidRequest(message))
            if message == "TTSR sealed dataset sample is invalid"
    ));
}

#[tokio::test]
async fn zero_improvement_threshold_is_rejected() {
    let lab = TtsrLab::new(DeterministicAdapter {
        capability: TtsrAdaptationCapability::EphemeralPolicyUpdate {
            algorithm: "grpo_lora".to_owned(),
        },
        candidate_score: 0.40,
        destroy: true,
        state_ref: "ephemeral/session-1/round-1".to_owned(),
    });
    let mut input = request();
    input.limits.min_score_improvement = 0.0;

    assert!(matches!(
        lab.run(input).await,
        Err(TtsrError::InvalidRequest(_))
    ));
}

#[tokio::test]
async fn oversized_state_reference_is_rejected_after_session_cleanup() {
    let lab = TtsrLab::new(DeterministicAdapter {
        capability: TtsrAdaptationCapability::EphemeralPolicyUpdate {
            algorithm: "grpo_lora".to_owned(),
        },
        candidate_score: 0.72,
        destroy: true,
        state_ref: "x".repeat(MAX_TTSR_STATE_REF_BYTES + 1),
    });

    assert!(matches!(
        lab.run(request()).await,
        Err(TtsrError::InvalidEvidence(message))
            if message == "TTSR ephemeral policy update is invalid"
    ));
}

#[derive(Clone)]
struct InvalidEvidenceAdapter {
    destroyed: Arc<AtomicBool>,
}

#[async_trait]
impl TtsrAdapter for InvalidEvidenceAdapter {
    fn capability(&self) -> TtsrAdaptationCapability {
        TtsrAdaptationCapability::EphemeralPolicyUpdate {
            algorithm: "grpo_lora".to_owned(),
        }
    }

    async fn evaluate_baseline(
        &self,
        request: &TtsrSessionRequest,
    ) -> Result<TtsrEvaluation, TtsrAdapterError> {
        Ok(TtsrEvaluation {
            snapshot_digest: request.held_out_snapshot_digest.clone(),
            score: 0.40,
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
            teacher_reflection_digest: digest('t'),
            variant_set_digest: digest('v'),
            variant_count: 1,
            update: Some(EphemeralPolicyUpdate {
                state_ref: "ephemeral/session-1/invalid-evidence".to_owned(),
                update_digest: digest('u'),
                algorithm: "grpo_lora".to_owned(),
            }),
            candidate_evaluation: TtsrEvaluation {
                snapshot_digest: digest('x'),
                score: 0.72,
                evidence_digest: digest('e'),
            },
        })
    }

    async fn destroy_ephemeral_state(
        &self,
        request: &EphemeralDestructionRequest,
    ) -> Result<EphemeralDestructionReceipt, TtsrAdapterError> {
        self.destroyed.store(true, Ordering::SeqCst);
        Ok(destruction_receipt(request))
    }
}

#[tokio::test]
async fn ephemeral_update_is_destroyed_when_later_evidence_is_invalid() {
    let destroyed = Arc::new(AtomicBool::new(false));
    let lab = TtsrLab::new(InvalidEvidenceAdapter {
        destroyed: destroyed.clone(),
    });

    assert!(matches!(
        lab.run(request()).await,
        Err(TtsrError::InvalidEvidence(_))
    ));
    assert!(
        destroyed.load(Ordering::SeqCst),
        "adapter-owned ephemeral state must be destroyed before returning"
    );
}

#[derive(Clone)]
struct ContinualAdapter {
    rounds: Arc<AtomicUsize>,
    destroys: Arc<AtomicUsize>,
}

#[async_trait]
impl TtsrAdapter for ContinualAdapter {
    fn capability(&self) -> TtsrAdaptationCapability {
        TtsrAdaptationCapability::EphemeralPolicyUpdate {
            algorithm: "grpo_lora".to_owned(),
        }
    }

    async fn evaluate_baseline(
        &self,
        request: &TtsrSessionRequest,
    ) -> Result<TtsrEvaluation, TtsrAdapterError> {
        Ok(TtsrEvaluation {
            snapshot_digest: request.held_out_snapshot_digest.clone(),
            score: 0.40,
            evidence_digest: digest('b'),
        })
    }

    async fn adapt_round(
        &self,
        request: &TtsrRoundRequest,
    ) -> Result<TtsrRoundEvidence, TtsrAdapterError> {
        let observed = self.rounds.fetch_add(1, Ordering::SeqCst) + 1;
        assert_eq!(usize::from(request.round), observed);
        if request.round == 1 {
            assert!(request.prior_update.is_none());
        } else {
            assert_eq!(
                request
                    .prior_update
                    .as_ref()
                    .map(|update| update.state_ref.as_str()),
                Some("ephemeral/session-1/continual")
            );
        }
        Ok(TtsrRoundEvidence {
            base_model_digest: request.base_model_digest.clone(),
            failed_trajectory_digest: digest('f'),
            teacher_reflection_digest: digest('t'),
            variant_set_digest: digest('v'),
            variant_count: 2,
            update: Some(EphemeralPolicyUpdate {
                state_ref: "ephemeral/session-1/continual".to_owned(),
                update_digest: if request.round == 1 {
                    digest('u')
                } else {
                    digest('w')
                },
                algorithm: "grpo_lora".to_owned(),
            }),
            candidate_evaluation: TtsrEvaluation {
                snapshot_digest: request.held_out_snapshot_digest.clone(),
                score: if request.round == 1 { 0.42 } else { 0.72 },
                evidence_digest: digest('e'),
            },
        })
    }

    async fn destroy_ephemeral_state(
        &self,
        request: &EphemeralDestructionRequest,
    ) -> Result<EphemeralDestructionReceipt, TtsrAdapterError> {
        self.destroys.fetch_add(1, Ordering::SeqCst);
        Ok(destruction_receipt(request))
    }
}

#[tokio::test]
async fn rounds_continue_one_ephemeral_policy_and_destroy_it_once_at_settlement() {
    let rounds = Arc::new(AtomicUsize::new(0));
    let destroys = Arc::new(AtomicUsize::new(0));
    let lab = TtsrLab::new(ContinualAdapter {
        rounds: rounds.clone(),
        destroys: destroys.clone(),
    });
    let mut request = request();
    request.limits.max_rounds = 2;
    request.limits.min_score_improvement = 0.20;

    let outcome = lab.run(request).await.expect("continual TTSR outcome");

    assert_eq!(outcome.status, TtsrStatus::Improved);
    assert_eq!(outcome.rounds.len(), 2);
    assert_eq!(rounds.load(Ordering::SeqCst), 2);
    assert_eq!(destroys.load(Ordering::SeqCst), 1);
}

#[derive(Clone)]
struct CancellationAdapter {
    entered: Arc<Notify>,
    release: Arc<Notify>,
    destroyed: Arc<Notify>,
    destruction_request: Arc<Mutex<Option<EphemeralDestructionRequest>>>,
}

#[derive(Clone)]
struct BaselineCancellationAdapter {
    entered: Arc<Notify>,
    release: Arc<Notify>,
    destroyed: Arc<Notify>,
}

#[async_trait]
impl TtsrAdapter for BaselineCancellationAdapter {
    fn capability(&self) -> TtsrAdaptationCapability {
        TtsrAdaptationCapability::EphemeralPolicyUpdate {
            algorithm: "grpo_lora".to_owned(),
        }
    }

    async fn evaluate_baseline(
        &self,
        _request: &TtsrSessionRequest,
    ) -> Result<TtsrEvaluation, TtsrAdapterError> {
        self.entered.notify_one();
        self.release.notified().await;
        Err(TtsrAdapterError::new("test baseline released"))
    }

    async fn adapt_round(
        &self,
        _request: &TtsrRoundRequest,
    ) -> Result<TtsrRoundEvidence, TtsrAdapterError> {
        unreachable!("baseline cancellation must not reach adaptation")
    }

    async fn destroy_ephemeral_state(
        &self,
        request: &EphemeralDestructionRequest,
    ) -> Result<EphemeralDestructionReceipt, TtsrAdapterError> {
        self.destroyed.notify_one();
        Ok(destruction_receipt(request))
    }
}

#[tokio::test]
async fn abort_during_baseline_reaps_the_session_scoped_lease() {
    let entered = Arc::new(Notify::new());
    let destroyed = Arc::new(Notify::new());
    let lab = TtsrLab::new(BaselineCancellationAdapter {
        entered: entered.clone(),
        release: Arc::new(Notify::new()),
        destroyed: destroyed.clone(),
    });
    let run = tokio::spawn(async move { lab.run(request()).await });

    tokio::time::timeout(Duration::from_secs(2), entered.notified())
        .await
        .expect("adapter entered baseline evaluation");
    run.abort();
    assert!(run.await.expect_err("run was aborted").is_cancelled());
    tokio::time::timeout(Duration::from_secs(2), destroyed.notified())
        .await
        .expect("cancellation reaper destroyed the baseline session lease");
}

#[async_trait]
impl TtsrAdapter for CancellationAdapter {
    fn capability(&self) -> TtsrAdaptationCapability {
        TtsrAdaptationCapability::EphemeralPolicyUpdate {
            algorithm: "grpo_lora".to_owned(),
        }
    }

    async fn evaluate_baseline(
        &self,
        request: &TtsrSessionRequest,
    ) -> Result<TtsrEvaluation, TtsrAdapterError> {
        Ok(TtsrEvaluation {
            snapshot_digest: request.held_out_snapshot_digest.clone(),
            score: 0.40,
            evidence_digest: digest('b'),
        })
    }

    async fn adapt_round(
        &self,
        request: &TtsrRoundRequest,
    ) -> Result<TtsrRoundEvidence, TtsrAdapterError> {
        assert!(!request.session_id.is_nil());
        self.entered.notify_one();
        self.release.notified().await;
        Err(TtsrAdapterError::new("test adaptation released"))
    }

    async fn destroy_ephemeral_state(
        &self,
        request: &EphemeralDestructionRequest,
    ) -> Result<EphemeralDestructionReceipt, TtsrAdapterError> {
        *self
            .destruction_request
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(request.clone());
        self.destroyed.notify_one();
        Ok(destruction_receipt(request))
    }
}

#[tokio::test]
async fn abort_during_first_adaptation_reaps_the_session_scoped_lease() {
    let entered = Arc::new(Notify::new());
    let destroyed = Arc::new(Notify::new());
    let destruction_request = Arc::new(Mutex::new(None));
    let lab = TtsrLab::new(CancellationAdapter {
        entered: entered.clone(),
        release: Arc::new(Notify::new()),
        destroyed: destroyed.clone(),
        destruction_request: destruction_request.clone(),
    });
    let input = request();
    let session_id = input.session_id();
    let run = tokio::spawn(async move { lab.run(input).await });

    tokio::time::timeout(Duration::from_secs(2), entered.notified())
        .await
        .expect("adapter entered its first adaptation");
    run.abort();
    assert!(run.await.expect_err("run was aborted").is_cancelled());
    tokio::time::timeout(Duration::from_secs(2), destroyed.notified())
        .await
        .expect("cancellation reaper destroyed the session lease");

    let request = destruction_request
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
        .expect("destruction request was captured");
    assert_eq!(request.session_id, session_id);
    assert!(
        request.updates.is_empty(),
        "first-round cancellation must be reapable before an update reference exists"
    );
}

#[tokio::test]
async fn session_constructor_generates_unique_non_nil_identity() {
    let first = request().session_id();
    let second = request().session_id();
    assert!(!first.is_nil());
    assert!(!second.is_nil());
    assert_ne!(first, second);
}

#[cfg(unix)]
#[tokio::test]
async fn owned_trainer_runs_in_verified_workspace_without_ambient_environment() {
    use std::os::unix::fs::PermissionsExt;

    let root = std::env::temp_dir().join(format!("hsm-ttsr-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&root).expect("create trainer workspace");
    let root = root.canonicalize().expect("canonical trainer workspace");
    let trainer = root.join("trainer.sh");
    std::fs::write(
        &trainer,
        format!(
            "#!/bin/sh\nexpected=$1\noperation=$2\n[ \"$(pwd -P)\" = \"$expected\" ] || exit 40\n[ -z \"${{HSM_TTSR_TEST_AMBIENT+x}}\" ] || exit 41\n[ \"$operation\" = baseline ] || exit 42\ncat >/dev/null\nprintf '%s' '{{\"snapshot_digest\":\"{}\",\"score\":0.4,\"evidence_digest\":\"{}\"}}'\n",
            digest('h'),
            digest('b')
        ),
    )
    .expect("write trainer fixture");
    let mut permissions = std::fs::metadata(&trainer).unwrap().permissions();
    permissions.set_mode(0o700);
    std::fs::set_permissions(&trainer, permissions).expect("make trainer executable");
    let adapter = OwnedTrainerProcessAdapter::new(
        &trainer,
        vec![root.to_string_lossy().into_owned()],
        "grpo_lora",
        Duration::from_secs(2),
    )
    .expect("owned trainer adapter");
    let mut input = request();
    input.workspace_binding.canonical_root = root.clone();
    std::env::set_var("HSM_TTSR_TEST_AMBIENT", "must-not-leak");
    let result = adapter.evaluate_baseline(&input).await;
    std::env::remove_var("HSM_TTSR_TEST_AMBIENT");
    std::fs::remove_dir_all(&root).expect("remove trainer workspace");

    let evaluation = result.expect("hardened trainer invocation");
    assert_eq!(evaluation.snapshot_digest, digest('h'));
    assert_eq!(evaluation.evidence_digest, digest('b'));
}

#[cfg(unix)]
#[tokio::test]
async fn owned_trainer_rejects_oversized_serialized_request_before_spawn() {
    use std::os::unix::fs::PermissionsExt;

    let root = std::env::temp_dir().join(format!("hsm-ttsr-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&root).expect("create trainer workspace");
    let root = root.canonicalize().expect("canonical trainer workspace");
    let marker = root.join("spawned");
    let trainer = root.join("trainer.sh");
    std::fs::write(
        &trainer,
        format!("#!/bin/sh\ntouch '{}'\nexit 1\n", marker.display()),
    )
    .expect("write trainer fixture");
    let mut permissions = std::fs::metadata(&trainer).unwrap().permissions();
    permissions.set_mode(0o700);
    std::fs::set_permissions(&trainer, permissions).expect("make trainer executable");
    let adapter =
        OwnedTrainerProcessAdapter::new(&trainer, Vec::new(), "grpo_lora", Duration::from_secs(2))
            .expect("owned trainer adapter");
    let mut input = request();
    input.workspace_binding.canonical_root = root.clone();
    input.base_model_digest = "x".repeat(MAX_TTSR_REQUEST_BYTES + 1);

    let error = adapter
        .evaluate_baseline(&input)
        .await
        .expect_err("oversized request must fail closed");

    assert_eq!(
        error.message,
        "TTSR trainer request exceeded the bounded envelope"
    );
    assert!(
        !marker.exists(),
        "oversized input must be rejected pre-spawn"
    );
    std::fs::remove_dir_all(&root).expect("remove trainer workspace");
}

#[cfg(unix)]
#[tokio::test]
async fn owned_trainer_revalidates_pinned_file_identity_before_each_spawn() {
    use std::os::unix::fs::PermissionsExt;

    let root = std::env::temp_dir().join(format!("hsm-ttsr-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&root).expect("create trainer workspace");
    let root = root.canonicalize().expect("canonical trainer workspace");
    let trainer = root.join("trainer.sh");
    let original = b"#!/bin/sh\nexit 0\n";
    std::fs::write(&trainer, original).expect("write trainer fixture");
    let mut permissions = std::fs::metadata(&trainer).unwrap().permissions();
    permissions.set_mode(0o700);
    std::fs::set_permissions(&trainer, permissions.clone()).expect("make trainer executable");
    let adapter = OwnedTrainerProcessAdapter::new_pinned(
        &trainer,
        &sha256(original),
        Vec::new(),
        "grpo_lora",
        Duration::from_secs(2),
    )
    .expect("pinned owned trainer adapter");
    std::fs::write(&trainer, b"#!/bin/sh\nexit 7\n").expect("replace trainer content");
    std::fs::set_permissions(&trainer, permissions).expect("retain trainer execute permission");
    let mut input = request();
    input.workspace_binding.canonical_root = root.clone();

    let error = adapter
        .evaluate_baseline(&input)
        .await
        .expect_err("changed trainer identity must fail closed");

    assert_eq!(error.message, "TTSR trainer executable identity changed");
    std::fs::remove_dir_all(&root).expect("remove trainer workspace");
}

#[cfg(unix)]
#[tokio::test]
async fn owned_trainer_timeout_covers_blocked_stdin_write() {
    use std::os::unix::fs::PermissionsExt;

    let root = std::env::temp_dir().join(format!("hsm-ttsr-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&root).expect("create trainer workspace");
    let root = root.canonicalize().expect("canonical trainer workspace");
    let trainer = root.join("trainer.sh");
    std::fs::write(&trainer, "#!/bin/sh\nexec sleep 5\n").expect("write trainer fixture");
    let mut permissions = std::fs::metadata(&trainer).unwrap().permissions();
    permissions.set_mode(0o700);
    std::fs::set_permissions(&trainer, permissions).expect("make trainer executable");
    let adapter = OwnedTrainerProcessAdapter::new(
        &trainer,
        Vec::new(),
        "grpo_lora",
        Duration::from_millis(100),
    )
    .expect("owned trainer adapter");
    let mut input = request();
    input.workspace_binding.canonical_root = root.clone();
    input.base_model_digest = "x".repeat(512 * 1024);

    let result = tokio::time::timeout(Duration::from_secs(2), adapter.evaluate_baseline(&input))
        .await
        .expect("adapter's own operation timeout must include stdin writes");

    assert_eq!(
        result.expect_err("blocked trainer must time out").message,
        "TTSR trainer operation timed out"
    );
    std::fs::remove_dir_all(&root).expect("remove trainer workspace");
}
