use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

fn step(
    id: &str,
    kind: ResearchStepKind,
    dependencies: &[&str],
    worker_identity: &str,
) -> ResearchStep {
    ResearchStep {
        id: id.to_string(),
        kind,
        dependencies: dependencies
            .iter()
            .map(|value| (*value).to_string())
            .collect(),
        worker_identity: worker_identity.to_string(),
        budget: StepBudget {
            tool_calls: 2,
            tokens: 100,
        },
    }
}

fn standard_plan(deadline: Duration) -> ResearchPlan {
    ResearchPlan {
        // Deliberately unsorted to prove scheduler ordering does not depend on input ordering.
        steps: vec![
            step(
                "verify",
                ResearchStepKind::CitationVerifier,
                &["synthesize"],
                "skeptic",
            ),
            step(
                "retrieve-b",
                ResearchStepKind::Retrieval,
                &["plan"],
                "search-b",
            ),
            step(
                "synthesize",
                ResearchStepKind::Synthesis,
                &["retrieve-a", "retrieve-b"],
                "writer",
            ),
            step("plan", ResearchStepKind::Planner, &[], "planner"),
            step(
                "retrieve-a",
                ResearchStepKind::Retrieval,
                &["plan"],
                "search-a",
            ),
        ],
        budget: ResearchBudget {
            max_workers: 2,
            max_steps: 5,
            max_tool_calls: 10,
            max_tokens: 500,
            deadline,
        },
    }
}

fn empty_artifact(step: &ResearchStep) -> EvidenceArtifact {
    EvidenceArtifact {
        artifact_ref: format!("artifact:{}.json", step.id),
        produced_by: step.worker_identity.clone(),
        evidence: Vec::new(),
        citations: Vec::new(),
        citation_verdicts: Vec::new(),
    }
}

#[test]
fn rejects_cycles_and_non_independent_verifier_identity() {
    let mut plan = standard_plan(Duration::from_secs(1));
    plan.steps
        .iter_mut()
        .find(|step| step.id == "plan")
        .unwrap()
        .dependencies = vec!["verify".to_string()];
    assert_eq!(
        ResearchWorkflowExecutor::validate(&plan),
        Err(PlanValidationError::Cycle)
    );

    let mut plan = standard_plan(Duration::from_secs(1));
    plan.steps
        .iter_mut()
        .find(|step| step.id == "verify")
        .unwrap()
        .worker_identity = "writer".to_string();
    assert!(matches!(
        ResearchWorkflowExecutor::validate(&plan),
        Err(PlanValidationError::InvalidShape(message))
            if message.contains("identity")
    ));

    for reused_identity in ["planner", "search-a"] {
        let mut plan = standard_plan(Duration::from_secs(1));
        plan.steps
            .iter_mut()
            .find(|step| step.id == "verify")
            .unwrap()
            .worker_identity = reused_identity.to_string();
        assert!(matches!(
            ResearchWorkflowExecutor::validate(&plan),
            Err(PlanValidationError::InvalidShape(message))
                if message.contains("identity")
        ));
    }
}

#[test]
fn rejects_global_step_tool_call_and_token_overallocation() {
    let mut plan = standard_plan(Duration::from_secs(1));
    plan.budget.max_steps = 4;
    assert_eq!(
        ResearchWorkflowExecutor::validate(&plan),
        Err(PlanValidationError::TooManySteps {
            actual: 5,
            limit: 4
        })
    );

    let mut plan = standard_plan(Duration::from_secs(1));
    plan.budget.max_tool_calls = 9;
    assert!(matches!(
        ResearchWorkflowExecutor::validate(&plan),
        Err(PlanValidationError::BudgetAllocationExceeded(message))
            if message.contains("tool calls")
    ));

    let mut plan = standard_plan(Duration::from_secs(1));
    plan.budget.max_tokens = 499;
    assert!(matches!(
        ResearchWorkflowExecutor::validate(&plan),
        Err(PlanValidationError::BudgetAllocationExceeded(message))
            if message.contains("tokens")
    ));
}

