use super::*;
use serde_json::Value;
use uuid::Uuid;

impl AuthorityVersionVector {
    pub fn validate(&self) -> Result<(), ControlProtocolError> {
        let mut seen = Vec::with_capacity(self.authorities.len());
        let mut has_company_ledger = false;
        for authority in &self.authorities {
            if authority.version.trim().is_empty() {
                return Err(ControlProtocolError::EmptyAuthorityVersion);
            }
            if seen.contains(&authority.role) {
                return Err(ControlProtocolError::DuplicateAuthorityRole);
            }
            seen.push(authority.role);
            has_company_ledger |= authority.role == FieldAuthorityRole::CompanyLedger;
        }
        if !has_company_ledger {
            return Err(ControlProtocolError::CompanyLedgerVersionRequired);
        }
        Ok(())
    }

    fn semantically_equals(&self, other: &Self) -> bool {
        self.evaluated_at == other.evaluated_at
            && self.authorities.len() == other.authorities.len()
            && self.authorities.iter().all(|left| {
                other
                    .authorities
                    .iter()
                    .any(|right| left.role == right.role && left.version == right.version)
            })
    }
}

impl ActionOffer {
    pub fn validate(&self) -> Result<(), ControlProtocolError> {
        validate_offer_token(&self.offer_token)?;
        self.expected.validate()?;
        if !is_command_operation(self.binding.operation) {
            return Err(ControlProtocolError::OfferOperationNotCommand);
        }
        if !action_input_matches(self.binding.operation, &self.input) {
            return Err(ControlProtocolError::OfferInputMismatch);
        }
        Ok(())
    }
}

impl QueryEnvelope {
    pub fn validate(&self) -> Result<(), ControlProtocolError> {
        validate_schema(&self.schema)?;
        self.query.validate()
    }
}

