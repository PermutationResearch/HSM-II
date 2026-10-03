use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fmt;

use super::host_model_binding::HostModelBinding;

const FILE_SET_DOMAIN: &[u8] = b"company-os/instruction-file-set/v1\0";
const RECEIPT_BINDING_DOMAIN: &[u8] = b"company-os/effective-prompt-receipt/v1\0";
const AGENT_CHAT_INPUT_DOMAIN: &[u8] = b"company-os/agent-chat-input/v1\0";

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InstructionFile {
    path: String,
    content: Vec<u8>,
}

impl InstructionFile {
    pub fn new(path: impl Into<String>, content: impl AsRef<[u8]>) -> Self {
        Self {
            path: path.into(),
            content: content.as_ref().to_vec(),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PromptReceiptError {
    InvalidInstructionPath(String),
    DuplicateInstructionPath(String),
    InvalidSurface,
    ReceiptMismatch,
}

impl fmt::Display for PromptReceiptError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidInstructionPath(path) => {
                write!(formatter, "invalid instruction path: {path}")
            }
            Self::DuplicateInstructionPath(path) => {
                write!(formatter, "duplicate normalized instruction path: {path}")
            }
            Self::InvalidSurface => formatter.write_str("prompt receipt surface must be non-empty"),
            Self::ReceiptMismatch => formatter.write_str("effective prompt receipt mismatch"),
        }
    }
}

impl std::error::Error for PromptReceiptError {}

fn normalize_instruction_path(path: &str) -> Result<String, PromptReceiptError> {
    let portable = path.replace('\\', "/");
    if portable.starts_with('/')
        || portable
            .as_bytes()
            .get(1)
            .is_some_and(|separator| *separator == b':')
    {
        return Err(PromptReceiptError::InvalidInstructionPath(path.into()));
    }
    let mut parts = Vec::new();
    for part in portable.split('/') {
        match part {
            "" | "." => {}
            ".." => return Err(PromptReceiptError::InvalidInstructionPath(path.into())),
            value => parts.push(value),
        }
    }
    if parts.is_empty() {
        return Err(PromptReceiptError::InvalidInstructionPath(path.into()));
    }
    Ok(parts.join("/"))
}

fn write_field(hasher: &mut Sha256, bytes: &[u8]) {
    hasher.update((bytes.len() as u64).to_be_bytes());
    hasher.update(bytes);
}

fn append_field(output: &mut Vec<u8>, bytes: &[u8]) {
    output.extend_from_slice(&(bytes.len() as u64).to_be_bytes());
    output.extend_from_slice(bytes);
}

fn sha256_prefixed(bytes: &[u8]) -> String {
    format!("sha256:{:x}", Sha256::digest(bytes))
}