#[tokio::test]
async fn executes_only_ready_retrievals_concurrently_and_verifies_citations() {
    let active = Arc::new(AtomicUsize::new(0));
    let peak = Arc::new(AtomicUsize::new(0));
    let starts = Arc::new(Mutex::new(Vec::new()));
    let report = ResearchWorkflowExecutor::execute(
        standard_plan(Duration::from_secs(2)),
        CancellationToken::new(),
        {
            let active = active.clone();
            let peak = peak.clone();
            let starts = starts.clone();
            move |request| {
                let active = active.clone();
                let peak = peak.clone();
                let starts = starts.clone();
                async move {
                    starts.lock().unwrap().push(request.step.id.clone());
                    request.context.charge_tokens(10).unwrap();
                    let mut artifact = empty_artifact(&request.step);
                    match request.step.kind {
                        ResearchStepKind::Retrieval => {
                            request.context.charge_tool_calls(1).unwrap();
                            let now = active.fetch_add(1, Ordering::SeqCst) + 1;
                            peak.fetch_max(now, Ordering::SeqCst);
                            tokio::time::sleep(Duration::from_millis(20)).await;
                            active.fetch_sub(1, Ordering::SeqCst);
                            artifact.evidence.push(EvidenceRef {
                                artifact_ref: format!("evidence:{}", request.step.id),
                            });
                        }
                        ResearchStepKind::Synthesis => artifact.citations.push(Citation {
                            id: "claim-1".to_string(),
                            claim: "The first retrieval returned evidence.".to_string(),
                            evidence: vec![EvidenceRef {
                                artifact_ref: "evidence:retrieve-a".to_string(),
                            }],
                        }),
                        ResearchStepKind::CitationVerifier => {
                            artifact.citation_verdicts.push(CitationVerdict {
                                citation_id: "claim-1".to_string(),
                                supported: true,
                                evidence: vec![EvidenceRef {
                                    artifact_ref: "evidence:retrieve-a".to_string(),
                                }],
                                reason_code: "source_entails_claim".to_string(),
                            });
                        }
                        ResearchStepKind::Planner => {}
                    }
                    Ok(artifact)
                }
            }
        },
    )
    .await
    .unwrap();

    assert_eq!(report.outcome, TerminalOutcome::Completed);
    assert_eq!(peak.load(Ordering::SeqCst), 2);
    assert_eq!(report.usage.tool_calls, 2);
    assert_eq!(report.usage.tokens, 50);
    assert_eq!(
        *starts.lock().unwrap(),
        vec!["plan", "retrieve-a", "retrieve-b", "synthesize", "verify"]
    );
}

#[tokio::test]
async fn unsupported_citation_fails_finalization() {
    let report = ResearchWorkflowExecutor::execute(
        standard_plan(Duration::from_secs(1)),
        CancellationToken::new(),
        |request| async move {
            let mut artifact = empty_artifact(&request.step);
            match request.step.kind {
                ResearchStepKind::Retrieval => artifact.evidence.push(EvidenceRef {
                    artifact_ref: format!("evidence:{}", request.step.id),
                }),
                ResearchStepKind::Synthesis => artifact.citations.push(Citation {
                    id: "claim-unsupported".to_string(),
                    claim: "This claim is not supported.".to_string(),
                    evidence: vec![EvidenceRef {
                        artifact_ref: "evidence:retrieve-a".to_string(),
                    }],
                }),
                ResearchStepKind::CitationVerifier => {
                    artifact.citation_verdicts.push(CitationVerdict {
                        citation_id: "claim-unsupported".to_string(),
                        supported: false,
                        evidence: vec![EvidenceRef {
                            artifact_ref: "evidence:retrieve-a".to_string(),
                        }],
                        reason_code: "source_does_not_support_claim".to_string(),
                    });
                }
                ResearchStepKind::Planner => {}
            }
            Ok(artifact)
        },
    )
    .await
    .unwrap();
    assert_eq!(
        report.outcome,
        TerminalOutcome::FinalizationFailed {
            unsupported_citations: vec!["claim-unsupported".to_string()]
        }
    );
}