impl ControlQuery {
    pub fn validate(&self) -> Result<(), ControlProtocolError> {
        match self {
            ControlQuery::GetReadyWork { limit } if !(1..=MAX_READY_WORK_LIMIT).contains(limit) => {
                Err(ControlProtocolError::ReadyWorkLimitOutOfRange)
            }
            ControlQuery::RetrieveContext {
                query,
                token_budget,
                ..
            } => {
                validate_query_text(query)?;
                if !(1..=MAX_CONTEXT_TOKEN_BUDGET).contains(token_budget) {
                    return Err(ControlProtocolError::ContextTokenBudgetOutOfRange);
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }
}

impl CommandEnvelope {
    pub fn validate(&self) -> Result<(), ControlProtocolError> {
        validate_schema(&self.schema)?;
        if self.idempotency_key.trim().is_empty()
            || self.idempotency_key.len() > MAX_IDEMPOTENCY_KEY_BYTES
        {
            return Err(ControlProtocolError::InvalidIdempotencyKey);
        }
        validate_offer_token(&self.offer_token)?;
        self.command.validate()
    }
}

impl ControlCommand {
    pub fn validate(&self) -> Result<(), ControlProtocolError> {
        match self {
            ControlCommand::ProposeWorkGraph { proposal_ref } => validate_reference(proposal_ref),
            ControlCommand::ClaimWork { .. } | ControlCommand::RecoverOrReconcile { .. } => Ok(()),
            ControlCommand::UpdateWork {
                transition,
                justification,
            } => {
                validate_identifier(transition)?;
                validate_command_text(justification)
            }
            ControlCommand::InvokeCapability {
                capability_id,
                arguments,
                payload_digest,
            } => {
                validate_identifier(capability_id)?;
                validate_payload_digest(payload_digest)?;
                validate_capability_arguments(arguments)
            }
            ControlCommand::CheckpointWork {
                summary,
                unresolved,
            } => {
                validate_command_text(summary)?;
                validate_text_items(unresolved)
            }
            ControlCommand::RecordEvidence {
                evidence_refs,
                claim,
            } => {
                validate_reference_items(evidence_refs)?;
                validate_command_text(claim)
            }
            ControlCommand::Remember {
                scope,
                content,
                confidence_bps,
                source_refs,
            } => {
                validate_identifier(scope)?;
                validate_command_text(content)?;
                if *confidence_bps > 10_000 {
                    return Err(ControlProtocolError::ConfidenceOutOfRange);
                }
                validate_reference_items(source_refs)
            }
            ControlCommand::RequestHuman {
                decision,
                options,
                evidence_refs,
            } => {
                validate_command_text(decision)?;
                if options.is_empty() {
                    return Err(ControlProtocolError::OptionsRequired);
                }
                validate_text_items(options)?;
                validate_reference_items(evidence_refs)
            }
            ControlCommand::SettleWork { evidence_refs, .. } => {
                validate_reference_items(evidence_refs)
            }
        }
    }
}

impl OperatingContext {
    pub fn validate(&self) -> Result<(), ControlProtocolError> {
        validate_lifecycle(self.lifecycle, self.external_transition)?;
        validate_context_summaries(&self.context)
    }
}

impl ContextProvenance {
    pub fn validate(&self) -> Result<(), ControlProtocolError> {
        match self.instruction_authority {
            InstructionAuthority::None => Ok(()),
            _ if self.trust == ContentTrust::Untrusted => {
                Err(ControlProtocolError::UntrustedInstructionAuthority)
            }
            InstructionAuthority::CompanyPolicy
                if self.source == ProvenanceSource::PolicyAuthority
                    && self.trust == ContentTrust::ServerAttested =>
            {
                Ok(())
            }
            InstructionAuthority::AuthenticatedPrincipal
                if self.source == ProvenanceSource::AuthenticatedPrincipal
                    && self.trust == ContentTrust::AuthenticatedPrincipal =>
            {
                Ok(())
            }
            _ => Err(ControlProtocolError::InvalidInstructionAuthority),
        }
    }
}

impl OperationStatus {
    pub fn validate(&self) -> Result<(), ControlProtocolError> {
        validate_lifecycle(self.lifecycle, self.external_transition)?;
        validate_effect_outcome(self.effect, self.receipt_id, self.reason.as_ref())?;
        if self.effect == EffectState::Applied {
            validate_applied_external_settlement(self.external_transition)?;
        }
        Ok(())
    }
}

impl QueryResultEnvelope {
    pub fn validate(&self) -> Result<(), ControlProtocolError> {
        validate_schema(&self.schema)?;
        self.versions.validate()?;
        if let Some(window) = &self.window {
            match (window.completeness, window.next_cursor.is_some()) {
                (ResultCompleteness::Complete, true) => {
                    return Err(ControlProtocolError::CompleteResultHasCursor);
                }
                (ResultCompleteness::Partial, false) if self.omissions.is_empty() => {
                    return Err(ControlProtocolError::PartialResultHasNoContinuation);
                }
                _ => {}
            }
        }
        match &self.result {
            ControlQueryResult::OperatingContext(context) => {
                context.validate()?;
                validate_authority_coverage(&context.authority_map, &self.versions)
            }
            ControlQueryResult::ReadyWorkFrontier(frontier) => {
                for item in &frontier.items {
                    validate_lifecycle(item.lifecycle, item.external_transition)?;
                    validate_authority_coverage(&item.authority_map, &self.versions)?;
                    item.summary.validate()?;
                }
                Ok(())
            }
            ControlQueryResult::WorkInspection(inspection) => {
                validate_lifecycle(inspection.lifecycle, inspection.external_transition)?;
                validate_authority_coverage(&inspection.authority_map, &self.versions)?;
                validate_context_summaries(&inspection.context)
            }
            ControlQueryResult::ContextRetrieval(retrieval) => {
                if retrieval.used_tokens > retrieval.requested_token_budget {
                    return Err(ControlProtocolError::RetrievalBudgetExceeded);
                }
                for item in &retrieval.items {
                    item.provenance.validate()?;
                }
                Ok(())
            }
            ControlQueryResult::CapabilityDiscovery(_) => Ok(()),
            ControlQueryResult::OperationStatus(operation) => operation.validate(),
        }?;
        for offer in &self.allowed_action_offers {
            offer.validate()?;
            if offer.binding.company_id != self.company_id {
                return Err(ControlProtocolError::OfferCompanyMismatch);
            }
            if !offer.expected.semantically_equals(&self.versions) {
                return Err(ControlProtocolError::OfferVersionMismatch);
            }
            validate_offer_result_binding(&self.result, offer)?;
        }
        Ok(())
    }
}

impl ContextSummary {
    pub fn validate(&self) -> Result<(), ControlProtocolError> {
        self.provenance.validate()
    }
}

impl CommandResult {
    pub fn validate(&self) -> Result<(), ControlProtocolError> {
        validate_schema(&self.schema)?;
        self.versions.validate()?;
        validate_lifecycle(self.lifecycle, self.external_transition)?;
        match self.status {
            CommandStatus::Applied => {
                if self.receipt_id.is_none() {
                    return Err(ControlProtocolError::AppliedWithoutReceipt);
                }
                if self.effect != EffectState::Applied {
                    return Err(ControlProtocolError::EffectStateMismatch);
                }
                if self.reason.is_some() {
                    return Err(ControlProtocolError::UnexpectedReason);
                }
                validate_applied_external_settlement(self.external_transition)?;
            }
            CommandStatus::Pending => {
                if self.operation_id.is_none() {
                    return Err(ControlProtocolError::OperationIdRequired);
                }
                if self.effect != EffectState::Pending {
                    return Err(ControlProtocolError::EffectStateMismatch);
                }
                if self.reason.is_some() {
                    return Err(ControlProtocolError::UnexpectedReason);
                }
            }
            CommandStatus::ReconciliationRequired => {
                if self.operation_id.is_none() {
                    return Err(ControlProtocolError::OperationIdRequired);
                }
                if self.effect != EffectState::ReconciliationRequired {
                    return Err(ControlProtocolError::EffectStateMismatch);
                }
                if self.reason.is_some() {
                    return Err(ControlProtocolError::UnexpectedReason);
                }
            }
            CommandStatus::Denied => {
                if self.effect != EffectState::NoEffect {
                    return Err(ControlProtocolError::EffectStateMismatch);
                }
                match self.reason.as_ref() {
                    None => return Err(ControlProtocolError::ReasonRequired),
                    Some(OutcomeReason::Failure { .. }) => {
                        return Err(ControlProtocolError::ReasonTypeMismatch);
                    }
                    Some(OutcomeReason::Denial { .. }) => {}
                }
            }
            CommandStatus::Failed => {
                if self.effect != EffectState::Failed {
                    return Err(ControlProtocolError::EffectStateMismatch);
                }
                match self.reason.as_ref() {
                    None => return Err(ControlProtocolError::ReasonRequired),
                    Some(OutcomeReason::Denial { .. }) => {
                        return Err(ControlProtocolError::ReasonTypeMismatch);
                    }
                    Some(OutcomeReason::Failure { .. }) => {}
                }
            }
        }
        for offer in &self.allowed_next_actions {
            offer.validate()?;
            if offer.binding.company_id != self.company_id {
                return Err(ControlProtocolError::OfferCompanyMismatch);
            }
            if offer.binding.work_id != self.work_id {
                return Err(ControlProtocolError::OfferWorkMismatch);
            }
            validate_offer_run(offer.binding.run_id, self.run_id)?;
            if !offer.expected.semantically_equals(&self.versions) {
                return Err(ControlProtocolError::OfferVersionMismatch);
            }
        }
        Ok(())
    }
}

fn validate_schema(schema: &str) -> Result<(), ControlProtocolError> {
    if schema == CONTROL_PROTOCOL_SCHEMA {
        Ok(())
    } else {
        Err(ControlProtocolError::SchemaMismatch)
    }
}

fn validate_lifecycle(
    lifecycle: WorkLifecycleState,
    external: ExternalTransitionState,
) -> Result<(), ControlProtocolError> {
    if lifecycle == WorkLifecycleState::Active
        && !matches!(
            external,
            ExternalTransitionState::NotLinked | ExternalTransitionState::ClaimSettled
        )
    {
        return Err(ControlProtocolError::ActiveBeforeExternalClaimSettled);
    }
    if lifecycle == WorkLifecycleState::Completed
        && !matches!(
            external,
            ExternalTransitionState::NotLinked | ExternalTransitionState::Settled
        )
    {
        return Err(ControlProtocolError::CompletedBeforeExternalCloseSettled);
    }
    Ok(())
}

fn validate_applied_external_settlement(
    external: ExternalTransitionState,
) -> Result<(), ControlProtocolError> {
    if matches!(
        external,
        ExternalTransitionState::LinkedAvailable
            | ExternalTransitionState::ClaimPending
            | ExternalTransitionState::ClosePending
            | ExternalTransitionState::ReconciliationRequired
    ) {
        return Err(ControlProtocolError::AppliedBeforeExternalSettlement);
    }
    Ok(())
}

fn validate_authority_coverage(
    authority_map: &[FieldAuthority],
    versions: &AuthorityVersionVector,
) -> Result<(), ControlProtocolError> {
    if authority_map.iter().any(|field| {
        !versions
            .authorities
            .iter()
            .any(|version| version.role == field.role)
    }) {
        return Err(ControlProtocolError::MissingAuthorityVersion);
    }
    Ok(())
}

fn validate_context_summaries(context: &[ContextSummary]) -> Result<(), ControlProtocolError> {
    for summary in context {
        summary.validate()?;
    }
    Ok(())
}

fn validate_effect_outcome(
    effect: EffectState,
    receipt_id: Option<Uuid>,
    reason: Option<&OutcomeReason>,
) -> Result<(), ControlProtocolError> {
    match effect {
        EffectState::Applied if receipt_id.is_none() => {
            Err(ControlProtocolError::AppliedWithoutReceipt)
        }
        EffectState::Applied | EffectState::Pending | EffectState::ReconciliationRequired
            if reason.is_some() =>
        {
            Err(ControlProtocolError::UnexpectedReason)
        }
        EffectState::NoEffect => match reason {
            None => Err(ControlProtocolError::ReasonRequired),
            Some(OutcomeReason::Failure { .. }) => Err(ControlProtocolError::ReasonTypeMismatch),
            Some(OutcomeReason::Denial { .. }) => Ok(()),
        },
        EffectState::Failed => match reason {
            None => Err(ControlProtocolError::ReasonRequired),
            Some(OutcomeReason::Denial { .. }) => Err(ControlProtocolError::ReasonTypeMismatch),
            Some(OutcomeReason::Failure { .. }) => Ok(()),
        },
        _ => Ok(()),
    }
}

fn validate_offer_token(offer_token: &str) -> Result<(), ControlProtocolError> {
    if offer_token.trim().is_empty() {
        return Err(ControlProtocolError::EmptyOfferToken);
    }
    if offer_token.len() > MAX_OFFER_TOKEN_BYTES {
        return Err(ControlProtocolError::OfferTokenTooLong);
    }
    Ok(())
}

fn validate_query_text(value: &str) -> Result<(), ControlProtocolError> {
    if value.trim().is_empty() {
        return Err(ControlProtocolError::QueryTextEmpty);
    }
    if value.len() > MAX_QUERY_TEXT_BYTES {
        return Err(ControlProtocolError::QueryTextTooLong);
    }
    Ok(())
}

fn validate_reference(value: &str) -> Result<(), ControlProtocolError> {
    if value.trim().is_empty() {
        return Err(ControlProtocolError::ReferenceEmpty);
    }
    if value.len() > MAX_REFERENCE_BYTES {
        return Err(ControlProtocolError::ReferenceTooLong);
    }
    Ok(())
}

fn validate_identifier(value: &str) -> Result<(), ControlProtocolError> {
    if value.trim().is_empty() {
        return Err(ControlProtocolError::IdentifierEmpty);
    }
    if value.len() > MAX_IDENTIFIER_BYTES {
        return Err(ControlProtocolError::IdentifierTooLong);
    }
    Ok(())
}

fn validate_command_text(value: &str) -> Result<(), ControlProtocolError> {
    if value.trim().is_empty() {
        return Err(ControlProtocolError::CommandTextEmpty);
    }
    if value.len() > MAX_COMMAND_TEXT_BYTES {
        return Err(ControlProtocolError::CommandTextTooLong);
    }
    Ok(())
}

fn validate_reference_items(values: &[String]) -> Result<(), ControlProtocolError> {
    validate_command_item_count(values.len())?;
    for value in values {
        validate_reference(value)?;
    }
    Ok(())
}

fn validate_text_items(values: &[String]) -> Result<(), ControlProtocolError> {
    validate_command_item_count(values.len())?;
    for value in values {
        validate_command_text(value)?;
    }
    Ok(())
}

fn validate_command_item_count(count: usize) -> Result<(), ControlProtocolError> {
    if count > MAX_COMMAND_VECTOR_ITEMS {
        return Err(ControlProtocolError::TooManyCommandItems);
    }
    Ok(())
}

fn validate_payload_digest(digest: &str) -> Result<(), ControlProtocolError> {
    let valid = digest.strip_prefix("sha256:").is_some_and(|hex| {
        hex.len() == 64
            && hex
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
    });
    if !valid {
        return Err(ControlProtocolError::InvalidPayloadDigest);
    }
    Ok(())
}

fn validate_capability_arguments(arguments: &Value) -> Result<(), ControlProtocolError> {
    let mut writer = SizeLimitedWriter::new(MAX_CAPABILITY_ARGUMENT_BYTES);
    match serde_json::to_writer(&mut writer, arguments) {
        Ok(()) => Ok(()),
        Err(_) if writer.exceeded => Err(ControlProtocolError::CapabilityArgumentsTooLarge),
        Err(_) => Err(ControlProtocolError::CapabilityArgumentsSerializationFailed),
    }
}

struct SizeLimitedWriter {
    written: usize,
    limit: usize,
    exceeded: bool,
}

impl SizeLimitedWriter {
    fn new(limit: usize) -> Self {
        Self {
            written: 0,
            limit,
            exceeded: false,
        }
    }
}

impl std::io::Write for SizeLimitedWriter {
    fn write(&mut self, buffer: &[u8]) -> std::io::Result<usize> {
        let Some(next) = self.written.checked_add(buffer.len()) else {
            self.exceeded = true;
            return Err(std::io::Error::other("serialized arguments exceed limit"));
        };
        if next > self.limit {
            self.exceeded = true;
            return Err(std::io::Error::other("serialized arguments exceed limit"));
        }
        self.written = next;
        Ok(buffer.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn is_command_operation(operation: ControlOperation) -> bool {
    matches!(
        operation,
        ControlOperation::ProposeWorkGraph
            | ControlOperation::ClaimWork
            | ControlOperation::UpdateWork
            | ControlOperation::InvokeCapability
            | ControlOperation::CheckpointWork
            | ControlOperation::RecordEvidence
            | ControlOperation::Remember
            | ControlOperation::RequestHuman
            | ControlOperation::RecoverOrReconcile
            | ControlOperation::SettleWork
    )
}

fn action_input_matches(operation: ControlOperation, input: &ActionInputContract) -> bool {
    matches!(
        (operation, input),
        (
            ControlOperation::ProposeWorkGraph,
            ActionInputContract::WorkGraphProposal
        ) | (ControlOperation::ClaimWork, ActionInputContract::NoInput)
            | (
                ControlOperation::UpdateWork,
                ActionInputContract::WorkUpdate
            )
            | (
                ControlOperation::InvokeCapability,
                ActionInputContract::CapabilityArguments { .. }
            )
            | (
                ControlOperation::CheckpointWork,
                ActionInputContract::Checkpoint
            )
            | (
                ControlOperation::RecordEvidence,
                ActionInputContract::EvidenceRecord
            )
            | (
                ControlOperation::Remember,
                ActionInputContract::MemoryRecord
            )
            | (
                ControlOperation::RequestHuman,
                ActionInputContract::HumanRequest
            )
            | (
                ControlOperation::RecoverOrReconcile,
                ActionInputContract::Reconciliation
            )
            | (
                ControlOperation::SettleWork,
                ActionInputContract::Settlement
            )
    )
}

fn validate_offer_result_binding(
    result: &ControlQueryResult,
    offer: &ActionOffer,
) -> Result<(), ControlProtocolError> {
    match result {
        ControlQueryResult::OperatingContext(context) => {
            validate_offer_work_run(offer, context.work_id, context.run_id)
        }
        ControlQueryResult::ReadyWorkFrontier(frontier) => {
            let Some(item) = frontier
                .items
                .iter()
                .find(|item| item.work_id == offer.binding.work_id)
            else {
                return Err(ControlProtocolError::OfferWorkMismatch);
            };
            validate_offer_run(offer.binding.run_id, item.run_id)
        }
        ControlQueryResult::WorkInspection(inspection) => {
            validate_offer_work_run(offer, inspection.work_id, inspection.run_id)
        }
        ControlQueryResult::ContextRetrieval(retrieval) => {
            validate_offer_work_run(offer, retrieval.work_id, retrieval.run_id)
        }
        ControlQueryResult::CapabilityDiscovery(discovery) => {
            validate_offer_work_run(offer, discovery.work_id, discovery.run_id)
        }
        ControlQueryResult::OperationStatus(status) => {
            validate_offer_work_run(offer, status.work_id, status.run_id)?;
            if offer.binding.operation_id != Some(status.operation_id) {
                return Err(ControlProtocolError::OfferOperationIdMismatch);
            }
            Ok(())
        }
    }
}

fn validate_offer_work_run(
    offer: &ActionOffer,
    work_id: Uuid,
    run_id: Option<Uuid>,
) -> Result<(), ControlProtocolError> {
    if offer.binding.work_id != work_id {
        return Err(ControlProtocolError::OfferWorkMismatch);
    }
    validate_offer_run(offer.binding.run_id, run_id)
}

fn validate_offer_run(
    offer_run_id: Option<Uuid>,
    result_run_id: Option<Uuid>,
) -> Result<(), ControlProtocolError> {
    if offer_run_id != result_run_id {
        return Err(ControlProtocolError::OfferRunMismatch);
    }
    Ok(())
}
