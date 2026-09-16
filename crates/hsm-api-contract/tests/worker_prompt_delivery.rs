use hsm_api_contract::prepared_knowledge::PreparedKnowledge;
use hsm_api_contract::worker_events::{FrameIdentity, WorkerPromptDeliveryReceipt};
use serde_json::json;
use sha2::{Digest, Sha256};
use uuid::Uuid;

#[test]
fn clients_cannot_impersonate_the_host_delivery_event() {
    use hsm_api_contract::worker_events::is_host_only_execution_event;
    assert!(is_host_only_execution_event(
        "coding_worker_prompt_supplied"
    ));
    assert!(is_host_only_execution_event(
        "  CODING_WORKER_PROMPT_SUPPLIED  "
    ));
    assert!(!is_host_only_execution_event("operator_note"));
}

#[test]
fn delivery_receipt_binds_exact_manifest_prompt_without_retaining_its_text() {
    let identity = FrameIdentity {
        company_id: Uuid::new_v4(),
        task_id: Some(Uuid::new_v4()),
        run_id: Uuid::new_v4(),
        attempt_id: Uuid::new_v4(),
    };
    let prompt = "\u{feff}Préparer\r\nprivate meeting notes";
    let receipt = WorkerPromptDeliveryReceipt::after_verified_handshake(identity.clone(), prompt);
    let stored = serde_json::to_value(receipt).unwrap();
    assert_eq!(stored["identity"], serde_json::to_value(identity).unwrap());
    assert_eq!(
        stored["prompt_digest"],
        format!("sha256:{:x}", Sha256::digest(prompt.as_bytes()))
    );
    assert_eq!(stored["prompt_bytes"], prompt.len());
    assert_eq!(stored["stage"], "manifest_written_handshake_verified");
    assert_eq!(stored["boundary"], "subprocess_stdin");
    assert_eq!(stored["acknowledgement"], "run_token_only");
    assert_eq!(stored["model_consumption"], "not_attested");
    assert!(!stored.to_string().contains("private meeting notes"));
}

#[test]
fn delivery_digest_changes_when_only_line_endings_change() {
    let identity = FrameIdentity {
        company_id: Uuid::new_v4(),
        task_id: Some(Uuid::new_v4()),
        run_id: Uuid::new_v4(),
        attempt_id: Uuid::new_v4(),
    };
    let first = WorkerPromptDeliveryReceipt::after_verified_handshake(identity.clone(), "a\r\nb");
    let second = WorkerPromptDeliveryReceipt::after_verified_handshake(identity, "a\nb");
    assert_ne!(first.prompt_digest, second.prompt_digest);
}

#[test]
fn host_selected_handbook_lineage_is_bound_to_the_delivered_prompt_digest() {
    let document = "Approved handbook bytes.\n";
    let document_digest = format!("sha256:{:x}", Sha256::digest(document.as_bytes()));
    let files = [
        "BOARD_MINUTES_HANDBOOK.md",
        "workflows/board-minutes.json",
        "policies/document-governance.json",
        "policies/communication-approval.json",
        "approval-rules/consequential-actions.json",
    ]
    .map(|path| {
        json!({
            "path": path,
            "bytes": document.len(),
            "digest": document_digest,
            "text": document,
        })
    });
    let snapshot = json!({
        "schema": "hsm.company_os.workflow_knowledge.v1",
        "workflow": "gestion-velora-board-minutes",
        "authority": "reference_only",
        "files": files,
    });
    let snapshot_json = serde_json::to_string(&snapshot).unwrap();
    let snapshot_digest = format!("sha256:{:x}", Sha256::digest(snapshot_json.as_bytes()));
    let revision_id = Uuid::new_v4();
    let proposal_id = Uuid::new_v4();
    let decision_id = Uuid::new_v4();
    let prepared = PreparedKnowledge::from_retained_revision(
        &snapshot_json,
        &snapshot_digest,
        revision_id,
        proposal_id,
        Some(decision_id),
        &document_digest,
    )
    .unwrap();
    let prompt = prepared.append_to_prompt("Perform the approved workflow.");
    let admitted = prepared.bind_prompt(&prompt).unwrap();
    let receipt = WorkerPromptDeliveryReceipt::after_verified_handshake(
        FrameIdentity {
            company_id: Uuid::new_v4(),
            task_id: Some(Uuid::new_v4()),
            run_id: Uuid::new_v4(),
            attempt_id: Uuid::new_v4(),
        },
        &prompt,
    );

    assert_eq!(
        admitted.input["handbook_revision"],
        json!({
            "revision_id": revision_id,
            "source_proposal_id": proposal_id,
            "decision_id": decision_id,
            "document_digest": document_digest,
        })
    );
    assert_eq!(
        receipt.prompt_digest,
        format!("sha256:{:x}", Sha256::digest(prompt.as_bytes()))
    );
    assert_eq!(
        &prompt[admitted.start_byte..admitted.end_byte],
        &prompt[admitted.start_byte..],
        "the delivered prompt retains the entire admitted handbook context"
    );
    assert_eq!(receipt.boundary, "subprocess_stdin");
    assert_eq!(receipt.acknowledgement, "run_token_only");
}