pub fn digest_instruction_files(files: &[InstructionFile]) -> Result<String, PromptReceiptError> {
    let mut canonical = BTreeMap::new();
    for file in files {
        let path = normalize_instruction_path(&file.path)?;
        if canonical
            .insert(path.clone(), file.content.as_slice())
            .is_some()
        {
            return Err(PromptReceiptError::DuplicateInstructionPath(path));
        }
    }

    let mut hasher = Sha256::new();
    hasher.update(FILE_SET_DOMAIN);
    hasher.update((canonical.len() as u64).to_be_bytes());
    for (path, content) in canonical {
        write_field(&mut hasher, path.as_bytes());
        write_field(&mut hasher, content);
    }
    Ok(format!("sha256:{:x}", hasher.finalize()))
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct EffectivePromptReceipt {
    pub schema: String,
    pub surface: String,
    pub digest_algorithm: String,
    pub effective_input_encoding: String,
    pub instruction_component_encoding: String,
    pub effective_prompt_digest: String,
    pub instruction_components_digest: String,
    pub binding_digest: String,
    pub file_component_count: usize,
}

impl EffectivePromptReceipt {
    pub const SCHEMA: &'static str = "company_os.effective_prompt_receipt.v1";

    pub fn new(
        surface: &str,
        prompt: &[u8],
        files: &[InstructionFile],
    ) -> Result<Self, PromptReceiptError> {
        Self::new_with_encoding(surface, prompt, "exact-bytes/v1", files)
    }

    fn new_with_encoding(
        surface: &str,
        prompt: &[u8],
        effective_input_encoding: &str,
        files: &[InstructionFile],
    ) -> Result<Self, PromptReceiptError> {
        let surface = surface.trim();
        if surface.is_empty() {
            return Err(PromptReceiptError::InvalidSurface);
        }
        let effective_prompt_digest = sha256_prefixed(prompt);
        let instruction_components_digest = digest_instruction_files(files)?;
        let mut binding = Sha256::new();
        binding.update(RECEIPT_BINDING_DOMAIN);
        write_field(&mut binding, surface.as_bytes());
        write_field(&mut binding, effective_prompt_digest.as_bytes());
        write_field(&mut binding, instruction_components_digest.as_bytes());
        binding.update((files.len() as u64).to_be_bytes());
        Ok(Self {
            schema: Self::SCHEMA.into(),
            surface: surface.into(),
            digest_algorithm: "sha256".into(),
            effective_input_encoding: effective_input_encoding.into(),
            instruction_component_encoding: "normalized-path-length-delimited/v1".into(),
            effective_prompt_digest,
            instruction_components_digest,
            binding_digest: format!("sha256:{:x}", binding.finalize()),
            file_component_count: files.len(),
        })
    }

    pub fn validate(
        &self,
        surface: &str,
        prompt: &[u8],
        files: &[InstructionFile],
    ) -> Result<(), PromptReceiptError> {
        let expected = Self::new(surface, prompt, files)?;
        if *self == expected {
            Ok(())
        } else {
            Err(PromptReceiptError::ReceiptMismatch)
        }
    }

    /// Validate the persisted receipt against the exact effective prompt bytes
    /// when the original instruction files are intentionally not duplicated in
    /// the execution envelope. The stored component digest and count remain
    /// covered by the binding digest; the stronger [`Self::validate`] variant
    /// remains available to callers that still own the source files.
    pub fn validate_bound_prompt(
        &self,
        surface: &str,
        prompt: &[u8],
    ) -> Result<(), PromptReceiptError> {
        let surface = surface.trim();
        if surface.is_empty() {
            return Err(PromptReceiptError::InvalidSurface);
        }
        let effective_prompt_digest = sha256_prefixed(prompt);
        let mut binding = Sha256::new();
        binding.update(RECEIPT_BINDING_DOMAIN);
        write_field(&mut binding, surface.as_bytes());
        write_field(&mut binding, effective_prompt_digest.as_bytes());
        write_field(&mut binding, self.instruction_components_digest.as_bytes());
        binding.update((self.file_component_count as u64).to_be_bytes());
        let expected_binding_digest = format!("sha256:{:x}", binding.finalize());
        let valid = self.schema == Self::SCHEMA
            && self.surface == surface
            && self.digest_algorithm == "sha256"
            && self.effective_input_encoding == "exact-bytes/v1"
            && self.instruction_component_encoding == "normalized-path-length-delimited/v1"
            && self.effective_prompt_digest == effective_prompt_digest
            && self.instruction_components_digest.starts_with("sha256:")
            && self.instruction_components_digest.len() == 71
            && self.binding_digest == expected_binding_digest;
        if valid {
            Ok(())
        } else {
            Err(PromptReceiptError::ReceiptMismatch)
        }
    }
}

pub fn agent_chat_receipt(
    message: &str,
    ordered_history: &[(String, String)],
) -> Result<EffectivePromptReceipt, PromptReceiptError> {
    let mut encoded = Vec::new();
    encoded.extend_from_slice(AGENT_CHAT_INPUT_DOMAIN);
    encoded.extend_from_slice(&(ordered_history.len() as u64).to_be_bytes());
    for (role, content) in ordered_history {
        append_field(&mut encoded, role.as_bytes());
        append_field(&mut encoded, content.as_bytes());
    }
    append_field(&mut encoded, message.as_bytes());
    EffectivePromptReceipt::new_with_encoding(
        "agent_chat",
        &encoded,
        "agent-chat-message-history-length-delimited/v1",
        &[],
    )
}

pub(crate) async fn start_agent_chat_run(
    pool: &sqlx::PgPool,
    company_id: uuid::Uuid,
    run_id: uuid::Uuid,
    thread_id: uuid::Uuid,
    actor: &str,
    message: &str,
    ordered_history: &[(String, String)],
    host_model_binding: &HostModelBinding,
    turn_context: Option<&super::http_ops::VerifiedTurnContext>,
) -> Result<EffectivePromptReceipt, sqlx::Error> {
    host_model_binding.validate_for_event().map_err(|error| {
        sqlx::Error::Protocol(format!("host model binding is invalid: {error}"))
    })?;
    let receipt = agent_chat_receipt(message, ordered_history)
        .map_err(|error| sqlx::Error::Protocol(error.to_string()))?;
    let receipt_json =
        serde_json::to_value(&receipt).map_err(|error| sqlx::Error::Protocol(error.to_string()))?;
    let binding_json = serde_json::to_value(host_model_binding)
        .map_err(|error| sqlx::Error::Protocol(error.to_string()))?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id).await?;
    super::agent_chat_queue::validate_turn_claim_tx(&mut tx, company_id, thread_id, run_id).await?;
    let inserted: uuid::Uuid = sqlx::query_scalar(
        r#"INSERT INTO agent_runs(id,company_id,external_system,status,meta)
           VALUES(
               $1,$2,'operator-chat','running',
               jsonb_build_object(
                   'execution_mode','unattended',
                   'task_lifecycle_authority','none',
                   'result_classification','observational_nonterminal',
                   'thread_id',$3::text,
                   'actor',$4::text,
                   'effective_prompt_receipt',$5::jsonb,
                   'runtime_composition_schema',$6::text,
                   'runtime_composition_digest',$7::text,
                   'host_model_binding',$8::jsonb,
                   'provider',$9::text,
                   'model',$10::text,
                   'requested_model',$11::text,
                   'effective_model',$12::text,
                   'model_source',$13::text,
                   'fallback_reason',$14::text
               )
           )
           RETURNING id"#,
    )
    .bind(run_id)
    .bind(company_id)
    .bind(thread_id)
    .bind(actor)
    .bind(receipt_json)
    .bind(super::runtime_composition::SCHEMA)
    .bind(super::runtime_composition::current().digest)
    .bind(binding_json)
    .bind(&host_model_binding.provider)
    .bind(&host_model_binding.effective_model)
    .bind(host_model_binding.requested_model.as_deref())
    .bind(&host_model_binding.effective_model)
    .bind(&host_model_binding.source)
    .bind(host_model_binding.fallback_reason.as_deref())
    .fetch_one(&mut *tx)
    .await?;
    if inserted != run_id {
        return Err(sqlx::Error::RowNotFound);
    }
    super::effective_guardrails::resolve_and_seal_existing_run_tx(
        &mut tx,
        company_id,
        run_id,
        None,
        Some(&host_model_binding.provider),
    )
    .await?;
    if let Some(context) = turn_context {
        super::agent_chat_continuation::seal_tx(
            &mut tx,
            company_id,
            run_id,
            thread_id,
            actor,
            context,
            host_model_binding,
        )
        .await?;
    }
    tx.commit().await?;
    Ok(receipt)
}