#[test]
fn budget_over_policy_ceiling_is_rejected() {
    let mut plan = standard_plan(Duration::from_secs(1));
    plan.budget.max_workers = MAX_PLAN_WORKERS + 1;
    let error = ResearchWorkflowExecutor::validate(&plan).unwrap_err();
    assert!(matches!(error, PlanValidationError::InvalidBudget(_)));

    let mut plan = standard_plan(Duration::from_secs(1));
    plan.budget.deadline = MAX_PLAN_DEADLINE + Duration::from_secs(1);
    let error = ResearchWorkflowExecutor::validate(&plan).unwrap_err();
    assert!(matches!(error, PlanValidationError::InvalidBudget(_)));
}

#[tokio::test]
async fn zero_citation_synthesis_does_not_complete() {
    let report = ResearchWorkflowExecutor::execute(
        standard_plan(Duration::from_secs(1)),
        CancellationToken::new(),
        |request| async move {
            let mut artifact = empty_artifact(&request.step);
            if request.step.kind == ResearchStepKind::Retrieval {
                artifact.evidence.push(EvidenceRef {
                    artifact_ref: format!("evidence:{}", request.step.id),
                });
            }
            Ok(artifact)
        },
    )
    .await
    .unwrap();
    assert_eq!(
        report.outcome,
        TerminalOutcome::FinalizationFailed {
            unsupported_citations: vec!["synthesis_produced_no_citations".to_string()]
        }
    );
}

#[tokio::test]
async fn subset_verdict_evidence_does_not_support_citation() {
    let report = ResearchWorkflowExecutor::execute(
        standard_plan(Duration::from_secs(1)),
        CancellationToken::new(),
        |request| async move {
            let mut artifact = empty_artifact(&request.step);
            match request.step.kind {
                ResearchStepKind::Retrieval => artifact.evidence.push(EvidenceRef {
                    artifact_ref: format!("evidence:{}", request.step.id),
                }),
                ResearchStepKind::Synthesis => artifact.citations.push(Citation {
                    id: "claim-two-refs".to_string(),
                    claim: "Two references back this claim.".to_string(),
                    evidence: vec![
                        EvidenceRef {
                            artifact_ref: "evidence:retrieve-a".to_string(),
                        },
                        EvidenceRef {
                            artifact_ref: "evidence:retrieve-b".to_string(),
                        },
                    ],
                }),
                ResearchStepKind::CitationVerifier => {
                    // Attests only one of the two cited references: a subset
                    // verdict must not carry the unverified companion.
                    artifact.citation_verdicts.push(CitationVerdict {
                        citation_id: "claim-two-refs".to_string(),
                        supported: true,
                        evidence: vec![EvidenceRef {
                            artifact_ref: "evidence:retrieve-a".to_string(),
                        }],
                        reason_code: "partial_attestation".to_string(),
                    });
                }
                ResearchStepKind::Planner => {}
            }
            Ok(artifact)
        },
    )
    .await
    .unwrap();
    assert_eq!(
        report.outcome,
        TerminalOutcome::FinalizationFailed {
            unsupported_citations: vec!["claim-two-refs".to_string()]
        }
    );
}

