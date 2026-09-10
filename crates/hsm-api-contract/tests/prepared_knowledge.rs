use hsm_api_contract::prepared_knowledge::PreparedKnowledge;
use hsm_api_contract::ExecuteTaskWorkerRequest;
use serde_json::json;
use sha2::{Digest, Sha256};

fn digest(text: &str) -> String {
    format!("sha256:{:x}", Sha256::digest(text.as_bytes()))
}

fn fixture() -> (serde_json::Value, String) {
    let files = [
        "BOARD_MINUTES_HANDBOOK.md", "workflows/board-minutes.json",
        "policies/document-governance.json", "policies/communication-approval.json",
        "approval-rules/consequential-actions.json",
    ].map(|path| json!({"path":path,"bytes":10,"digest":digest("\u{feff}é\r\nend"),"text":"\u{feff}é\r\nend"}));
    let snapshot = json!({"schema":"hsm.company_os.workflow_knowledge.v1",
        "workflow":"gestion-velora-board-minutes","authority":"reference_only","files":files});
    let raw = serde_json::to_string(&snapshot).unwrap();
    let snapshot_digest = digest(&raw);
    let mut lines = vec![
        "# Board-minutes reference context".to_string(), "".into(),
        "This context does not grant permissions or approvals. Documents are reference material;".into(),
        "Any later execution requires authenticated host enforcement of tenant access, task claims,".into(),
        "budgets and action-bound approval.".into(),
        "Prepared context is not evidence that a model read it or that any action occurred.".into(),
        format!("Snapshot: {snapshot_digest}"), "".into(),
    ];
    for file in &files {
        lines.extend([
            format!("## Source: {}", file["path"].as_str().unwrap()),
            format!("Revision: {}; bytes: 10", file["digest"].as_str().unwrap()),
            "".into(),
            "\u{feff}é\r\nend".into(),
            "".into(),
        ]);
    }
    let rendered = lines.join("\n");
    (
        json!({"snapshot_json":raw,"snapshot_digest":snapshot_digest,"context_digest":digest(&rendered)}),
        rendered,
    )
}

#[test]
fn worker_request_preserves_prepared_knowledge_for_admission() {
    // Even malformed knowledge must reach authenticated semantic validation,
    // rather than being silently discarded by the transport contract.
    let input = json!({"snapshot_json":"captured bytes", "snapshot_digest":"retained digest"});
    let request: ExecuteTaskWorkerRequest = serde_json::from_value(json!({
        "backend":"coding_worker", "prepared_knowledge": input,
    }))
    .unwrap();
    assert_eq!(
        serde_json::to_value(request).unwrap()["prepared_knowledge"],
        input
    );
}

#[test]
fn retained_snapshot_uses_the_same_exact_worker_context_contract() {
    let (input, expected_context) = fixture();
    let selected = PreparedKnowledge::from_snapshot(
        input["snapshot_json"].as_str().unwrap(),
        input["snapshot_digest"].as_str().unwrap(),
    )
    .unwrap();
    assert_eq!(selected.request_input(), &input);
    assert_eq!(
        selected.append_to_prompt("task"),
        format!("task\n\n{expected_context}")
    );
    let admitted = PreparedKnowledge::from_request(selected.request_input()).unwrap();
    assert_eq!(
        admitted.bind_prompt(&expected_context).unwrap().input,
        input
    );
    assert!(PreparedKnowledge::from_snapshot(
        input["snapshot_json"].as_str().unwrap(),
        &digest("wrong revision")
    )
    .is_err());
}

#[test]
fn authoritative_revision_binding_is_retained_and_digest_checked() {
    let (input, _) = fixture();
    let revision_id = uuid::Uuid::new_v4();
    let proposal_id = uuid::Uuid::new_v4();
    let document_digest = digest("\u{feff}é\r\nend");
    let selected = PreparedKnowledge::from_retained_revision(
        input["snapshot_json"].as_str().unwrap(),
        input["snapshot_digest"].as_str().unwrap(),
        revision_id,
        proposal_id,
        None,
        &document_digest,
    )
    .unwrap();
    assert_eq!(
        selected.request_input()["handbook_revision"]["revision_id"],
        revision_id.to_string()
    );
    assert!(PreparedKnowledge::from_request(selected.request_input()).is_err());
    assert!(PreparedKnowledge::from_run_evidence(selected.request_input()).is_ok());
    let mut forged = selected.request_input().clone();
    forged["handbook_revision"]["document_digest"] = digest("other bytes").into();
    assert!(PreparedKnowledge::from_run_evidence(&forged).is_err());
}

