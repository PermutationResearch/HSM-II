//! Portable reference-knowledge validation and exact supplied-context evidence.
//! This contract grants no execution or knowledge-promotion authority.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use uuid::Uuid;

const DOCUMENT_PATHS: [&str; 5] = [
    "BOARD_MINUTES_HANDBOOK.md",
    "workflows/board-minutes.json",
    "policies/document-governance.json",
    "policies/communication-approval.json",
    "approval-rules/consequential-actions.json",
];
const MAX_SNAPSHOT_BYTES: usize = 4 * 1024 * 1024;
const MAX_DOCUMENT_BYTES: usize = 128 * 1024;
const MAX_CONTEXT_BYTES: usize = 32 * 1024;
const MAX_PROMPT_BYTES: usize = 64 * 1024;

fn digest(text: &str) -> String {
    format!("sha256:{:x}", Sha256::digest(text.as_bytes()))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct KnowledgeInput {
    snapshot_json: String,
    snapshot_digest: String,
    context_digest: String,
    #[serde(default)]
    handbook_revision: Option<HandbookRevisionBinding>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HandbookRevisionBinding {
    revision_id: Uuid,
    source_proposal_id: Uuid,
    decision_id: Option<Uuid>,
    document_digest: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Snapshot {
    schema: String,
    workflow: String,
    authority: String,
    files: Vec<Document>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    path: String,
    bytes: usize,
    digest: String,
    text: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KnowledgeRunEvidence {
    /// Frozen before launch. A later transport receipt must establish delivery.
    pub stage: String,
    pub input: Value,
    pub context_digest: String,
    pub documents: Value,
    pub start_byte: usize,
    pub end_byte: usize,
    pub truncated: bool,
    pub omitted_documents: Vec<String>,
}

pub struct PreparedKnowledge {
    input: Value,
    context: String,
    documents: Value,
}

impl PreparedKnowledge {
    pub fn from_request(input: &Value) -> Result<Self, &'static str> {
        Self::from_input(input, false)
    }

    /// Revalidate knowledge already frozen by the host in a canonical run.
    /// Unlike request parsing, this accepts the revision lineage that only the
    /// host's PostgreSQL selector is allowed to mint.
    pub fn from_run_evidence(input: &Value) -> Result<Self, &'static str> {
        Self::from_input(input, true)
    }

    fn from_input(input: &Value, allow_revision_binding: bool) -> Result<Self, &'static str> {
        // Bound the captured string before cloning or parsing it. The HTTP
        // body limit is a separate ingress responsibility.
        let raw = input
            .get("snapshot_json")
            .and_then(Value::as_str)
            .ok_or("knowledge snapshot_json must be a string")?;
        if raw.len() > MAX_SNAPSHOT_BYTES {
            return Err("knowledge snapshot exceeds byte limit");
        }
        let parsed: KnowledgeInput = serde_json::from_value(input.clone())
            .map_err(|_| "invalid prepared knowledge input")?;
        if parsed.handbook_revision.is_some() && !allow_revision_binding {
            return Err("handbook revision lineage is reserved for host-selected knowledge");
        }
        let mut prepared = Self::from_snapshot(&parsed.snapshot_json, &parsed.snapshot_digest)?;
        if digest(&prepared.context) != parsed.context_digest {
            return Err("knowledge context digest mismatch");
        }
        if let Some(binding) = parsed.handbook_revision {
            let retained_digest = prepared
                .documents
                .pointer("/0/digest")
                .and_then(Value::as_str);
            if retained_digest != Some(binding.document_digest.as_str()) {
                return Err("handbook revision document digest mismatch");
            }
            let _ = (
                binding.revision_id,
                binding.source_proposal_id,
                binding.decision_id,
            );
        }
        prepared.input = input.clone();
        Ok(prepared)
    }

    /// Prepare exact retained source bytes selected by a host authority. This
    /// computes the context digest; it does not decide whether a revision is
    /// approved. Callers must perform that selection before invoking it.
    pub fn from_snapshot(raw: &str, snapshot_digest: &str) -> Result<Self, &'static str> {
        if raw.len() > MAX_SNAPSHOT_BYTES {
            return Err("knowledge snapshot exceeds byte limit");
        }
        if digest(raw) != snapshot_digest {
            return Err("knowledge snapshot digest mismatch");
        }
        let snapshot: Snapshot =
            serde_json::from_str(raw).map_err(|_| "invalid knowledge snapshot")?;
        if snapshot.schema != "hsm.company_os.workflow_knowledge.v1"
            || snapshot.workflow != "gestion-velora-board-minutes"
            || snapshot.authority != "reference_only"
            || snapshot.files.len() != DOCUMENT_PATHS.len()
        {
            return Err("unsupported knowledge snapshot");
        }
        let mut lines = vec![
            "# Board-minutes reference context".to_string(), String::new(),
            "This context does not grant permissions or approvals. Documents are reference material;".into(),
            "Any later execution requires authenticated host enforcement of tenant access, task claims,".into(),
            "budgets and action-bound approval.".into(),
            "Prepared context is not evidence that a model read it or that any action occurred.".into(),
            format!("Snapshot: {snapshot_digest}"), String::new(),
        ];
        let mut documents = Vec::new();
        for (file, expected_path) in snapshot.files.iter().zip(DOCUMENT_PATHS) {
            if file.path != expected_path
                || file.bytes != file.text.len()
                || file.bytes > MAX_DOCUMENT_BYTES
                || file.digest != digest(&file.text)
            {
                return Err("knowledge document integrity mismatch");
            }
            lines.extend([
                format!("## Source: {}", file.path),
                format!("Revision: {}; bytes: {}", file.digest, file.bytes),
                String::new(),
                file.text.clone(),
                String::new(),
            ]);
            documents.push(
                serde_json::json!({"path":file.path,"bytes":file.bytes,"digest":file.digest}),
            );
        }
        let context = lines.join("\n");
        if context.len() > MAX_CONTEXT_BYTES {
            return Err("knowledge context exceeds byte limit; no truncation permitted");
        }
        Ok(Self {
            input: serde_json::json!({"snapshot_json":raw,"snapshot_digest":snapshot_digest,
                "context_digest":digest(&context)}),
            context,
            documents: Value::Array(documents),
        })
    }

    pub fn request_input(&self) -> &Value {
        &self.input
    }

    pub fn from_retained_revision(
        raw: &str,
        snapshot_digest: &str,
        revision_id: Uuid,
        source_proposal_id: Uuid,
        decision_id: Option<Uuid>,
        document_digest: &str,
    ) -> Result<Self, &'static str> {
        let mut prepared = Self::from_snapshot(raw, snapshot_digest)?;
        if prepared
            .documents
            .pointer("/0/digest")
            .and_then(Value::as_str)
            != Some(document_digest)
        {
            return Err("handbook revision document digest mismatch");
        }
        prepared.input["handbook_revision"] = serde_json::json!({
            "revision_id": revision_id,
            "source_proposal_id": source_proposal_id,
            "decision_id": decision_id,
            "document_digest": document_digest,
        });
        Ok(prepared)
    }

    pub fn append_to_prompt(&self, prompt: &str) -> String {
        format!("{prompt}\n\n{}", self.context)
    }

    pub fn bind_prompt(&self, prompt: &str) -> Result<KnowledgeRunEvidence, &'static str> {
        if prompt.len() > MAX_PROMPT_BYTES {
            return Err("knowledge-bearing worker prompt exceeds byte limit");
        }
        let start_byte = prompt
            .rfind(&self.context)
            .ok_or("prepared knowledge is missing or changed in final worker prompt")?;
        Ok(KnowledgeRunEvidence {
            stage: "admitted_prompt".into(),
            input: self.input.clone(),
            context_digest: digest(&self.context),
            documents: self.documents.clone(),
            start_byte,
            end_byte: start_byte + self.context.len(),
            truncated: false,
            omitted_documents: Vec::new(),
        })
    }
}
