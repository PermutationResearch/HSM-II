use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use sqlx::{types::Json as SqlxJson, Postgres, Transaction};
use uuid::Uuid;

const MAX_TEXT_BYTES: usize = 16 * 1024;
const MAX_ITEMS: usize = 128;
const MAX_FILES: usize = 512;
const MAX_PATH_BYTES: usize = 4096;

#[derive(Debug, PartialEq, Eq)]
pub enum PacketError {
    InvalidText { field: &'static str },
    TooManyItems { field: &'static str },
    InvalidPath { field: &'static str },
    EmptyChecks,
    UnsupportedSchema,
    Serialization(String),
}

impl std::fmt::Display for PacketError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidText { field } => {
                write!(formatter, "{field} is empty or exceeds its bound")
            }
            Self::TooManyItems { field } => write!(formatter, "{field} contains too many items"),
            Self::InvalidPath { field } => write!(formatter, "{field} contains an invalid path"),
            Self::EmptyChecks => formatter.write_str("packet must contain at least one check"),
            Self::UnsupportedSchema => formatter.write_str("packet schema is unsupported"),
            Self::Serialization(error) => write!(formatter, "packet serialization failed: {error}"),
        }
    }
}

impl std::error::Error for PacketError {}

fn valid_text(field: &'static str, value: &str) -> Result<(), PacketError> {
    if value.trim().is_empty()
        || value.len() > MAX_TEXT_BYTES
        || value.chars().any(char::is_control)
    {
        Err(PacketError::InvalidText { field })
    } else {
        Ok(())
    }
}