#[tokio::test]
async fn blank_citation_claim_is_rejected_before_verification() {
    let report = ResearchWorkflowExecutor::execute(
        standard_plan(Duration::from_secs(1)),
        CancellationToken::new(),
        |request| async move {
            let mut artifact = empty_artifact(&request.step);
            match request.step.kind {
                ResearchStepKind::Retrieval => artifact.evidence.push(EvidenceRef {
                    artifact_ref: format!("evidence:{}", request.step.id),
                }),
                ResearchStepKind::Synthesis => artifact.citations.push(Citation {
                    id: "blank-claim".to_string(),
                    claim: "  ".to_string(),
                    evidence: vec![EvidenceRef {
                        artifact_ref: "evidence:retrieve-a".to_string(),
                    }],
                }),
                ResearchStepKind::Planner | ResearchStepKind::CitationVerifier => {}
            }
            Ok(artifact)
        },
    )
    .await
    .unwrap();

    assert_eq!(report.outcome, TerminalOutcome::PartialFailure);
    let synthesis = report
        .steps
        .iter()
        .find(|record| record.step_id == "synthesize")
        .expect("synthesis step exists");
    assert!(matches!(
        &synthesis.status,
        StepExecutionStatus::Failed(failure) if failure.code == "invalid_citation"
    ));
}

#[test]
fn resource_meter_refuses_hard_budget_overrun() {
    let context = WorkerContext::new(
        StepBudget {
            tool_calls: 1,
            tokens: 8,
        },
        Instant::now() + Duration::from_secs(1),
        CancellationToken::new(),
    );
    assert_eq!(context.charge_tool_calls(1), Ok(()));
    assert_eq!(
        context.charge_tool_calls(1),
        Err(BudgetChargeError::ToolCallsExceeded { limit: 1 })
    );
    assert_eq!(
        context.charge_tokens(9),
        Err(BudgetChargeError::TokensExceeded { limit: 8 })
    );
    assert_eq!(
        context.usage(),
        ResourceUsage {
            tool_calls: 1,
            tokens: 0
        }
    );
}

#[tokio::test]
async fn deadline_aborts_running_wave_with_typed_terminal_outcome() {
    let report = ResearchWorkflowExecutor::execute(
        standard_plan(Duration::from_millis(10)),
        CancellationToken::new(),
        |request| async move {
            if request.step.kind == ResearchStepKind::Retrieval {
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
            Ok(empty_artifact(&request.step))
        },
    )
    .await
    .unwrap();
    assert_eq!(report.outcome, TerminalOutcome::TimedOut);
    assert!(report.steps.iter().all(|step| matches!(
        step.status,
        StepExecutionStatus::Succeeded | StepExecutionStatus::TimedOut
    )));
}

#[tokio::test]
async fn cancellation_aborts_running_workers() {
    let cancellation = CancellationToken::new();
    let canceller = cancellation.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(10)).await;
        canceller.cancel();
    });
    let report = ResearchWorkflowExecutor::execute(
        standard_plan(Duration::from_secs(1)),
        cancellation,
        |request| async move {
            if request.step.kind == ResearchStepKind::Retrieval {
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
            Ok(empty_artifact(&request.step))
        },
    )
    .await
    .unwrap();
    assert_eq!(report.outcome, TerminalOutcome::Cancelled);
    assert!(
        report
            .steps
            .iter()
            .any(|step| { matches!(step.status, StepExecutionStatus::Cancelled) })
    );
}

#[tokio::test]
async fn retrieval_failure_is_partial_and_blocks_dependents() {
    let report = ResearchWorkflowExecutor::execute(
        standard_plan(Duration::from_secs(1)),
        CancellationToken::new(),
        |request| async move {
            if request.step.id == "retrieve-b" {
                return Err(WorkerFailure::new("source_unavailable", "search failed"));
            }
            let mut artifact = empty_artifact(&request.step);
            if request.step.kind == ResearchStepKind::Retrieval {
                artifact.evidence.push(EvidenceRef {
                    artifact_ref: format!("evidence:{}", request.step.id),
                });
            }
            Ok(artifact)
        },
    )
    .await
    .unwrap();
    assert_eq!(report.outcome, TerminalOutcome::PartialFailure);
    assert!(report.steps.iter().any(|step| {
        step.step_id == "synthesize" && matches!(step.status, StepExecutionStatus::Blocked { .. })
    }));
}