pub(crate) async fn settle_agent_chat_run(
    pool: &sqlx::PgPool,
    company_id: uuid::Uuid,
    run_id: uuid::Uuid,
    status: &str,
) -> Result<(), sqlx::Error> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id).await?;
    settle_agent_chat_run_tx(&mut tx, company_id, run_id, status).await?;
    tx.commit().await?;
    Ok(())
}

pub(crate) async fn settle_agent_chat_run_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: uuid::Uuid,
    run_id: uuid::Uuid,
    status: &str,
) -> Result<(), sqlx::Error> {
    if !matches!(status, "success" | "error" | "cancelled") {
        return Err(sqlx::Error::Protocol(
            "invalid terminal Agent Chat run status".into(),
        ));
    }
    let settled: Option<uuid::Uuid> = sqlx::query_scalar(
        r#"UPDATE agent_runs
           SET status=$3,finished_at=now()
           WHERE id=$1 AND company_id=$2
             AND external_system='operator-chat' AND status='running'
           RETURNING id"#,
    )
    .bind(run_id)
    .bind(company_id)
    .bind(status)
    .fetch_optional(&mut **tx)
    .await?;
    if settled != Some(run_id) {
        return Err(sqlx::Error::RowNotFound);
    }
    super::work_wake::wake_in_tx(tx, super::work_wake::AGENT_CHAT).await?;
    Ok(())
}