fn valid_items(field: &'static str, values: &[String]) -> Result<(), PacketError> {
    if values.len() > MAX_ITEMS {
        return Err(PacketError::TooManyItems { field });
    }
    values.iter().try_for_each(|value| valid_text(field, value))
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct FileContextReference {
    pub path: String,
    pub digest: String,
    pub source: String,
}

impl FileContextReference {
    fn validate(&self, field: &'static str) -> Result<(), PacketError> {
        if self.path.is_empty()
            || self.path.len() > MAX_PATH_BYTES
            || self.path.starts_with('/')
            || self.path.split('/').any(|part| part == "..")
            || self.path.chars().any(char::is_control)
        {
            return Err(PacketError::InvalidPath { field });
        }
        valid_text("file digest", &self.digest)?;
        valid_text("file source", &self.source)
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ContextPacket {
    pub schema: String,
    pub packet_id: Uuid,
    pub company_id: Uuid,
    pub task_id: Uuid,
    pub run_id: Option<Uuid>,
    pub session_id: Option<Uuid>,
    pub intent: String,
    pub context_refs: Vec<String>,
    pub constraints: Vec<String>,
    pub decisions: Vec<String>,
    pub confirmed_files: Vec<FileContextReference>,
    pub suggested_files: Vec<FileContextReference>,
    pub next_prompt: String,
    pub validators: Vec<String>,
    pub open_questions: Vec<String>,
    pub source_checkpoint: Option<String>,
}

impl ContextPacket {
    pub fn validate(&self) -> Result<(), PacketError> {
        if self.schema != "hsm.company_os.context_packet.v1" {
            return Err(PacketError::UnsupportedSchema);
        }
        valid_text("intent", &self.intent)?;
        valid_items("context_refs", &self.context_refs)?;
        valid_items("constraints", &self.constraints)?;
        valid_items("decisions", &self.decisions)?;
        valid_items("validators", &self.validators)?;
        valid_items("open_questions", &self.open_questions)?;
        valid_text("next_prompt", &self.next_prompt)?;
        if self.confirmed_files.len() + self.suggested_files.len() > MAX_FILES {
            return Err(PacketError::TooManyItems { field: "files" });
        }
        self.confirmed_files
            .iter()
            .try_for_each(|file| file.validate("confirmed_files"))?;
        self.suggested_files
            .iter()
            .try_for_each(|file| file.validate("suggested_files"))?;
        if let Some(checkpoint) = &self.source_checkpoint {
            valid_text("source_checkpoint", checkpoint)?;
        }
        Ok(())
    }

    pub fn digest(&self) -> Result<String, PacketError> {
        self.validate()?;
        let bytes = serde_json::to_vec(self)
            .map_err(|error| PacketError::Serialization(error.to_string()))?;
        Ok(format!("sha256:{:x}", Sha256::digest(bytes)))
    }

    /// Human-readable handoff projection. Text values are length/control
    /// checked but rendered verbatim; callers must avoid embedding raw
    /// credentials. `next_prompt` is advisory instruction text and does not
    /// grant runtime authority.
    pub fn render_markdown(&self) -> Result<String, PacketError> {
        let digest = self.digest()?;
        Ok(format!(
            "# Context packet {}\n\n- Task: `{}`\n- Digest: `{}`\n\n## Intent\n{}\n\n## Constraints\n{}\n\n## Decisions\n{}\n\n## Confirmed files\n{}\n\n## Suggested files\n{}\n\n## Next prompt\n{}\n\n## Validators\n{}\n\n## Open questions\n{}\n",
            self.packet_id,
            self.task_id,
            digest,
            self.intent,
            bullet_list(&self.constraints),
            bullet_list(&self.decisions),
            file_list(&self.confirmed_files),
            file_list(&self.suggested_files),
            self.next_prompt,
            bullet_list(&self.validators),
            bullet_list(&self.open_questions),
        ))
    }

    pub async fn persist_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        actor: &str,
        governance: Value,
    ) -> Result<Uuid, PacketPersistenceError> {
        let payload = self.event_payload(governance)?;
        sqlx::query_scalar(
            r#"INSERT INTO governance_events
                 (company_id, actor, action, subject_type, subject_id, payload, origin)
               VALUES ($1, $2, 'context_packet.created', 'task', $3, $4, 'system')
               RETURNING id"#,
        )
        .bind(self.company_id)
        .bind(actor)
        .bind(self.task_id.to_string())
        .bind(SqlxJson(payload))
        .fetch_one(&mut **tx)
        .await
        .map_err(PacketPersistenceError::Database)
    }

    pub fn event_payload(&self, governance: Value) -> Result<Value, PacketError> {
        Ok(serde_json::json!({
            "schema": self.schema,
            "packet": self,
            "packet_digest": self.digest()?,
            "governance": governance,
        }))
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum EvidenceStatus {
    Proven,
    Unverified,
    Blocked,
    Failed,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct VerificationCheck {
    pub name: String,
    pub validator_receipt: Option<String>,
    pub status: EvidenceStatus,
    pub detail: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct EvidencePacket {
    pub schema: String,
    pub packet_id: Uuid,
    pub company_id: Uuid,
    pub task_id: Uuid,
    pub run_id: Option<Uuid>,
    pub source_revision: String,
    pub environment_fingerprint: String,
    pub status: EvidenceStatus,
    pub checks: Vec<VerificationCheck>,
    pub unresolved_questions: Vec<String>,
}

impl EvidencePacket {
    pub fn validate(&self) -> Result<(), PacketError> {
        if self.schema != "hsm.company_os.evidence_packet.v1" {
            return Err(PacketError::UnsupportedSchema);
        }
        valid_text("source_revision", &self.source_revision)?;
        valid_text("environment_fingerprint", &self.environment_fingerprint)?;
        if self.checks.is_empty() {
            return Err(PacketError::EmptyChecks);
        }
        if self.checks.len() > MAX_ITEMS {
            return Err(PacketError::TooManyItems { field: "checks" });
        }
        for check in &self.checks {
            valid_text("check name", &check.name)?;
            valid_text("check detail", &check.detail)?;
            if let Some(receipt) = &check.validator_receipt {
                valid_text("validator_receipt", receipt)?;
            }
        }
        valid_items("unresolved_questions", &self.unresolved_questions)
    }

    pub fn digest(&self) -> Result<String, PacketError> {
        self.validate()?;
        let bytes = serde_json::to_vec(self)
            .map_err(|error| PacketError::Serialization(error.to_string()))?;
        Ok(format!("sha256:{:x}", Sha256::digest(bytes)))
    }

    pub async fn persist_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        actor: &str,
        governance: Value,
    ) -> Result<Uuid, PacketPersistenceError> {
        let payload = self.event_payload(governance)?;
        sqlx::query_scalar(
            r#"INSERT INTO governance_events
                 (company_id, actor, action, subject_type, subject_id, payload, origin)
               VALUES ($1, $2, 'evidence_packet.recorded', 'task', $3, $4, 'system')
               RETURNING id"#,
        )
        .bind(self.company_id)
        .bind(actor)
        .bind(self.task_id.to_string())
        .bind(SqlxJson(payload))
        .fetch_one(&mut **tx)
        .await
        .map_err(PacketPersistenceError::Database)
    }

    pub fn event_payload(&self, governance: Value) -> Result<Value, PacketError> {
        Ok(serde_json::json!({
            "schema": self.schema,
            "packet": self,
            "packet_digest": self.digest()?,
            "governance": governance,
        }))
    }
}

#[derive(Debug)]
pub enum PacketPersistenceError {
    Invalid(PacketError),
    Database(sqlx::Error),
}

impl std::fmt::Display for PacketPersistenceError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Invalid(error) => error.fmt(formatter),
            Self::Database(error) => write!(formatter, "packet persistence failed: {error}"),
        }
    }
}

impl std::error::Error for PacketPersistenceError {}

impl From<PacketError> for PacketPersistenceError {
    fn from(error: PacketError) -> Self {
        Self::Invalid(error)
    }
}

fn bullet_list(values: &[String]) -> String {
    if values.is_empty() {
        "- None".into()
    } else {
        values
            .iter()
            .map(|value| format!("- {value}"))
            .collect::<Vec<_>>()
            .join("\n")
    }
}

fn file_list(values: &[FileContextReference]) -> String {
    if values.is_empty() {
        "- None".into()
    } else {
        values
            .iter()
            .map(|file| format!("- `{}` ({})", file.path, file.digest))
            .collect::<Vec<_>>()
            .join("\n")
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ContextPacket, EvidencePacket, EvidenceStatus, FileContextReference, VerificationCheck,
    };
    use uuid::Uuid;

    fn packet() -> ContextPacket {
        ContextPacket {
            schema: "hsm.company_os.context_packet.v1".into(),
            packet_id: Uuid::new_v4(),
            company_id: Uuid::new_v4(),
            task_id: Uuid::new_v4(),
            run_id: None,
            session_id: None,
            intent: "Implement the selected adoption slice".into(),
            context_refs: vec!["task-llm-context".into()],
            constraints: vec!["Do not create a second ledger".into()],
            decisions: vec!["Use existing governance events".into()],
            confirmed_files: vec![FileContextReference {
                path: "src/company_os/adoption_packets.rs".into(),
                digest: "sha256:file".into(),
                source: "operator".into(),
            }],
            suggested_files: Vec::new(),
            next_prompt: "Continue from the packet after revalidating authority".into(),
            validators: vec!["cargo test --lib adoption_packets".into()],
            open_questions: vec!["Which pilot should be enabled first?".into()],
            source_checkpoint: Some("sha256:checkpoint".into()),
        }
    }

    #[test]
    fn context_packet_validates_and_has_stable_digest() {
        let packet = packet();
        packet.validate().expect("packet is valid");
        let digest = packet.digest().expect("packet digests");
        assert!(digest.starts_with("sha256:"));
        assert_eq!(digest, packet.digest().expect("digest is deterministic"));
    }

    #[test]
    fn context_packet_rejects_unbounded_prompt() {
        let mut packet = packet();
        packet.next_prompt = "x".repeat(16 * 1024 + 1);

        let error = packet
            .validate()
            .expect_err("oversized prompt must fail closed");

        assert!(error.to_string().contains("next_prompt"));
    }

    #[test]
    fn context_packet_markdown_includes_confirmed_and_suggested_files() {
        let mut packet = packet();
        packet.suggested_files.push(FileContextReference {
            path: "docs/company-os/world-model-and-intelligence.md".into(),
            digest: "sha256:suggested".into(),
            source: "index".into(),
        });

        let markdown = packet.render_markdown().expect("packet renders");

        assert!(markdown.contains("## Confirmed files"));
        assert!(markdown.contains("adoption_packets.rs"));
        assert!(markdown.contains("## Suggested files"));
        assert!(markdown.contains("world-model-and-intelligence.md"));
    }

    #[test]
    fn evidence_packet_requires_a_check_and_preserves_failure_status() {
        let packet = EvidencePacket {
            schema: "hsm.company_os.evidence_packet.v1".into(),
            packet_id: Uuid::new_v4(),
            company_id: Uuid::new_v4(),
            task_id: Uuid::new_v4(),
            run_id: None,
            source_revision: "0123456789abcdef".into(),
            environment_fingerprint: "sha256:environment".into(),
            status: EvidenceStatus::Failed,
            checks: vec![VerificationCheck {
                name: "focused-test".into(),
                validator_receipt: Some("sha256:receipt".into()),
                status: EvidenceStatus::Failed,
                detail: "assertion failed".into(),
            }],
            unresolved_questions: vec!["Fix the failing assertion".into()],
        };

        packet
            .validate()
            .expect("failed evidence is still valid evidence");
        let json = serde_json::to_value(&packet).expect("packet serializes");
        assert_eq!(json["status"], "failed");
        assert_eq!(json["checks"][0]["status"], "failed");
    }

    #[test]
    fn evidence_packet_rejects_empty_checks() {
        let packet = EvidencePacket {
            schema: "hsm.company_os.evidence_packet.v1".into(),
            packet_id: Uuid::new_v4(),
            company_id: Uuid::new_v4(),
            task_id: Uuid::new_v4(),
            run_id: None,
            source_revision: "0123456789abcdef".into(),
            environment_fingerprint: "sha256:environment".into(),
            status: EvidenceStatus::Proven,
            checks: Vec::new(),
            unresolved_questions: Vec::new(),
        };

        let error = packet.validate().expect_err("evidence needs a check");

        assert!(error.to_string().contains("check"));
    }

    #[test]
    fn context_packet_event_payload_contains_only_packet_and_governance_fields() {
        let packet = packet();
        let digest = packet.digest().expect("packet digest");
        let governance = serde_json::json!({"actor_scope":"company_os:tasks"});

        let payload = packet
            .event_payload(governance.clone())
            .expect("payload builds");

        assert_eq!(
            payload,
            serde_json::json!({
                "schema": "hsm.company_os.context_packet.v1",
                "packet": packet,
                "packet_digest": digest,
                "governance": governance,
            })
        );
    }
}