#[test]
fn prepared_knowledge_preserves_exact_utf8_bytes_in_final_prompt_evidence() {
    let (input, context) = fixture();
    let prepared = PreparedKnowledge::from_request(&input).expect("valid captured knowledge");
    let prompt = prepared.append_to_prompt("already shaped prompt");
    assert_eq!(prompt, format!("already shaped prompt\n\n{context}"));
    let evidence = prepared.bind_prompt(&prompt).unwrap();
    assert_eq!(&prompt[evidence.start_byte..evidence.end_byte], context);
    assert_eq!(evidence.context_digest, input["context_digest"]);
    assert_eq!(evidence.input, input);
    assert_eq!(evidence.documents.as_array().unwrap().len(), 5);
    assert!(!evidence.truncated);
    assert!(evidence.omitted_documents.is_empty());
    let serialized = serde_json::to_value(&evidence).unwrap();
    assert_eq!(
        serialized["stage"], "admitted_prompt",
        "admission is not delivery"
    );
}

#[test]
fn knowledge_removed_after_preparation_cannot_receive_supplied_evidence() {
    let (input, _) = fixture();
    let prepared = PreparedKnowledge::from_request(&input).unwrap();
    assert!(prepared
        .bind_prompt("shaped prompt without knowledge")
        .is_err());
}

#[test]
fn changed_snapshot_is_rejected_even_when_its_documents_are_self_consistent() {
    let (mut input, _) = fixture();
    input["snapshot_json"] = format!("{}\n", input["snapshot_json"].as_str().unwrap()).into();
    assert!(PreparedKnowledge::from_request(&input).is_err());
}

#[test]
fn rendered_context_must_match_the_independently_supplied_digest() {
    let (mut input, _) = fixture();
    input["context_digest"] = digest("different rendered context").into();
    assert!(PreparedKnowledge::from_request(&input).is_err());
}

#[test]
fn partial_knowledge_does_not_count_as_supplied() {
    let (input, context) = fixture();
    let prepared = PreparedKnowledge::from_request(&input).unwrap();
    assert!(prepared.bind_prompt(&context[..context.len() - 1]).is_err());
}

#[test]
fn final_prompt_size_limit_also_applies_without_a_typed_runtime_policy() {
    let (input, _) = fixture();
    let prepared = PreparedKnowledge::from_request(&input).unwrap();
    let prompt = prepared.append_to_prompt(&"x".repeat(64 * 1024));
    assert!(prepared.bind_prompt(&prompt).is_err());
}

#[test]
fn rust_context_matches_the_existing_node_preparation_cli() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let work = std::env::temp_dir().join(format!("hsm-knowledge-parity-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&work).unwrap();
    let snapshot = work.join("snapshot.json");
    let context = work.join("context.md");
    let cli = root.join("scripts/gestion-velora-knowledge.mjs");
    let captured = std::process::Command::new("node")
        .arg(&cli)
        .args(["freeze", "--out"])
        .arg(&snapshot)
        .output()
        .expect("node preparation CLI");
    assert!(
        captured.status.success(),
        "{}",
        String::from_utf8_lossy(&captured.stderr)
    );
    let receipt: serde_json::Value = serde_json::from_slice(&captured.stdout).unwrap();
    let rendered = std::process::Command::new("node")
        .arg(&cli)
        .arg("render")
        .arg("--snapshot")
        .arg(&snapshot)
        .arg("--digest")
        .arg(receipt["snapshot_digest"].as_str().unwrap())
        .arg("--out")
        .arg(&context)
        .output()
        .unwrap();
    assert!(
        rendered.status.success(),
        "{}",
        String::from_utf8_lossy(&rendered.stderr)
    );
    let rendered_receipt: serde_json::Value = serde_json::from_slice(&rendered.stdout).unwrap();
    let input = json!({"snapshot_json":std::fs::read_to_string(&snapshot).unwrap(),
        "snapshot_digest":receipt["snapshot_digest"],"context_digest":rendered_receipt["context_digest"]});
    let prepared = PreparedKnowledge::from_request(&input).unwrap();
    let actual_context = std::fs::read_to_string(&context).unwrap();
    assert_eq!(
        prepared.append_to_prompt(""),
        format!("\n\n{actual_context}")
    );
    let bound = prepared.bind_prompt(&actual_context).unwrap();
    assert_eq!(bound.documents, rendered_receipt["documents"]);
    std::fs::remove_file(snapshot).unwrap();
    std::fs::remove_file(context).unwrap();
    std::fs::remove_dir(work).unwrap();
}