/// `agent_runs.external_system` for a Company Runtime (`runtime/v1`)
/// chat completion. Console chat and every other OpenAI-compatible runtime
/// caller anchor their gateway admission, spend attribution, and sealed
/// guardrail contract to this row exactly like `/agent-chat` does.
pub(crate) const RUNTIME_CHAT_EXTERNAL_SYSTEM: &str = "runtime-chat";

/// Open the governed run a Company Runtime chat completion executes under
/// and seal its guardrail contract in the same transaction. The run carries no
/// task: it is an observational, non-terminal operator interaction, and the
/// gateway refuses to admit it without the sealed contract this creates.
pub(crate) async fn start_runtime_chat_run(
    pool: &sqlx::PgPool,
    company_id: uuid::Uuid,
    run_id: uuid::Uuid,
    thread_id: Option<uuid::Uuid>,
    host_model_binding: &HostModelBinding,
    effective_prompt_receipt: Option<&EffectivePromptReceipt>,
) -> Result<(), sqlx::Error> {
    host_model_binding.validate_for_event().map_err(|error| {
        sqlx::Error::Protocol(format!("host model binding is invalid: {error}"))
    })?;
    let binding_json = serde_json::to_value(host_model_binding)
        .map_err(|error| sqlx::Error::Protocol(error.to_string()))?;
    let receipt_json = effective_prompt_receipt
        .map(serde_json::to_value)
        .transpose()
        .map_err(|error| sqlx::Error::Protocol(error.to_string()))?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id).await?;
    let inserted: uuid::Uuid = sqlx::query_scalar(
        r#"INSERT INTO agent_runs(id,company_id,external_system,status,meta)
           VALUES(
               $1,$2,$3,'running',
               jsonb_strip_nulls(jsonb_build_object(
                   'execution_mode','unattended',
                   'task_lifecycle_authority','none',
                   'result_classification','observational_nonterminal',
                   'surface','company_runtime_chat',
                   'thread_id',$4::text,
                   'effective_prompt_receipt',$5::jsonb,
                   'runtime_composition_schema',$6::text,
                   'runtime_composition_digest',$7::text,
                   'host_model_binding',$8::jsonb,
                   'provider',$9::text,
                   'model',$10::text,
                   'requested_model',$11::text,
                   'effective_model',$10::text,
                   'model_source',$12::text,
                   'fallback_reason',$13::text
               ))
           )
           RETURNING id"#,
    )
    .bind(run_id)
    .bind(company_id)
    .bind(RUNTIME_CHAT_EXTERNAL_SYSTEM)
    .bind(thread_id.map(|id| id.to_string()))
    .bind(receipt_json)
    .bind(super::runtime_composition::SCHEMA)
    .bind(super::runtime_composition::current().digest)
    .bind(binding_json)
    .bind(&host_model_binding.provider)
    .bind(&host_model_binding.effective_model)
    .bind(host_model_binding.requested_model.as_deref())
    .bind(&host_model_binding.source)
    .bind(host_model_binding.fallback_reason.as_deref())
    .fetch_one(&mut *tx)
    .await?;
    if inserted != run_id {
        return Err(sqlx::Error::RowNotFound);
    }
    super::effective_guardrails::resolve_and_seal_existing_run_tx(
        &mut tx,
        company_id,
        run_id,
        None,
        Some(&host_model_binding.provider),
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

/// Settle a Company Runtime chat run. Idempotent: a run that is no longer
/// `running` is left untouched and reported as `Ok(false)`, so the HTTP
/// handler and the executor can both attempt settlement without racing.
pub(crate) async fn settle_runtime_chat_run(
    pool: &sqlx::PgPool,
    company_id: uuid::Uuid,
    run_id: uuid::Uuid,
    status: &str,
) -> Result<bool, sqlx::Error> {
    if !matches!(status, "success" | "error" | "cancelled") {
        return Err(sqlx::Error::Protocol(
            "invalid terminal Company Runtime chat run status".into(),
        ));
    }
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id).await?;
    let settled: Option<uuid::Uuid> = sqlx::query_scalar(
        r#"UPDATE agent_runs
           SET status=$3,finished_at=now()
           WHERE id=$1 AND company_id=$2
             AND external_system=$4 AND status='running'
           RETURNING id"#,
    )
    .bind(run_id)
    .bind(company_id)
    .bind(status)
    .bind(RUNTIME_CHAT_EXTERNAL_SYSTEM)
    .fetch_optional(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(settled == Some(run_id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::Digest;

    fn test_host_model_binding() -> HostModelBinding {
        HostModelBinding::company_adopted_fallback("ollama/qwen2.5:1.5b")
            .expect("static test fallback binding")
    }

    fn file(path: &str, content: &[u8]) -> InstructionFile {
        InstructionFile::new(path, content)
    }

    #[test]
    fn length_delimited_file_digest_distinguishes_ambiguous_boundaries() {
        let left = digest_instruction_files(&[file("ab", b"c")]).unwrap();
        let right = digest_instruction_files(&[file("a", b"bc")]).unwrap();
        assert_ne!(left, right);
    }

    #[test]
    fn file_digest_normalizes_relative_paths_before_hashing() {
        let normalized =
            digest_instruction_files(&[file("agents/cto/AGENTS.md", b"rules")]).unwrap();
        let equivalent =
            digest_instruction_files(&[file("./agents//cto\\AGENTS.md", b"rules")]).unwrap();
        assert_eq!(normalized, equivalent);
    }

    #[test]
    fn file_digest_is_canonical_across_input_order() {
        let forward = digest_instruction_files(&[
            file("AGENTS.md", b"root"),
            file("agents/cto/AGENTS.md", b"cto"),
        ])
        .unwrap();
        let reverse = digest_instruction_files(&[
            file("agents/cto/AGENTS.md", b"cto"),
            file("AGENTS.md", b"root"),
        ])
        .unwrap();
        assert_eq!(forward, reverse);
    }

    #[test]
    fn file_digest_changes_for_path_or_content_edits() {
        let baseline = digest_instruction_files(&[file("AGENTS.md", b"alpha")]).unwrap();
        let path_edit = digest_instruction_files(&[file("agents/AGENTS.md", b"alpha")]).unwrap();
        let content_edit = digest_instruction_files(&[file("AGENTS.md", b"beta")]).unwrap();
        assert_ne!(baseline, path_edit);
        assert_ne!(baseline, content_edit);
    }

    #[test]
    fn empty_file_set_has_a_stable_domain_separated_digest() {
        let first = digest_instruction_files(&[]).unwrap();
        let second = digest_instruction_files(&[]).unwrap();
        assert_eq!(first, second);
        assert!(first.starts_with("sha256:"));
        assert_ne!(first, format!("sha256:{:x}", sha2::Sha256::digest(b"")));
    }

    #[test]
    fn duplicate_normalized_paths_are_refused() {
        let error = digest_instruction_files(&[
            file("agents/cto/AGENTS.md", b"first"),
            file("./agents//cto/AGENTS.md", b"second"),
        ])
        .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("duplicate normalized instruction path")
        );
    }

    #[test]
    fn unsafe_or_empty_paths_are_refused() {
        for path in ["", "/AGENTS.md", "../AGENTS.md", "agents/../../AGENTS.md"] {
            assert!(
                digest_instruction_files(&[file(path, b"rules")]).is_err(),
                "{path}"
            );
        }
    }

    #[test]
    fn receipt_binds_exact_prompt_bytes_and_file_components() {
        let files = [file("AGENTS.md", b"rules")];
        let receipt = EffectivePromptReceipt::new("agent_chat", b"exact prompt", &files).unwrap();
        receipt
            .validate("agent_chat", b"exact prompt", &files)
            .unwrap();
        assert_eq!(receipt.schema, EffectivePromptReceipt::SCHEMA);
        assert_eq!(receipt.digest_algorithm, "sha256");
        assert_eq!(receipt.file_component_count, 1);
        assert!(receipt.effective_prompt_digest.starts_with("sha256:"));
        assert!(receipt.instruction_components_digest.starts_with("sha256:"));
        assert!(receipt.binding_digest.starts_with("sha256:"));
    }

    #[test]
    fn receipt_validation_fails_closed_on_prompt_or_component_mismatch() {
        let files = [file("AGENTS.md", b"rules")];
        let receipt = EffectivePromptReceipt::new("agent_chat", b"exact prompt", &files).unwrap();
        assert!(
            receipt
                .validate("agent_chat", b"changed prompt", &files)
                .is_err()
        );
        assert!(
            receipt
                .validate(
                    "agent_chat",
                    b"exact prompt",
                    &[file("AGENTS.md", b"changed rules")],
                )
                .is_err()
        );
        assert!(
            receipt
                .validate("native_worker", b"exact prompt", &files)
                .is_err()
        );
    }

    #[test]
    fn bound_prompt_validation_rechecks_exact_bytes_without_reconstructing_components() {
        let receipt = EffectivePromptReceipt::new(
            "native_worker",
            b"CORE\n\nCOMPANY",
            &[
                file("prompt/constitution/core-v1.md", b"CORE"),
                file("prompt/company/company-v2.md", b"COMPANY"),
            ],
        )
        .unwrap();

        receipt
            .validate_bound_prompt("native_worker", b"CORE\n\nCOMPANY")
            .expect("persisted component binding remains self-authenticating");
        assert!(
            receipt
                .validate_bound_prompt("native_worker", b"CORE\n\nCHANGED")
                .is_err()
        );
        assert!(
            receipt
                .validate_bound_prompt("agent_chat", b"CORE\n\nCOMPANY")
                .is_err()
        );
    }

    #[test]
    fn agent_chat_receipt_binds_message_and_exact_ordered_history() {
        let history = vec![
            ("user".to_string(), "first".to_string()),
            ("assistant".to_string(), "second".to_string()),
        ];
        let receipt = agent_chat_receipt("final message", &history).unwrap();
        assert_eq!(receipt.surface, "agent_chat");
        assert_eq!(
            receipt.effective_input_encoding,
            "agent-chat-message-history-length-delimited/v1"
        );
        assert_eq!(receipt.file_component_count, 0);
        assert_ne!(
            receipt,
            agent_chat_receipt("changed message", &history).unwrap()
        );
        let mut reversed = history.clone();
        reversed.reverse();
        assert_ne!(
            receipt,
            agent_chat_receipt("final message", &reversed).unwrap()
        );
    }

    #[test]
    fn agent_chat_receipt_distinguishes_role_content_boundaries() {
        let left = agent_chat_receipt("message", &[("ab".to_string(), "c".to_string())]).unwrap();
        let right = agent_chat_receipt("message", &[("a".to_string(), "bc".to_string())]).unwrap();
        assert_ne!(left.effective_prompt_digest, right.effective_prompt_digest);
    }

    #[test]
    fn agent_chat_receipt_supports_an_empty_history_without_ambiguity() {
        let receipt = agent_chat_receipt("message", &[]).unwrap();
        assert_eq!(receipt.file_component_count, 0);
        assert!(receipt.effective_prompt_digest.starts_with("sha256:"));
        assert!(receipt.binding_digest.starts_with("sha256:"));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn should_join_every_agentchat_terminal_event_to_one_durable_run(
        sqlx_pool: sqlx::PgPool,
    ) {
        let company_id: uuid::Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES($1,'Prompt Receipt Co') RETURNING id",
        )
        .bind(format!("prompt-receipt-{}", uuid::Uuid::new_v4()))
        .fetch_one(&sqlx_pool)
        .await
        .unwrap();
        let run_id = uuid::Uuid::new_v4();
        let thread_id = uuid::Uuid::new_v4();
        sqlx::query("INSERT INTO chat_threads(id,company_id,actor) VALUES($1,$2,'operator')")
            .bind(thread_id)
            .bind(company_id)
            .execute(&sqlx_pool)
            .await
            .unwrap();
        super::super::agent_chat_queue::enqueue_and_claim(
            &sqlx_pool,
            company_id,
            thread_id,
            run_id,
            "operator",
            "current secret",
            "receipt-input",
        )
        .await
        .unwrap();
        let history = vec![("user".to_string(), "prior secret".to_string())];
        let expected = agent_chat_receipt("current secret", &history).unwrap();

        let started = start_agent_chat_run(
            &sqlx_pool,
            company_id,
            run_id,
            thread_id,
            "operator",
            "current secret",
            &history,
            &test_host_model_binding(),
            None,
        )
        .await
        .unwrap();
        assert_eq!(started, expected);

        let (external_system, status, meta): (
            String,
            String,
            sqlx::types::Json<serde_json::Value>,
        ) = sqlx::query_as(
            "SELECT external_system,status,meta FROM agent_runs WHERE id=$1 AND company_id=$2",
        )
        .bind(run_id)
        .bind(company_id)
        .fetch_one(&sqlx_pool)
        .await
        .unwrap();
        assert_eq!(external_system, "operator-chat");
        assert_eq!(status, "running");
        assert_eq!(meta.0["execution_mode"], "unattended");
        assert_eq!(
            meta.0["effective_prompt_receipt"],
            serde_json::to_value(expected).unwrap()
        );
        assert_eq!(
            meta.0[super::super::host_model_binding::HOST_MODEL_BINDING_META_KEY],
            serde_json::to_value(test_host_model_binding()).unwrap()
        );
        assert_eq!(meta.0["thread_id"], thread_id.to_string());
        assert!(!meta.0.to_string().contains("current secret"));
        assert!(!meta.0.to_string().contains("prior secret"));

        settle_agent_chat_run(&sqlx_pool, company_id, run_id, "success")
            .await
            .unwrap();
        let (settled_status, finished): (String, bool) = sqlx::query_as(
            "SELECT status,finished_at IS NOT NULL FROM agent_runs WHERE id=$1 AND company_id=$2",
        )
        .bind(run_id)
        .bind(company_id)
        .fetch_one(&sqlx_pool)
        .await
        .unwrap();
        assert_eq!(settled_status, "success");
        assert!(finished);

        let run_count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM agent_runs WHERE company_id=$1 AND external_system='operator-chat'",
        )
        .bind(company_id)
        .fetch_one(&sqlx_pool)
        .await
        .unwrap();
        assert_eq!(
            run_count, 1,
            "all terminal outcomes must join the admitted chat run"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn agent_chat_settlement_fails_closed_for_wrong_surface_or_second_terminal(
        sqlx_pool: sqlx::PgPool,
    ) {
        let company_id: uuid::Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES($1,'Prompt Fence Co') RETURNING id",
        )
        .bind(format!("prompt-fence-{}", uuid::Uuid::new_v4()))
        .fetch_one(&sqlx_pool)
        .await
        .unwrap();
        let unrelated_run: uuid::Uuid = sqlx::query_scalar(
            "INSERT INTO agent_runs(company_id,external_system,status) VALUES($1,'hsm','running') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&sqlx_pool)
        .await
        .unwrap();
        assert!(
            settle_agent_chat_run(&sqlx_pool, company_id, unrelated_run, "success")
                .await
                .is_err()
        );

        let run_id = uuid::Uuid::new_v4();
        let thread_id = uuid::Uuid::new_v4();
        sqlx::query("INSERT INTO chat_threads(id,company_id,actor) VALUES($1,$2,'operator')")
            .bind(thread_id)
            .bind(company_id)
            .execute(&sqlx_pool)
            .await
            .unwrap();
        super::super::agent_chat_queue::enqueue_and_claim(
            &sqlx_pool,
            company_id,
            thread_id,
            run_id,
            "operator",
            "message",
            "receipt-input",
        )
        .await
        .unwrap();
        start_agent_chat_run(
            &sqlx_pool,
            company_id,
            run_id,
            thread_id,
            "operator",
            "message",
            &[],
            &test_host_model_binding(),
            None,
        )
        .await
        .unwrap();
        settle_agent_chat_run(&sqlx_pool, company_id, run_id, "error")
            .await
            .unwrap();
        assert!(
            settle_agent_chat_run(&sqlx_pool, company_id, run_id, "success")
                .await
                .is_err()
        );
        assert!(
            settle_agent_chat_run(&sqlx_pool, company_id, run_id, "waiting")
                .await
                .is_err()
        );
    }
}
