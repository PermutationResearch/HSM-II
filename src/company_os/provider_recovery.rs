//! Trusted private provider-operation recovery for Task 12C.
//!
//! Provider work crosses a distributed side-effect boundary. A local process
//! cannot infer whether an upstream completed after it persisted intent but
//! before it crashed. This module therefore lets only a transport that attests
//! `IdempotencyAndRetrieval` retrieve or re-submit a private operation. All
//! other ambiguous states return reconciliation-required without network work.

use anyhow::{Result, anyhow};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use super::{
    tool_cycle_journal::ToolCycleJournalCallScope,
    tool_cycle_resume::{
        CheckpointRecord, ProviderRecoveryCapability, ProviderResumeDecision, plan_resume,
        resume_receipt,
    },
};

/// Private provider-operation material decrypted only from the authenticated
/// Company OS journal and handed only to a trusted recovery transport.
///
/// It deliberately does not implement `Debug` or serialization so accidental
/// logs and Console projections cannot expose the idempotency material.
#[derive(Clone, PartialEq, Eq)]
pub struct PrivateProviderOperation {
    operation_id: String,
    provider_idempotency_key: String,
    recovery_payload: String,
}

impl PrivateProviderOperation {
    pub fn operation_id(&self) -> &str {
        &self.operation_id
    }

    pub fn provider_idempotency_key(&self) -> &str {
        &self.provider_idempotency_key
    }

    /// The exact encrypted-at-rest request representation that a certified
    /// transport must reuse if its documented protocol falls back from lookup
    /// to idempotent resubmission. It is unavailable to Console/public events.
    pub fn recovery_payload(&self) -> &str {
        &self.recovery_payload
    }
}

/// Outcome returned to the recovered agent loop. The response remains private;
/// callers must never mirror it into public run-event payloads.
#[derive(Clone, PartialEq, Eq)]
pub enum RecoveredProviderTurn {
    NoOperation,
    ReplayAcceptedResponse { response: String },
    RetrievedOrRetried { response: String },
    ReconciliationRequired,
}

/// A certified transport either returns the exact accepted response or a new
/// private continuation descriptor that must be journaled before recovery can
/// continue. The latter is required when an idempotent resubmission returns a
/// provider-generated lookup identity (such as a new invocation ARN).
pub enum ProviderRecoveryTransportOutcome {
    AcceptedResponse(String),
    Pending { recovery_payload: String },
}

/// A transport is eligible to receive an idempotency key only if it can both
/// submit under that key and retrieve/deduplicate an ambiguous prior request.
/// The production Ollama/OpenRouter adapters do not currently implement this.
#[async_trait]
pub trait ProviderRecoveryTransport: Send + Sync {
    fn recovery_capability(&self) -> ProviderRecoveryCapability;

    async fn retrieve_or_retry(
        &self,
        operation: PrivateProviderOperation,
    ) -> Result<ProviderRecoveryTransportOutcome>;
}

/// Local adapter for provider routes that cannot prove idempotency plus
/// retrieval. It is intentionally incapable of an outbound recovery call;
/// it exists so those routes can still replay an already accepted encrypted
/// response without being upgraded to a recoverable provider capability.
pub struct ReconcileOnlyProviderRecoveryTransport;

#[async_trait]
impl ProviderRecoveryTransport for ReconcileOnlyProviderRecoveryTransport {
    fn recovery_capability(&self) -> ProviderRecoveryCapability {
        ProviderRecoveryCapability::ReconcileOnly
    }

    async fn retrieve_or_retry(
        &self,
        _operation: PrivateProviderOperation,
    ) -> Result<ProviderRecoveryTransportOutcome> {
        Err(anyhow!(
            "reconcile-only provider transport cannot retrieve or retry an operation"
        ))
    }
}

/// Persist the private dispatch intent before an attested broker crosses the
/// provider boundary. Public metadata exposes only the capability and record
/// kind; operation/key material is encrypted by `ToolCycleJournalCallScope`.
pub async fn persist_provider_dispatch_intent(
    scope: &ToolCycleJournalCallScope,
    operation_id: impl Into<String>,
    provider_idempotency_key: impl Into<String>,
    recovery_payload: impl Into<String>,
    recovery_capability: ProviderRecoveryCapability,
) -> Result<()> {
    scope
        .append(&CheckpointRecord::ProviderDispatchIntent {
            key: scope.key().clone(),
            operation_id: operation_id.into(),
            provider_idempotency_key: provider_idempotency_key.into(),
            recovery_payload: recovery_payload.into(),
            recovery_capability,
        })
        .await
        .map(|_| ())
}

/// Recover one provider operation using only its encrypted journal records.
///
/// An accepted response is replayed without invoking `transport`. A missing
/// response can reach the transport only when both the persisted intent and
/// runtime transport attest `IdempotencyAndRetrieval`. A journal persistence
/// failure after external retrieval is returned to the caller; the durable
/// intent remains, so the next attempt can safely retrieve/deduplicate again.
pub async fn recover_provider_turn(
    scope: &ToolCycleJournalCallScope,
    transport: &dyn ProviderRecoveryTransport,
) -> Result<RecoveredProviderTurn> {
    let records = scope
        .load()
        .await?
        .into_iter()
        .map(|row| row.record)
        .collect::<Vec<_>>();
    let plan = plan_resume(scope.key(), &records)
        .map_err(|error| anyhow!("provider resume plan: {error:?}"))?;
    let provider_decision = plan.provider_decision.clone();
    if !matches!(provider_decision, ProviderResumeDecision::NoOperation) {
        scope
            .append(&CheckpointRecord::ProviderResumeReceipt {
                key: scope.key().clone(),
                receipt: resume_receipt(&plan),
                provider_decision: provider_decision.clone(),
            })
            .await?;
    }
    match provider_decision {
        ProviderResumeDecision::NoOperation => Ok(RecoveredProviderTurn::NoOperation),
        ProviderResumeDecision::RequiresReconciliation => {
            Ok(RecoveredProviderTurn::ReconciliationRequired)
        }
        ProviderResumeDecision::ReplayAcceptedResponse { operation_id } => {
            let response = records
                .iter()
                .rev()
                .find_map(|record| match record {
                    CheckpointRecord::ProviderAcceptedResponse {
                        operation_id: response_id,
                        response,
                        ..
                    } if response_id == &operation_id => Some(response.clone()),
                    _ => None,
                })
                .ok_or_else(|| anyhow!("provider plan selected missing accepted response"))?;
            Ok(RecoveredProviderTurn::ReplayAcceptedResponse { response })
        }
        ProviderResumeDecision::RetrieveOrRetry { operation_id } => {
            if transport.recovery_capability()
                != ProviderRecoveryCapability::IdempotencyAndRetrieval
            {
                return Ok(RecoveredProviderTurn::ReconciliationRequired);
            }
            let operation = records
                .iter()
                .rev()
                .find_map(|record| match record {
                    CheckpointRecord::ProviderDispatchIntent {
                        operation_id: intent_id,
                        provider_idempotency_key,
                        recovery_payload,
                        ..
                    } if intent_id == &operation_id => Some(PrivateProviderOperation {
                        operation_id: intent_id.clone(),
                        provider_idempotency_key: provider_idempotency_key.clone(),
                        recovery_payload: recovery_payload.clone(),
                    }),
                    _ => None,
                })
                .ok_or_else(|| anyhow!("provider plan selected missing dispatch intent"))?;
            let outcome = transport.retrieve_or_retry(operation.clone()).await?;
            let response = match outcome {
                ProviderRecoveryTransportOutcome::AcceptedResponse(response) => response,
                ProviderRecoveryTransportOutcome::Pending { recovery_payload } => {
                    if recovery_payload.is_empty() || recovery_payload.len() > 512_000 {
                        return Err(anyhow!(
                            "provider recovery transport returned invalid continuation state"
                        ));
                    }
                    persist_provider_dispatch_intent(
                        scope,
                        operation.operation_id,
                        operation.provider_idempotency_key,
                        recovery_payload,
                        ProviderRecoveryCapability::IdempotencyAndRetrieval,
                    )
                    .await?;
                    return Ok(RecoveredProviderTurn::ReconciliationRequired);
                }
            };
            if response.is_empty() || response.len() > 512_000 {
                return Err(anyhow!(
                    "provider recovery transport returned invalid response"
                ));
            }
            scope
                .append(&CheckpointRecord::ProviderAcceptedResponse {
                    key: scope.key().clone(),
                    operation_id,
                    response: response.clone(),
                })
                .await?;
            scope
                .append(&CheckpointRecord::ProviderFinish {
                    key: scope.key().clone(),
                })
                .await?;
            Ok(RecoveredProviderTurn::RetrievedOrRetried { response })
        }
    }
}

/// Maximum bytes of completed provider output a recovery readback will accept.
const BEDROCK_MAX_OUTPUT_BYTES: usize = 512_000;

/// The documented status of a Bedrock asynchronous invocation.
///
/// Mirrors `GetAsyncInvoke`'s `InProgress` / `Completed` / `Failed` states. The
/// completed output is not carried inline; it is published to a configured data
/// destination that a separate authenticated reader must fetch.
#[derive(Clone, PartialEq, Eq)]
pub enum BedrockAsyncStatus {
    InProgress,
    Completed,
    Failed,
}

/// The configured output destination of a completed asynchronous invocation
/// (for example an S3 URI). It is opaque to this module; the reader resolves it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BedrockOutputLocation(pub String);

/// A single asynchronous invocation as returned by `GetAsyncInvoke`.
#[derive(Clone, PartialEq, Eq)]
pub struct BedrockInvocation {
    /// Provider-returned identity. It must match the ARN used for lookup.
    pub invocation_arn: String,
    /// Provider-returned idempotency identity. Recovery refuses a missing or
    /// different token instead of trusting only the lookup URL.
    pub client_request_token: Option<String>,
    /// Provider-returned model ARN. It must identify the exact configured
    /// model ID (or equal an explicitly configured model ARN).
    pub model_arn: String,
    pub status: BedrockAsyncStatus,
    /// Present only when `status` is `Completed`.
    pub output_location: Option<BedrockOutputLocation>,
}

/// The two documented Bedrock runtime primitives an adapter needs. Kept behind a
/// trait so the recovery logic can be exercised without live AWS credentials;
/// a production implementation must bind a dedicated credential boundary, fixed
/// regional endpoint, and model policy.
#[async_trait]
pub trait BedrockAsyncInvokeApi: Send + Sync {
    /// Retrieve an invocation by its already persisted ARN. A lookup failure is
    /// ambiguous and must remain an error; AWS does not document "not found" as
    /// proof that a prior invocation did not execute.
    async fn get_async_invoke(&self, invocation_arn: &str) -> Result<BedrockInvocation>;

    /// Idempotently (re)submit under the exact private `client_request_token`.
    /// The documented token guarantees the provider does not duplicate the
    /// request. Returns the invocation ARN.
    async fn start_async_invoke(
        &self,
        client_request_token: &str,
        model_id: &str,
        request_body: &str,
        output_location: &BedrockOutputLocation,
    ) -> Result<String>;
}

/// Authenticated reader for the completed output object. It is separate from the
/// control API because the asynchronous result is published to a data destination,
/// and reading it must be authenticated in its own right. A production adapter
/// must additionally bind this read to immutable/versioned object evidence; the
/// pre-bound URI alone cannot detect mutation at the same key.
#[async_trait]
pub trait BedrockOutputReader: Send + Sync {
    async fn read_completed_output(&self, location: &BedrockOutputLocation) -> Result<Vec<u8>>;
}

/// The private recovery descriptor carried in `recovery_payload`. It binds the
/// exact resubmission request to the invocation ARN and the pre-bound output
/// destination. The destination is known before dispatch, unlike the generated
/// response bytes, and must match the authenticated `GetAsyncInvoke` result.
// Deliberately no `Debug`: the descriptor carries private request material.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct BedrockRecoveryDescriptor {
    /// Absent whenever the provider-generated ARN has not been durably recorded,
    /// including both pre-dispatch and a lost `StartAsyncInvoke` response. Recovery
    /// must resubmit the exact tuple under the stable token; it cannot invent an ARN
    /// to query. Once returned, recovery persists the ARN before any lookup.
    #[serde(default)]
    invocation_arn: Option<String>,
    model_id: String,
    request_body: String,
    expected_output_location: String,
}

impl BedrockRecoveryDescriptor {
    fn parse(recovery_payload: &str) -> Result<Self> {
        let descriptor: BedrockRecoveryDescriptor = serde_json::from_str(recovery_payload)
            .map_err(|error| anyhow!("bedrock recovery descriptor is invalid: {error}"))?;
        if descriptor
            .invocation_arn
            .as_deref()
            .is_some_and(|arn| arn.is_empty() || !valid_bedrock_invocation_arn(arn))
            || descriptor.model_id.is_empty()
            || descriptor.request_body.is_empty()
            || descriptor.expected_output_location.is_empty()
        {
            return Err(anyhow!(
                "bedrock recovery descriptor has empty required fields"
            ));
        }
        if descriptor.request_body.len() > BEDROCK_MAX_OUTPUT_BYTES {
            return Err(anyhow!(
                "bedrock recovery request body exceeds the bounded size"
            ));
        }
        let request_body = serde_json::from_str::<serde_json::Value>(&descriptor.request_body)
            .map_err(|_| anyhow!("bedrock recovery request body is not valid JSON"))?;
        if !request_body.is_object() {
            return Err(anyhow!(
                "bedrock recovery request body is not a JSON object"
            ));
        }
        let output = url::Url::parse(&descriptor.expected_output_location)
            .map_err(|_| anyhow!("bedrock recovery output location is invalid"))?;
        if output.scheme() != "s3"
            || output.host_str().is_none()
            || output.path().trim_matches('/').is_empty()
            || output.query().is_some()
            || output.fragment().is_some()
            || !output.username().is_empty()
            || output.password().is_some()
        {
            return Err(anyhow!("bedrock recovery output location is invalid"));
        }
        Ok(descriptor)
    }
}

fn aws_arn_parts(value: &str) -> Option<[&str; 6]> {
    let mut parts = value.splitn(6, ':');
    let parsed = [
        parts.next()?,
        parts.next()?,
        parts.next()?,
        parts.next()?,
        parts.next()?,
        parts.next()?,
    ];
    (parsed[0] == "arn"
        && !parsed[1].is_empty()
        && !parsed[2].is_empty()
        && !parsed[3].is_empty()
        && !parsed[5].is_empty())
    .then_some(parsed)
}

fn valid_bedrock_invocation_arn(value: &str) -> bool {
    aws_arn_parts(value).is_some_and(|parts| {
        parts[2] == "bedrock"
            && parts[4].len() == 12
            && parts[4].bytes().all(|byte| byte.is_ascii_digit())
            && parts[5].strip_prefix("async-invoke/").is_some_and(|id| {
                !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_alphanumeric())
            })
    })
}

fn bedrock_model_identity_matches(model_id: &str, model_arn: &str, invocation_arn: &str) -> bool {
    let Some(model) = aws_arn_parts(model_arn) else {
        return false;
    };
    let Some(invocation) = aws_arn_parts(invocation_arn) else {
        return false;
    };
    let identity_is_bound = model[1] == invocation[1]
        && model[2] == "bedrock"
        && model[3] == invocation[3]
        && model[5]
            .strip_prefix("foundation-model/")
            .is_some_and(|id| !id.is_empty());
    if !identity_is_bound {
        return false;
    }
    if model_id.starts_with("arn:") {
        model_id == model_arn
    } else {
        model[5] == format!("foundation-model/{model_id}")
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BedrockTextOutputEnvelope {
    assistant_text: String,
}

/// Candidate provider-recovery transport for Amazon Bedrock asynchronous
/// inference, following `docs/company-os/PROVIDER_RECOVERY_CONTRACTS.md`.
///
/// It attests `IdempotencyAndRetrieval` because it can both idempotently resubmit
/// under the private `clientRequestToken` and retrieve a completed invocation's
/// authenticated output. Recovery with no persisted provider-generated ARN
/// resubmits the exact request tuple under the stable token and persists the
/// returned ARN before lookup. Once an ARN exists, lookup failure remains
/// ambiguous and fails closed. `InProgress` / `Failed` / oversized / malformed
/// output also fail closed without returning a response.
///
/// NOT PROMOTED: this type is intentionally not referenced by any runtime
/// provider selector. Wiring it as a live route requires a dedicated credential
/// boundary, fixed endpoint/model policy, and the independently reviewed installed
/// evidence the contract document enumerates. Instantiating it does not, by
/// itself, advertise `idempotency_and_retrieval` for any production route.
pub struct BedrockProviderRecoveryTransport<A, R>
where
    A: BedrockAsyncInvokeApi,
    R: BedrockOutputReader,
{
    api: A,
    reader: R,
}

impl<A, R> BedrockProviderRecoveryTransport<A, R>
where
    A: BedrockAsyncInvokeApi,
    R: BedrockOutputReader,
{
    pub fn new(api: A, reader: R) -> Self {
        Self { api, reader }
    }
}

#[async_trait]
impl<A, R> ProviderRecoveryTransport for BedrockProviderRecoveryTransport<A, R>
where
    A: BedrockAsyncInvokeApi,
    R: BedrockOutputReader,
{
    fn recovery_capability(&self) -> ProviderRecoveryCapability {
        ProviderRecoveryCapability::IdempotencyAndRetrieval
    }

    async fn retrieve_or_retry(
        &self,
        operation: PrivateProviderOperation,
    ) -> Result<ProviderRecoveryTransportOutcome> {
        let descriptor = BedrockRecoveryDescriptor::parse(operation.recovery_payload())?;
        let client_request_token = operation.provider_idempotency_key();
        let Some(invocation_arn) = descriptor.invocation_arn.as_deref() else {
            let arn = self
                .api
                .start_async_invoke(
                    client_request_token,
                    &descriptor.model_id,
                    &descriptor.request_body,
                    &BedrockOutputLocation(descriptor.expected_output_location.clone()),
                )
                .await?;
            if !valid_bedrock_invocation_arn(&arn) {
                return Err(anyhow!(
                    "bedrock start returned an invalid invocation identity"
                ));
            }
            let recovery_payload = serde_json::to_string(&BedrockRecoveryDescriptor {
                invocation_arn: Some(arn),
                model_id: descriptor.model_id,
                request_body: descriptor.request_body,
                expected_output_location: descriptor.expected_output_location,
            })
            .map_err(|error| anyhow!("bedrock continuation descriptor failed: {error}"))?;
            return Ok(ProviderRecoveryTransportOutcome::Pending { recovery_payload });
        };
        let invocation = self.api.get_async_invoke(invocation_arn).await?;
        if invocation.invocation_arn != invocation_arn {
            return Err(anyhow!(
                "bedrock lookup returned a different invocation identity"
            ));
        }
        if invocation.client_request_token.as_deref() != Some(client_request_token) {
            return Err(anyhow!(
                "bedrock lookup returned a missing or different client request token"
            ));
        }
        if !bedrock_model_identity_matches(
            &descriptor.model_id,
            &invocation.model_arn,
            invocation_arn,
        ) {
            return Err(anyhow!(
                "bedrock lookup returned a different model identity"
            ));
        }
        match invocation.status {
            BedrockAsyncStatus::InProgress => Err(anyhow!(
                "bedrock async invoke {} is still in progress",
                invocation_arn
            )),
            BedrockAsyncStatus::Failed => Err(anyhow!(
                "bedrock async invoke {} reported a failed status",
                invocation_arn
            )),
            BedrockAsyncStatus::Completed => {
                let location = invocation.output_location.ok_or_else(|| {
                    anyhow!("bedrock completed invocation is missing its output location")
                })?;
                if location.0 != descriptor.expected_output_location {
                    return Err(anyhow!(
                        "bedrock completed output location does not match the pre-bound destination"
                    ));
                }
                let output = self.reader.read_completed_output(&location).await?;
                if output.is_empty() || output.len() > BEDROCK_MAX_OUTPUT_BYTES {
                    return Err(anyhow!(
                        "bedrock completed output is empty or exceeds the bound"
                    ));
                }
                let output: BedrockTextOutputEnvelope = serde_json::from_slice(&output)
                    .map_err(|_| anyhow!("bedrock completed output schema is invalid"))?;
                if output.assistant_text.is_empty()
                    || output.assistant_text.len() > BEDROCK_MAX_OUTPUT_BYTES
                {
                    return Err(anyhow!(
                        "bedrock completed assistant text is empty or exceeds the bound"
                    ));
                }
                Ok(ProviderRecoveryTransportOutcome::AcceptedResponse(
                    output.assistant_text,
                ))
            }
        }
    }
}

const STEP_FUNCTIONS_MAX_BYTES: usize = 512_000;

/// The documented terminal and non-terminal states of a Step Functions
/// Standard execution as returned by `DescribeExecution`.
#[derive(Clone, PartialEq, Eq)]
pub enum StepFunctionsExecutionStatus {
    Running,
    Succeeded,
    Failed,
    TimedOut,
    Aborted,
    PendingRedrive,
}

/// One execution as returned by `DescribeExecution`. Like the Bedrock types it
/// deliberately does not implement `Debug`: input and output are private turn
/// material.
#[derive(Clone, PartialEq, Eq)]
pub struct StepFunctionsExecution {
    /// Provider-returned identity. It must match the ARN used for lookup.
    pub execution_arn: String,
    /// Provider-returned execution name (the idempotency identity).
    pub name: String,
    /// Present when the execution was started against a state-machine version.
    /// Recovery refuses a missing or different version — an unpinned or
    /// substituted definition is a foreign side effect.
    pub state_machine_version_arn: Option<String>,
    pub status: StepFunctionsExecutionStatus,
    /// The exact input the execution was started with.
    pub input: Option<String>,
    /// Present only for a succeeded execution.
    pub output: Option<String>,
    /// Documented redrive counter. Any redrive re-executes states, which is a
    /// second side effect; recovery refuses redriven executions.
    pub redrive_count: u32,
}

/// Outcome of the documented idempotent `StartExecution` call.
pub enum StepFunctionsStartOutcome {
    /// The execution is running (first start, or the documented idempotent
    /// same-name/same-input repeat while running).
    Started { execution_arn: String },
    /// The documented `ExecutionAlreadyExists` conflict: an execution with this
    /// name exists (closed, or started with different input). This proves a
    /// same-name dispatch happened but proves nothing about its input — the
    /// caller must bind input/version at `DescribeExecution` readback.
    AlreadyExists,
}

/// The two documented Step Functions primitives the broker needs, behind a
/// trait so the contract is testable without AWS credentials. A production
/// implementation must bind a dedicated credential boundary, a fixed region,
/// and a version-pinned state machine whose definition configures no `Retry`.
#[async_trait]
pub trait StepFunctionsExecutionApi: Send + Sync {
    /// `StartExecution` against the pinned state-machine VERSION ARN with a
    /// deterministic execution name and canonical input.
    async fn start_execution(
        &self,
        state_machine_version_arn: &str,
        name: &str,
        input: &str,
    ) -> Result<StepFunctionsStartOutcome>;

    /// `DescribeExecution`. Documented as eventually consistent: a lookup
    /// failure after a recorded start is ambiguous and must remain an error.
    async fn describe_execution(&self, execution_arn: &str) -> Result<StepFunctionsExecution>;
}

fn valid_step_functions_execution_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 80
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

/// The deterministic execution ARN implied by a state-machine version ARN and
/// an execution name (`arn:{partition}:states:{region}:{account}:execution:
/// {machine}:{name}`). Returns `None` unless the version ARN is a well-formed
/// `states` `stateMachine:{name}:{numeric-version}` resource.
fn step_functions_execution_arn(version_arn: &str, execution_name: &str) -> Option<String> {
    let parts = aws_arn_parts(version_arn)?;
    let resource = parts[5].strip_prefix("stateMachine:")?;
    let (machine, version) = resource.split_once(':')?;
    (parts[2] == "states"
        && parts[4].len() == 12
        && parts[4].bytes().all(|byte| byte.is_ascii_digit())
        && !machine.is_empty()
        && !version.is_empty()
        && version.bytes().all(|byte| byte.is_ascii_digit())
        && valid_step_functions_execution_name(execution_name))
    .then(|| {
        format!(
            "arn:{}:states:{}:{}:execution:{}:{}",
            parts[1], parts[3], parts[4], machine, execution_name
        )
    })
}

/// Private recovery descriptor for one provider turn brokered through a Step
/// Functions Standard execution. The execution name IS the provider-visible
/// idempotency identity and must equal the journaled private idempotency key;
/// the canonical input must be byte-canonical so exact readback comparison is
/// meaningful.
// Deliberately no `Debug`: the descriptor carries private request material.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct StepFunctionsRecoveryDescriptor {
    /// Absent until a start outcome has been durably recorded. Recovery never
    /// invents an identity to query before the provider has confirmed one.
    #[serde(default)]
    execution_arn: Option<String>,
    state_machine_version_arn: String,
    execution_name: String,
    canonical_input: String,
}

impl StepFunctionsRecoveryDescriptor {
    fn parse(recovery_payload: &str) -> Result<(Self, String)> {
        let descriptor: StepFunctionsRecoveryDescriptor = serde_json::from_str(recovery_payload)
            .map_err(|error| anyhow!("step functions recovery descriptor is invalid: {error}"))?;
        if !valid_step_functions_execution_name(&descriptor.execution_name) {
            return Err(anyhow!(
                "step functions recovery descriptor has an invalid execution name"
            ));
        }
        if descriptor.canonical_input.is_empty()
            || descriptor.canonical_input.len() > STEP_FUNCTIONS_MAX_BYTES
        {
            return Err(anyhow!(
                "step functions recovery input is empty or exceeds the bound"
            ));
        }
        let input = serde_json::from_str::<serde_json::Value>(&descriptor.canonical_input)
            .map_err(|_| anyhow!("step functions recovery input is not valid JSON"))?;
        if !input.is_object() {
            return Err(anyhow!(
                "step functions recovery input is not a JSON object"
            ));
        }
        let derived = step_functions_execution_arn(
            &descriptor.state_machine_version_arn,
            &descriptor.execution_name,
        )
        .ok_or_else(|| {
            anyhow!("step functions recovery descriptor has an invalid state machine version ARN")
        })?;
        if descriptor
            .execution_arn
            .as_deref()
            .is_some_and(|arn| arn != derived)
        {
            return Err(anyhow!(
                "step functions recovery descriptor execution identity does not match its \
                 pinned state machine and name"
            ));
        }
        Ok((descriptor, derived))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StepFunctionsTextOutputEnvelope {
    assistant_text: String,
}

/// Candidate provider-recovery transport brokering one text provider turn
/// through an AWS Step Functions Standard workflow, following the evaluation in
/// `docs/company-os/PROVIDER_RECOVERY_CONTRACTS.md`.
///
/// Documented semantics this contract leans on: `StartExecution` is idempotent
/// for a running Standard execution with the same name and input; a same-name
/// conflict raises `ExecutionAlreadyExists` (which proves a prior same-name
/// dispatch but nothing about its input); Standard states run exactly once when
/// the definition configures no `Retry`; `DescribeExecution` returns the
/// version, exact input, status, and successful output but is eventually
/// consistent. Recovery therefore: resubmits the exact tuple when no execution
/// identity was durably recorded and persists the returned (or derived, on a
/// name conflict) identity before any trust; binds identity, name, pinned
/// version, exact canonical input, and a zero redrive count at readback; and
/// fails closed on every lookup error, non-success status, redrive, or output
/// schema violation without a second dispatch.
///
/// NOT PROMOTED: this type is intentionally not referenced by any runtime
/// provider selector. Wiring it as a live route requires a dedicated credential
/// boundary, least-privilege IAM, a fixed region/state-machine-version/model
/// policy, and installed adversarial tenant/version-substitution evidence.
pub struct StepFunctionsProviderRecoveryTransport<A>
where
    A: StepFunctionsExecutionApi,
{
    api: A,
}

impl<A> StepFunctionsProviderRecoveryTransport<A>
where
    A: StepFunctionsExecutionApi,
{
    pub fn new(api: A) -> Self {
        Self { api }
    }
}

#[async_trait]
impl<A> ProviderRecoveryTransport for StepFunctionsProviderRecoveryTransport<A>
where
    A: StepFunctionsExecutionApi,
{
    fn recovery_capability(&self) -> ProviderRecoveryCapability {
        ProviderRecoveryCapability::IdempotencyAndRetrieval
    }

    async fn retrieve_or_retry(
        &self,
        operation: PrivateProviderOperation,
    ) -> Result<ProviderRecoveryTransportOutcome> {
        let (descriptor, derived_arn) =
            StepFunctionsRecoveryDescriptor::parse(operation.recovery_payload())?;
        if descriptor.execution_name != operation.provider_idempotency_key() {
            return Err(anyhow!(
                "step functions descriptor names a different execution than the journaled \
                 idempotency key"
            ));
        }
        let Some(execution_arn) = descriptor.execution_arn.as_deref() else {
            let outcome = self
                .api
                .start_execution(
                    &descriptor.state_machine_version_arn,
                    &descriptor.execution_name,
                    &descriptor.canonical_input,
                )
                .await?;
            let confirmed_arn = match outcome {
                StepFunctionsStartOutcome::Started { execution_arn } => {
                    if execution_arn != derived_arn {
                        return Err(anyhow!(
                            "step functions start returned a foreign execution identity"
                        ));
                    }
                    execution_arn
                }
                // The conflict proves a same-name execution exists; the derived
                // identity is recorded and the next attempt binds input/version
                // at readback before trusting anything.
                StepFunctionsStartOutcome::AlreadyExists => derived_arn,
            };
            let recovery_payload = serde_json::to_string(&StepFunctionsRecoveryDescriptor {
                execution_arn: Some(confirmed_arn),
                state_machine_version_arn: descriptor.state_machine_version_arn,
                execution_name: descriptor.execution_name,
                canonical_input: descriptor.canonical_input,
            })
            .map_err(|error| anyhow!("step functions continuation descriptor failed: {error}"))?;
            return Ok(ProviderRecoveryTransportOutcome::Pending { recovery_payload });
        };
        let execution = self.api.describe_execution(execution_arn).await?;
        if execution.execution_arn != execution_arn || execution.name != descriptor.execution_name {
            return Err(anyhow!(
                "step functions lookup returned a different execution identity"
            ));
        }
        if execution.state_machine_version_arn.as_deref()
            != Some(descriptor.state_machine_version_arn.as_str())
        {
            return Err(anyhow!(
                "step functions lookup returned a missing or different state machine version"
            ));
        }
        if execution.input.as_deref() != Some(descriptor.canonical_input.as_str()) {
            return Err(anyhow!(
                "step functions lookup returned different input: same-name execution is a \
                 foreign side effect"
            ));
        }
        if execution.redrive_count != 0 {
            return Err(anyhow!(
                "step functions execution was redriven; redriven states are a second side effect"
            ));
        }
        match execution.status {
            StepFunctionsExecutionStatus::Running => Err(anyhow!(
                "step functions execution {execution_arn} is still running"
            )),
            StepFunctionsExecutionStatus::PendingRedrive => Err(anyhow!(
                "step functions execution {execution_arn} is pending redrive"
            )),
            StepFunctionsExecutionStatus::Failed
            | StepFunctionsExecutionStatus::TimedOut
            | StepFunctionsExecutionStatus::Aborted => Err(anyhow!(
                "step functions execution {execution_arn} reported a non-success terminal status"
            )),
            StepFunctionsExecutionStatus::Succeeded => {
                let output = execution.output.ok_or_else(|| {
                    anyhow!("step functions succeeded execution is missing its output")
                })?;
                if output.is_empty() || output.len() > STEP_FUNCTIONS_MAX_BYTES {
                    return Err(anyhow!(
                        "step functions output is empty or exceeds the bound"
                    ));
                }
                let output: StepFunctionsTextOutputEnvelope = serde_json::from_str(&output)
                    .map_err(|_| anyhow!("step functions output schema is invalid"))?;
                if output.assistant_text.is_empty()
                    || output.assistant_text.len() > STEP_FUNCTIONS_MAX_BYTES
                {
                    return Err(anyhow!(
                        "step functions assistant text is empty or exceeds the bound"
                    ));
                }
                Ok(ProviderRecoveryTransportOutcome::AcceptedResponse(
                    output.assistant_text,
                ))
            }
        }
    }
}

#[cfg(test)]
mod bedrock_tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    const INVOCATION_ARN: &str = "arn:aws:bedrock:us-east-1:123456789012:async-invoke/abc";
    const RESUBMITTED_ARN: &str = "arn:aws:bedrock:us-east-1:123456789012:async-invoke/resubmitted";
    const MODEL_ID: &str = "provider.test-text-model-v1:0";
    const MODEL_ARN: &str =
        "arn:aws:bedrock:us-east-1:123456789012:foundation-model/provider.test-text-model-v1:0";
    const REQUEST_BODY: &str = r#"{"prompt":"exact private request"}"#;
    const OUTPUT_LOCATION: &str = "s3://bucket/output";

    fn operation(payload: &str) -> PrivateProviderOperation {
        PrivateProviderOperation {
            operation_id: "bedrock-op".into(),
            provider_idempotency_key: "client-request-token-9".into(),
            recovery_payload: payload.into(),
        }
    }

    fn descriptor() -> String {
        descriptor_for(Some(INVOCATION_ARN))
    }

    fn descriptor_for(invocation_arn: Option<&str>) -> String {
        serde_json::json!({
            "invocation_arn": invocation_arn,
            "model_id": MODEL_ID,
            "request_body": REQUEST_BODY,
            "expected_output_location": OUTPUT_LOCATION,
        })
        .to_string()
    }

    fn output(text: &str) -> Vec<u8> {
        serde_json::json!({"assistant_text": text})
            .to_string()
            .into_bytes()
    }

    #[derive(Debug, PartialEq, Eq)]
    struct StartCall {
        client_request_token: String,
        model_id: String,
        request_body: String,
        output_location: BedrockOutputLocation,
    }

    struct ScriptedApi {
        // Sequence of results for successive get_async_invoke calls.
        gets: Mutex<Vec<BedrockInvocation>>,
        get_arns: Arc<Mutex<Vec<String>>>,
        started: Arc<Mutex<Vec<StartCall>>>,
    }

    #[async_trait]
    impl BedrockAsyncInvokeApi for ScriptedApi {
        async fn get_async_invoke(&self, invocation_arn: &str) -> Result<BedrockInvocation> {
            self.get_arns
                .lock()
                .unwrap()
                .push(invocation_arn.to_string());
            let mut gets = self.gets.lock().unwrap();
            if gets.is_empty() {
                return Err(anyhow!("unexpected extra get_async_invoke call"));
            }
            Ok(gets.remove(0))
        }

        async fn start_async_invoke(
            &self,
            client_request_token: &str,
            model_id: &str,
            request_body: &str,
            output_location: &BedrockOutputLocation,
        ) -> Result<String> {
            self.started.lock().unwrap().push(StartCall {
                client_request_token: client_request_token.to_string(),
                model_id: model_id.to_string(),
                request_body: request_body.to_string(),
                output_location: output_location.clone(),
            });
            Ok(RESUBMITTED_ARN.into())
        }
    }

    struct FixedReader {
        bytes: Vec<u8>,
        reads: Arc<AtomicUsize>,
    }

    #[async_trait]
    impl BedrockOutputReader for FixedReader {
        async fn read_completed_output(
            &self,
            _location: &BedrockOutputLocation,
        ) -> Result<Vec<u8>> {
            self.reads.fetch_add(1, Ordering::SeqCst);
            Ok(self.bytes.clone())
        }
    }

    fn completed_for(invocation_arn: &str) -> BedrockInvocation {
        BedrockInvocation {
            invocation_arn: invocation_arn.into(),
            client_request_token: Some("client-request-token-9".into()),
            model_arn: MODEL_ARN.into(),
            status: BedrockAsyncStatus::Completed,
            output_location: Some(BedrockOutputLocation(OUTPUT_LOCATION.into())),
        }
    }

    fn completed() -> BedrockInvocation {
        completed_for(INVOCATION_ARN)
    }

    fn scripted_api(gets: Vec<BedrockInvocation>) -> ScriptedApi {
        ScriptedApi {
            gets: Mutex::new(gets),
            get_arns: Arc::new(Mutex::new(vec![])),
            started: Arc::new(Mutex::new(vec![])),
        }
    }

    #[tokio::test]
    async fn attests_idempotency_and_retrieval() {
        let transport = BedrockProviderRecoveryTransport::new(
            scripted_api(vec![]),
            FixedReader {
                bytes: vec![],
                reads: Arc::new(AtomicUsize::new(0)),
            },
        );
        assert_eq!(
            transport.recovery_capability(),
            ProviderRecoveryCapability::IdempotencyAndRetrieval
        );
    }

    #[tokio::test]
    async fn retrieval_after_restart_returns_the_completed_output() {
        let reads = Arc::new(AtomicUsize::new(0));
        let transport = BedrockProviderRecoveryTransport::new(
            scripted_api(vec![completed()]),
            FixedReader {
                bytes: output("recovered assistant answer"),
                reads: reads.clone(),
            },
        );
        let response = transport
            .retrieve_or_retry(operation(&descriptor()))
            .await
            .expect("completed retrieval");
        assert!(matches!(
            response,
            ProviderRecoveryTransportOutcome::AcceptedResponse(ref response)
                if response == "recovered assistant answer"
        ));
        assert_eq!(reads.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn unknown_arn_resubmits_exact_tuple_then_retrieves_by_returned_arn() {
        let started = Arc::new(Mutex::new(vec![]));
        let get_arns = Arc::new(Mutex::new(vec![]));
        let transport = BedrockProviderRecoveryTransport::new(
            ScriptedApi {
                gets: Mutex::new(vec![completed_for(RESUBMITTED_ARN)]),
                get_arns: get_arns.clone(),
                started: started.clone(),
            },
            FixedReader {
                bytes: output("eventual answer"),
                reads: Arc::new(AtomicUsize::new(0)),
            },
        );
        let payload = descriptor_for(None);
        // With no provider-generated ARN, querying would be fictional. Submit the
        // exact durable tuple under the stable token and persist the returned ARN.
        let first = transport
            .retrieve_or_retry(operation(&payload))
            .await
            .expect("unknown ARN returns durable continuation state");
        let updated_payload = match first {
            ProviderRecoveryTransportOutcome::Pending { recovery_payload } => recovery_payload,
            ProviderRecoveryTransportOutcome::AcceptedResponse(_) => {
                panic!("unknown ARN cannot already have an accepted response")
            }
        };
        let updated = BedrockRecoveryDescriptor::parse(&updated_payload)
            .expect("returned invocation identity must be persistable");
        assert_eq!(updated.invocation_arn, Some(RESUBMITTED_ARN.to_string()));
        assert_eq!(
            started.lock().unwrap().as_slice(),
            &[StartCall {
                client_request_token: "client-request-token-9".into(),
                model_id: MODEL_ID.into(),
                request_body: REQUEST_BODY.into(),
                output_location: BedrockOutputLocation(OUTPUT_LOCATION.into()),
            }],
            "resubmission must reuse the exact token/model/body/output tuple"
        );
        assert!(get_arns.lock().unwrap().is_empty());
        // Second attempt: the invocation is now completed and retrievable.
        let second = transport
            .retrieve_or_retry(operation(&updated_payload))
            .await
            .expect("completed on retry");
        assert!(matches!(
            second,
            ProviderRecoveryTransportOutcome::AcceptedResponse(ref response)
                if response == "eventual answer"
        ));
        // No second resubmission occurred.
        assert_eq!(started.lock().unwrap().len(), 1);
        assert_eq!(get_arns.lock().unwrap().as_slice(), &[RESUBMITTED_ARN]);
    }

    #[tokio::test]
    async fn known_arn_lookup_failure_never_resubmits() {
        let started = Arc::new(Mutex::new(vec![]));
        let get_arns = Arc::new(Mutex::new(vec![]));
        let transport = BedrockProviderRecoveryTransport::new(
            ScriptedApi {
                gets: Mutex::new(vec![]),
                get_arns: get_arns.clone(),
                started: started.clone(),
            },
            FixedReader {
                bytes: output("must not be read"),
                reads: Arc::new(AtomicUsize::new(0)),
            },
        );

        assert!(
            transport
                .retrieve_or_retry(operation(&descriptor()))
                .await
                .is_err()
        );
        assert_eq!(get_arns.lock().unwrap().as_slice(), &[INVOCATION_ARN]);
        assert!(started.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn in_progress_and_failed_status_fail_closed() {
        for status in [BedrockAsyncStatus::InProgress, BedrockAsyncStatus::Failed] {
            let transport = BedrockProviderRecoveryTransport::new(
                ScriptedApi {
                    gets: Mutex::new(vec![BedrockInvocation {
                        invocation_arn: INVOCATION_ARN.into(),
                        client_request_token: Some("client-request-token-9".into()),
                        model_arn: MODEL_ARN.into(),
                        status,
                        output_location: None,
                    }]),
                    get_arns: Arc::new(Mutex::new(vec![])),
                    started: Arc::new(Mutex::new(vec![])),
                },
                FixedReader {
                    bytes: b"unused".to_vec(),
                    reads: Arc::new(AtomicUsize::new(0)),
                },
            );
            assert!(
                transport
                    .retrieve_or_retry(operation(&descriptor()))
                    .await
                    .is_err()
            );
        }
    }

    #[tokio::test]
    async fn substituted_output_location_is_rejected_before_readback() {
        let reads = Arc::new(AtomicUsize::new(0));
        let transport = BedrockProviderRecoveryTransport::new(
            ScriptedApi {
                gets: Mutex::new(vec![BedrockInvocation {
                    invocation_arn: INVOCATION_ARN.into(),
                    client_request_token: Some("client-request-token-9".into()),
                    model_arn: MODEL_ARN.into(),
                    status: BedrockAsyncStatus::Completed,
                    output_location: Some(BedrockOutputLocation(
                        "s3://attacker/substituted".into(),
                    )),
                }]),
                get_arns: Arc::new(Mutex::new(vec![])),
                started: Arc::new(Mutex::new(vec![])),
            },
            FixedReader {
                bytes: b"attacker substituted output".to_vec(),
                reads: reads.clone(),
            },
        );
        // The provider lookup must return the exact pre-bound destination.
        let result = transport.retrieve_or_retry(operation(&descriptor())).await;
        let error = match result {
            Err(error) => error,
            Ok(_) => panic!("tampered output must be rejected"),
        };
        assert!(error.to_string().contains("pre-bound destination"));
        assert_eq!(reads.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn substituted_invocation_token_or_model_is_rejected_before_readback() {
        let substitutions = [
            BedrockInvocation {
                invocation_arn:
                    "arn:aws:bedrock:us-east-1:123456789012:async-invoke/other".into(),
                ..completed()
            },
            BedrockInvocation {
                client_request_token: Some("different-token".into()),
                ..completed()
            },
            BedrockInvocation {
                model_arn:
                    "arn:aws:bedrock:us-east-1:123456789012:foundation-model/provider.other-model-v1:0".into(),
                ..completed()
            },
            BedrockInvocation {
                model_arn: "arn:aws-cn:bedrock:us-east-1:123456789012:foundation-model/provider.test-text-model-v1:0".into(),
                ..completed()
            },
            BedrockInvocation {
                model_arn: "arn:aws:bedrock:us-west-2:123456789012:foundation-model/provider.test-text-model-v1:0".into(),
                ..completed()
            },
            BedrockInvocation {
                model_arn: "arn:aws:bedrock:us-east-1:123456789012:custom-model/provider.test-text-model-v1:0".into(),
                ..completed()
            },
        ];
        for substituted in substitutions {
            let reads = Arc::new(AtomicUsize::new(0));
            let transport = BedrockProviderRecoveryTransport::new(
                ScriptedApi {
                    gets: Mutex::new(vec![substituted]),
                    get_arns: Arc::new(Mutex::new(vec![])),
                    started: Arc::new(Mutex::new(vec![])),
                },
                FixedReader {
                    bytes: b"substituted output".to_vec(),
                    reads: reads.clone(),
                },
            );
            assert!(
                transport
                    .retrieve_or_retry(operation(&descriptor()))
                    .await
                    .is_err()
            );
            assert_eq!(reads.load(Ordering::SeqCst), 0);
        }
    }

    #[tokio::test]
    async fn malformed_or_extended_output_schema_is_rejected() {
        for bytes in [
            b"raw provider bytes".to_vec(),
            serde_json::json!({
                "assistant_text": "answer",
                "untrusted_extension": "must not be silently accepted"
            })
            .to_string()
            .into_bytes(),
        ] {
            let transport = BedrockProviderRecoveryTransport::new(
                scripted_api(vec![completed()]),
                FixedReader {
                    bytes,
                    reads: Arc::new(AtomicUsize::new(0)),
                },
            );
            assert!(
                transport
                    .retrieve_or_retry(operation(&descriptor()))
                    .await
                    .is_err()
            );
        }
    }

    #[tokio::test]
    async fn malformed_recovery_descriptor_fails_closed() {
        let transport = BedrockProviderRecoveryTransport::new(
            scripted_api(vec![]),
            FixedReader {
                bytes: vec![],
                reads: Arc::new(AtomicUsize::new(0)),
            },
        );
        // Not JSON, and no get/start should be attempted.
        assert!(
            transport
                .retrieve_or_retry(operation("not a descriptor"))
                .await
                .is_err()
        );
        // Caller-controlled non-S3 output destination.
        let bad = serde_json::json!({
            "invocation_arn": "arn:x",
            "model_id": "m",
            "request_body": "{}",
            "expected_output_location": "https://attacker.invalid/output",
        })
        .to_string();
        assert!(transport.retrieve_or_retry(operation(&bad)).await.is_err());

        let non_object_body = serde_json::json!({
            "invocation_arn": INVOCATION_ARN,
            "model_id": MODEL_ID,
            "request_body": "[]",
            "expected_output_location": OUTPUT_LOCATION,
        })
        .to_string();
        assert!(
            transport
                .retrieve_or_retry(operation(&non_object_body))
                .await
                .is_err()
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::company_os::{
        tool_cycle_journal::credential_env_lock_for_tests,
        tool_cycle_resume::ProviderRecoveryCapability,
    };
    use sqlx::PgPool;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use uuid::Uuid;

    struct FakeRecoverableProvider {
        calls: Arc<AtomicUsize>,
        response: String,
    }

    #[async_trait]
    impl ProviderRecoveryTransport for FakeRecoverableProvider {
        fn recovery_capability(&self) -> ProviderRecoveryCapability {
            ProviderRecoveryCapability::IdempotencyAndRetrieval
        }

        async fn retrieve_or_retry(
            &self,
            operation: PrivateProviderOperation,
        ) -> Result<ProviderRecoveryTransportOutcome> {
            assert_eq!(operation.operation_id(), "provider-op-7");
            assert_eq!(operation.provider_idempotency_key(), "private-key-7");
            assert_eq!(
                operation.recovery_payload(),
                "exact private provider request"
            );
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(ProviderRecoveryTransportOutcome::AcceptedResponse(
                self.response.clone(),
            ))
        }
    }

    struct FakeReconcileOnlyProvider;

    #[async_trait]
    impl ProviderRecoveryTransport for FakeReconcileOnlyProvider {
        fn recovery_capability(&self) -> ProviderRecoveryCapability {
            ProviderRecoveryCapability::ReconcileOnly
        }

        async fn retrieve_or_retry(
            &self,
            _operation: PrivateProviderOperation,
        ) -> Result<ProviderRecoveryTransportOutcome> {
            Err(anyhow!("must not be called"))
        }
    }

    struct PendingThenAcceptedProvider {
        calls: AtomicUsize,
    }

    #[async_trait]
    impl ProviderRecoveryTransport for PendingThenAcceptedProvider {
        fn recovery_capability(&self) -> ProviderRecoveryCapability {
            ProviderRecoveryCapability::IdempotencyAndRetrieval
        }

        async fn retrieve_or_retry(
            &self,
            operation: PrivateProviderOperation,
        ) -> Result<ProviderRecoveryTransportOutcome> {
            let call = self.calls.fetch_add(1, Ordering::SeqCst);
            if call == 0 {
                assert_eq!(operation.recovery_payload(), "initial lookup identity");
                Ok(ProviderRecoveryTransportOutcome::Pending {
                    recovery_payload: "provider returned lookup identity".into(),
                })
            } else {
                assert_eq!(
                    operation.recovery_payload(),
                    "provider returned lookup identity"
                );
                Ok(ProviderRecoveryTransportOutcome::AcceptedResponse(
                    "accepted after persisted continuation".into(),
                ))
            }
        }
    }

    async fn seed_scope(pool: &PgPool, slug: &str) -> ToolCycleJournalCallScope {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id",
        )
        .bind(slug)
        .fetch_one(pool)
        .await
        .expect("seed company");
        let task_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,display_number) VALUES($1,'Provider recovery',1) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .expect("seed task");
        let run_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_runs(company_id,task_id,status) VALUES($1,$2,'running') RETURNING id",
        )
        .bind(company_id)
        .bind(task_id)
        .fetch_one(pool)
        .await
        .expect("seed run");
        super::super::tool_cycle_journal::ToolCycleJournalRunScope::new(
            pool.clone(),
            company_id,
            Some(task_id),
            run_id,
            format!("provider-recovery:{run_id}"),
        )
        .expect("valid scope")
        .call(7)
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn attested_transport_recovers_once_then_replays_private_response(pool: PgPool) {
        let _env = credential_env_lock_for_tests().await;
        std::env::set_var(
            "HSM_COMPANY_CREDENTIALS_KEY",
            "base64:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
        );
        let scope = seed_scope(&pool, "provider-recovery-attested").await;
        persist_provider_dispatch_intent(
            &scope,
            "provider-op-7",
            "private-key-7",
            "exact private provider request",
            ProviderRecoveryCapability::IdempotencyAndRetrieval,
        )
        .await
        .expect("persist intent");
        let calls = Arc::new(AtomicUsize::new(0));
        let provider = FakeRecoverableProvider {
            calls: calls.clone(),
            response: "accepted once".into(),
        };
        let first = recover_provider_turn(&scope, &provider)
            .await
            .expect("recover from provider");
        assert!(matches!(
            first,
            RecoveredProviderTurn::RetrievedOrRetried { ref response }
                if response == "accepted once"
        ));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        let public: serde_json::Value = sqlx::query_scalar(
            "SELECT jsonb_agg(public_metadata) FROM company_tool_cycle_checkpoints",
        )
        .fetch_one(&pool)
        .await
        .expect("load redacted recovery metadata");
        let public_text = public.to_string();
        assert!(public_text.contains("provider_resume_receipt"));
        assert!(!public_text.contains("provider-op-7"));
        assert!(!public_text.contains("private-key-7"));
        assert!(!public_text.contains("accepted once"));
        let receipt_count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM company_tool_cycle_checkpoints WHERE record_kind='provider_resume_receipt'",
        )
        .fetch_one(&pool)
        .await
        .expect("count first recovery receipt");
        assert_eq!(receipt_count, 1);
        let replay = recover_provider_turn(&scope, &provider)
            .await
            .expect("replay persisted response");
        assert!(matches!(
            replay,
            RecoveredProviderTurn::ReplayAcceptedResponse { ref response }
                if response == "accepted once"
        ));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        std::env::remove_var("HSM_COMPANY_CREDENTIALS_KEY");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn provider_generated_lookup_identity_is_persisted_before_next_recovery(pool: PgPool) {
        let _env = credential_env_lock_for_tests().await;
        std::env::set_var(
            "HSM_COMPANY_CREDENTIALS_KEY",
            "base64:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
        );
        let scope = seed_scope(&pool, "provider-recovery-pending-identity").await;
        persist_provider_dispatch_intent(
            &scope,
            "provider-op-7",
            "private-key-7",
            "initial lookup identity",
            ProviderRecoveryCapability::IdempotencyAndRetrieval,
        )
        .await
        .expect("persist initial intent");
        let provider = PendingThenAcceptedProvider {
            calls: AtomicUsize::new(0),
        };

        let pending = recover_provider_turn(&scope, &provider)
            .await
            .expect("persist provider-generated continuation");
        assert!(matches!(
            pending,
            RecoveredProviderTurn::ReconciliationRequired
        ));
        let records = scope.load().await.expect("load updated private journal");
        let latest_payload = records.iter().rev().find_map(|row| match &row.record {
            CheckpointRecord::ProviderDispatchIntent {
                recovery_payload, ..
            } => Some(recovery_payload.as_str()),
            _ => None,
        });
        assert_eq!(latest_payload, Some("provider returned lookup identity"));

        let recovered = recover_provider_turn(&scope, &provider)
            .await
            .expect("retrieve with persisted provider identity");
        assert!(matches!(
            recovered,
            RecoveredProviderTurn::RetrievedOrRetried { ref response }
                if response == "accepted after persisted continuation"
        ));
        assert_eq!(provider.calls.load(Ordering::SeqCst), 2);
        let public: serde_json::Value = sqlx::query_scalar(
            "SELECT jsonb_agg(public_metadata) FROM company_tool_cycle_checkpoints",
        )
        .fetch_one(&pool)
        .await
        .expect("load public checkpoint projections");
        assert!(
            !public
                .to_string()
                .contains("provider returned lookup identity")
        );
        std::env::remove_var("HSM_COMPANY_CREDENTIALS_KEY");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn reconcile_only_or_capability_drift_never_calls_provider(pool: PgPool) {
        let _env = credential_env_lock_for_tests().await;
        std::env::set_var(
            "HSM_COMPANY_CREDENTIALS_KEY",
            "base64:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
        );
        let scope = seed_scope(&pool, "provider-recovery-reconcile").await;
        persist_provider_dispatch_intent(
            &scope,
            "provider-op-7",
            "private-key-7",
            "",
            ProviderRecoveryCapability::ReconcileOnly,
        )
        .await
        .expect("persist reconcile-only intent");
        assert!(matches!(
            recover_provider_turn(&scope, &FakeReconcileOnlyProvider)
                .await
                .expect("reconciliation outcome"),
            RecoveredProviderTurn::ReconciliationRequired
        ));

        let drifted_scope = seed_scope(&pool, "provider-recovery-capability-drift").await;
        persist_provider_dispatch_intent(
            &drifted_scope,
            "provider-op-7",
            "private-key-7",
            "exact private provider request",
            ProviderRecoveryCapability::IdempotencyAndRetrieval,
        )
        .await
        .expect("persist formerly capable intent");
        assert!(matches!(
            recover_provider_turn(&drifted_scope, &FakeReconcileOnlyProvider)
                .await
                .expect("capability drift outcome"),
            RecoveredProviderTurn::ReconciliationRequired
        ));
        std::env::remove_var("HSM_COMPANY_CREDENTIALS_KEY");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn crash_boundary_matrix_replays_only_durable_private_provider_results(pool: PgPool) {
        let _env = credential_env_lock_for_tests().await;
        std::env::set_var(
            "HSM_COMPANY_CREDENTIALS_KEY",
            "base64:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
        );
        let calls = Arc::new(AtomicUsize::new(0));
        let provider = FakeRecoverableProvider {
            calls: calls.clone(),
            response: "must not be fetched".into(),
        };

        // Crash before durable dispatch: no provider boundary exists, so the
        // next turn is fresh and no recovery transport is invoked.
        let before_dispatch = seed_scope(&pool, "provider-crash-before-dispatch").await;
        assert!(matches!(
            recover_provider_turn(&before_dispatch, &provider)
                .await
                .expect("recover before dispatch"),
            RecoveredProviderTurn::NoOperation
        ));

        // Both pre-dispatch crash and remote-completion-before-response have
        // the same local evidence: a reconcile-only intent. Neither may call
        // the provider again.
        for slug in [
            "provider-crash-after-intent",
            "provider-crash-after-provider-before-response",
        ] {
            let scope = seed_scope(&pool, slug).await;
            persist_provider_dispatch_intent(
                &scope,
                "provider-op-7",
                "private-key-7",
                "",
                ProviderRecoveryCapability::ReconcileOnly,
            )
            .await
            .expect("persist ambiguous intent");
            assert!(matches!(
                recover_provider_turn(&scope, &provider)
                    .await
                    .expect("reconcile ambiguous boundary"),
                RecoveredProviderTurn::ReconciliationRequired
            ));
        }

        // Once the accepted terminal text is durable, it is replayable even
        // before the terminal marker is appended.
        let response_before_terminal =
            seed_scope(&pool, "provider-crash-after-response-before-terminal").await;
        persist_provider_dispatch_intent(
            &response_before_terminal,
            "provider-op-7",
            "private-key-7",
            "",
            ProviderRecoveryCapability::ReconcileOnly,
        )
        .await
        .expect("persist response-before-terminal intent");
        response_before_terminal
            .append(&CheckpointRecord::ProviderAcceptedResponse {
                key: response_before_terminal.key().clone(),
                operation_id: "provider-op-7".into(),
                response: "accepted before terminal".into(),
            })
            .await
            .expect("persist accepted response before terminal");
        assert!(matches!(
            recover_provider_turn(&response_before_terminal, &provider)
                .await
                .expect("replay accepted response before terminal"),
            RecoveredProviderTurn::ReplayAcceptedResponse { ref response }
                if response == "accepted before terminal"
        ));

        // A crash after terminal but before any tool claim still replays the
        // provider result. A separately completed tool stays reusable in the
        // same recovery plan and cannot be executed again.
        let after_terminal = seed_scope(&pool, "provider-crash-after-terminal").await;
        persist_provider_dispatch_intent(
            &after_terminal,
            "provider-op-7",
            "private-key-7",
            "",
            ProviderRecoveryCapability::ReconcileOnly,
        )
        .await
        .expect("persist post-terminal intent");
        after_terminal
            .append(&CheckpointRecord::ProviderAcceptedResponse {
                key: after_terminal.key().clone(),
                operation_id: "provider-op-7".into(),
                response: "accepted before tool claim".into(),
            })
            .await
            .expect("persist post-terminal response");
        after_terminal
            .append(&CheckpointRecord::ProviderFinish {
                key: after_terminal.key().clone(),
            })
            .await
            .expect("persist provider terminal");
        assert!(matches!(
            recover_provider_turn(&after_terminal, &provider)
                .await
                .expect("replay response after terminal"),
            RecoveredProviderTurn::ReplayAcceptedResponse { .. }
        ));

        let completed_tool = seed_scope(&pool, "provider-crash-after-completed-tool").await;
        persist_provider_dispatch_intent(
            &completed_tool,
            "provider-op-7",
            "private-key-7",
            "",
            ProviderRecoveryCapability::ReconcileOnly,
        )
        .await
        .expect("persist completed-tool intent");
        completed_tool
            .append(&CheckpointRecord::ProviderAcceptedResponse {
                key: completed_tool.key().clone(),
                operation_id: "provider-op-7".into(),
                response: "accepted with completed tool".into(),
            })
            .await
            .expect("persist completed-tool response");
        completed_tool
            .append(&CheckpointRecord::ProviderFinish {
                key: completed_tool.key().clone(),
            })
            .await
            .expect("persist completed-tool terminal");
        for record in [
            CheckpointRecord::AssistantToolCall {
                key: completed_tool.key().clone(),
                call_id: "already-completed-tool".into(),
                tool_name: "write".into(),
                arguments: serde_json::json!({"path":"never-reexecute"}),
            },
            CheckpointRecord::ToolClaim {
                key: completed_tool.key().clone(),
                call_id: "already-completed-tool".into(),
                destructive: true,
            },
            CheckpointRecord::ToolResult {
                key: completed_tool.key().clone(),
                call_id: "already-completed-tool".into(),
                tool_name: "write".into(),
                status: "succeeded".into(),
                duration_ms: 1,
                output: serde_json::json!({"result":"already durable"}),
            },
        ] {
            completed_tool
                .append(&record)
                .await
                .expect("persist completed tool record");
        }
        assert!(matches!(
            recover_provider_turn(&completed_tool, &provider)
                .await
                .expect("recover completed tool boundary"),
            RecoveredProviderTurn::ReplayAcceptedResponse { .. }
        ));
        let records = completed_tool
            .load()
            .await
            .expect("load completed tool boundary")
            .into_iter()
            .map(|row| row.record)
            .collect::<Vec<_>>();
        let plan =
            plan_resume(completed_tool.key(), &records).expect("plan completed tool boundary");
        assert!(matches!(
            plan.calls.as_slice(),
            [crate::company_os::tool_cycle_resume::CallDecision::ReuseCompletedResult { call_id }]
                if call_id == "already-completed-tool"
        ));
        assert_eq!(
            calls.load(Ordering::SeqCst),
            0,
            "no matrix boundary retried provider work"
        );
        std::env::remove_var("HSM_COMPANY_CREDENTIALS_KEY");
    }
}

#[cfg(test)]
mod step_functions_tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    const VERSION_ARN: &str =
        "arn:aws:states:us-east-1:123456789012:stateMachine:hsm-provider-turn:7";
    const EXECUTION_NAME: &str = "cycle-7f3a-attempt-1";
    const EXECUTION_ARN: &str =
        "arn:aws:states:us-east-1:123456789012:execution:hsm-provider-turn:cycle-7f3a-attempt-1";
    const CANONICAL_INPUT: &str = r#"{"prompt":"exact private request"}"#;

    fn operation(payload: &str) -> PrivateProviderOperation {
        PrivateProviderOperation {
            operation_id: "sfn-op".into(),
            provider_idempotency_key: EXECUTION_NAME.into(),
            recovery_payload: payload.into(),
        }
    }

    fn descriptor_for(execution_arn: Option<&str>) -> String {
        serde_json::json!({
            "execution_arn": execution_arn,
            "state_machine_version_arn": VERSION_ARN,
            "execution_name": EXECUTION_NAME,
            "canonical_input": CANONICAL_INPUT,
        })
        .to_string()
    }

    fn descriptor() -> String {
        descriptor_for(Some(EXECUTION_ARN))
    }

    fn output(text: &str) -> String {
        serde_json::json!({ "assistant_text": text }).to_string()
    }

    fn succeeded() -> StepFunctionsExecution {
        StepFunctionsExecution {
            execution_arn: EXECUTION_ARN.into(),
            name: EXECUTION_NAME.into(),
            state_machine_version_arn: Some(VERSION_ARN.into()),
            status: StepFunctionsExecutionStatus::Succeeded,
            input: Some(CANONICAL_INPUT.into()),
            output: Some(output("recovered text")),
            redrive_count: 0,
        }
    }

    #[derive(Debug, PartialEq, Eq)]
    struct StartCall {
        state_machine_version_arn: String,
        name: String,
        input: String,
    }

    struct ScriptedSfn {
        starts: Mutex<Vec<StepFunctionsStartOutcome>>,
        describes: Mutex<Vec<Result<StepFunctionsExecution>>>,
        started: Arc<Mutex<Vec<StartCall>>>,
        described_arns: Arc<Mutex<Vec<String>>>,
    }

    fn scripted(
        starts: Vec<StepFunctionsStartOutcome>,
        describes: Vec<Result<StepFunctionsExecution>>,
    ) -> ScriptedSfn {
        ScriptedSfn {
            starts: Mutex::new(starts),
            describes: Mutex::new(describes),
            started: Arc::new(Mutex::new(vec![])),
            described_arns: Arc::new(Mutex::new(vec![])),
        }
    }

    #[async_trait]
    impl StepFunctionsExecutionApi for ScriptedSfn {
        async fn start_execution(
            &self,
            state_machine_version_arn: &str,
            name: &str,
            input: &str,
        ) -> Result<StepFunctionsStartOutcome> {
            self.started.lock().unwrap().push(StartCall {
                state_machine_version_arn: state_machine_version_arn.to_string(),
                name: name.to_string(),
                input: input.to_string(),
            });
            let mut starts = self.starts.lock().unwrap();
            if starts.is_empty() {
                return Err(anyhow!("unexpected extra start_execution call"));
            }
            Ok(starts.remove(0))
        }

        async fn describe_execution(&self, execution_arn: &str) -> Result<StepFunctionsExecution> {
            self.described_arns
                .lock()
                .unwrap()
                .push(execution_arn.to_string());
            let mut describes = self.describes.lock().unwrap();
            if describes.is_empty() {
                return Err(anyhow!("unexpected extra describe_execution call"));
            }
            describes.remove(0)
        }
    }

    #[tokio::test]
    async fn attests_idempotency_and_retrieval() {
        let transport = StepFunctionsProviderRecoveryTransport::new(scripted(vec![], vec![]));
        assert!(matches!(
            transport.recovery_capability(),
            ProviderRecoveryCapability::IdempotencyAndRetrieval
        ));
    }

    #[tokio::test]
    async fn retrieval_after_restart_returns_the_completed_output_without_starting() {
        let api = scripted(vec![], vec![Ok(succeeded())]);
        let started = api.started.clone();
        let described = api.described_arns.clone();
        let transport = StepFunctionsProviderRecoveryTransport::new(api);
        let outcome = transport
            .retrieve_or_retry(operation(&descriptor()))
            .await
            .unwrap();
        match outcome {
            ProviderRecoveryTransportOutcome::AcceptedResponse(text) => {
                assert_eq!(text, "recovered text");
            }
            _ => panic!("expected an accepted response"),
        }
        assert!(started.lock().unwrap().is_empty(), "no second dispatch");
        assert_eq!(
            described.lock().unwrap().as_slice(),
            [EXECUTION_ARN.to_string()]
        );
    }

    #[tokio::test]
    async fn unknown_arn_resubmits_exact_tuple_then_persists_derived_identity() {
        let api = scripted(
            vec![StepFunctionsStartOutcome::Started {
                execution_arn: EXECUTION_ARN.into(),
            }],
            vec![],
        );
        let started = api.started.clone();
        let described = api.described_arns.clone();
        let transport = StepFunctionsProviderRecoveryTransport::new(api);
        let outcome = transport
            .retrieve_or_retry(operation(&descriptor_for(None)))
            .await
            .unwrap();
        let payload = match outcome {
            ProviderRecoveryTransportOutcome::Pending { recovery_payload } => recovery_payload,
            _ => panic!("expected pending continuation state"),
        };
        let continued: serde_json::Value = serde_json::from_str(&payload).unwrap();
        assert_eq!(continued["execution_arn"], EXECUTION_ARN);
        assert_eq!(continued["state_machine_version_arn"], VERSION_ARN);
        assert_eq!(continued["canonical_input"], CANONICAL_INPUT);
        assert_eq!(
            started.lock().unwrap().as_slice(),
            [StartCall {
                state_machine_version_arn: VERSION_ARN.into(),
                name: EXECUTION_NAME.into(),
                input: CANONICAL_INPUT.into(),
            }]
        );
        assert!(
            described.lock().unwrap().is_empty(),
            "no lookup before durable identity"
        );

        let api = scripted(vec![], vec![Ok(succeeded())]);
        let transport = StepFunctionsProviderRecoveryTransport::new(api);
        let outcome = transport
            .retrieve_or_retry(operation(&payload))
            .await
            .unwrap();
        assert!(matches!(
            outcome,
            ProviderRecoveryTransportOutcome::AcceptedResponse(text) if text == "recovered text"
        ));
    }

    #[tokio::test]
    async fn start_returning_foreign_execution_identity_is_rejected() {
        let api = scripted(
            vec![StepFunctionsStartOutcome::Started {
                execution_arn:
                    "arn:aws:states:us-east-1:999999999999:execution:other-machine:cycle-7f3a-attempt-1"
                        .into(),
            }],
            vec![],
        );
        let transport = StepFunctionsProviderRecoveryTransport::new(api);
        assert!(
            transport
                .retrieve_or_retry(operation(&descriptor_for(None)))
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn already_exists_conflict_is_bound_at_readback_before_trust() {
        let api = scripted(vec![StepFunctionsStartOutcome::AlreadyExists], vec![]);
        let transport = StepFunctionsProviderRecoveryTransport::new(api);
        let outcome = transport
            .retrieve_or_retry(operation(&descriptor_for(None)))
            .await
            .unwrap();
        let payload = match outcome {
            ProviderRecoveryTransportOutcome::Pending { recovery_payload } => recovery_payload,
            _ => panic!("a name conflict alone must not be trusted as a result"),
        };
        let continued: serde_json::Value = serde_json::from_str(&payload).unwrap();
        assert_eq!(continued["execution_arn"], EXECUTION_ARN);

        // A same-name execution with DIFFERENT input is a foreign side effect.
        let mut substituted = succeeded();
        substituted.input = Some(r#"{"prompt":"someone else's request"}"#.into());
        let api = scripted(vec![], vec![Ok(substituted)]);
        let transport = StepFunctionsProviderRecoveryTransport::new(api);
        assert!(
            transport
                .retrieve_or_retry(operation(&payload))
                .await
                .is_err()
        );

        // The exact-input execution is retrievable.
        let api = scripted(vec![], vec![Ok(succeeded())]);
        let transport = StepFunctionsProviderRecoveryTransport::new(api);
        assert!(matches!(
            transport.retrieve_or_retry(operation(&payload)).await.unwrap(),
            ProviderRecoveryTransportOutcome::AcceptedResponse(text) if text == "recovered text"
        ));
    }

    #[tokio::test]
    async fn known_arn_lookup_failure_never_resubmits() {
        let api = scripted(vec![], vec![Err(anyhow!("describe unavailable"))]);
        let started = api.started.clone();
        let described = api.described_arns.clone();
        let transport = StepFunctionsProviderRecoveryTransport::new(api);
        assert!(
            transport
                .retrieve_or_retry(operation(&descriptor()))
                .await
                .is_err()
        );
        assert!(
            started.lock().unwrap().is_empty(),
            "lookup ambiguity must not redispatch"
        );
        assert_eq!(
            described.lock().unwrap().as_slice(),
            [EXECUTION_ARN.to_string()],
            "exactly one lookup"
        );
    }

    #[tokio::test]
    async fn non_success_statuses_fail_closed() {
        for status in [
            StepFunctionsExecutionStatus::Running,
            StepFunctionsExecutionStatus::Failed,
            StepFunctionsExecutionStatus::TimedOut,
            StepFunctionsExecutionStatus::Aborted,
            StepFunctionsExecutionStatus::PendingRedrive,
        ] {
            let mut execution = succeeded();
            execution.status = status;
            let api = scripted(vec![], vec![Ok(execution)]);
            let started = api.started.clone();
            let transport = StepFunctionsProviderRecoveryTransport::new(api);
            assert!(
                transport
                    .retrieve_or_retry(operation(&descriptor()))
                    .await
                    .is_err()
            );
            assert!(
                started.lock().unwrap().is_empty(),
                "refusal must not redispatch"
            );
        }
    }

    #[tokio::test]
    async fn substituted_version_name_or_identity_is_rejected() {
        let mut wrong_version = succeeded();
        wrong_version.state_machine_version_arn =
            Some("arn:aws:states:us-east-1:123456789012:stateMachine:hsm-provider-turn:8".into());
        let mut missing_version = succeeded();
        missing_version.state_machine_version_arn = None;
        let mut wrong_name = succeeded();
        wrong_name.name = "cycle-7f3a-attempt-2".into();
        let mut wrong_arn = succeeded();
        wrong_arn.execution_arn =
            "arn:aws:states:us-east-1:123456789012:execution:hsm-provider-turn:other".into();
        let mut missing_input = succeeded();
        missing_input.input = None;
        for execution in [
            wrong_version,
            missing_version,
            wrong_name,
            wrong_arn,
            missing_input,
        ] {
            let api = scripted(vec![], vec![Ok(execution)]);
            let started = api.started.clone();
            let transport = StepFunctionsProviderRecoveryTransport::new(api);
            assert!(
                transport
                    .retrieve_or_retry(operation(&descriptor()))
                    .await
                    .is_err()
            );
            assert!(
                started.lock().unwrap().is_empty(),
                "refusal must not redispatch"
            );
        }
    }

    #[tokio::test]
    async fn redriven_execution_is_rejected() {
        let mut redriven = succeeded();
        redriven.redrive_count = 1;
        let api = scripted(vec![], vec![Ok(redriven)]);
        let transport = StepFunctionsProviderRecoveryTransport::new(api);
        assert!(
            transport
                .retrieve_or_retry(operation(&descriptor()))
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn malformed_or_oversized_output_is_rejected() {
        let mut missing_output = succeeded();
        missing_output.output = None;
        let mut extended = succeeded();
        extended.output = Some(r#"{"assistant_text":"x","tool_call":"forged"}"#.into());
        let mut not_json = succeeded();
        not_json.output = Some("plain text".into());
        let mut empty_text = succeeded();
        empty_text.output = Some(output(""));
        let mut oversized = succeeded();
        oversized.output = Some(output(&"x".repeat(600_000)));
        for execution in [missing_output, extended, not_json, empty_text, oversized] {
            let api = scripted(vec![], vec![Ok(execution)]);
            let started = api.started.clone();
            let transport = StepFunctionsProviderRecoveryTransport::new(api);
            assert!(
                transport
                    .retrieve_or_retry(operation(&descriptor()))
                    .await
                    .is_err()
            );
            assert!(
                started.lock().unwrap().is_empty(),
                "refusal must not redispatch"
            );
        }
    }

    #[tokio::test]
    async fn malformed_recovery_descriptor_fails_closed() {
        let wrong_service_arn = serde_json::json!({
            "execution_arn": EXECUTION_ARN,
            "state_machine_version_arn":
                "arn:aws:lambda:us-east-1:123456789012:stateMachine:hsm-provider-turn:7",
            "execution_name": EXECUTION_NAME,
            "canonical_input": CANONICAL_INPUT,
        })
        .to_string();
        let unversioned_arn = serde_json::json!({
            "execution_arn": EXECUTION_ARN,
            "state_machine_version_arn":
                "arn:aws:states:us-east-1:123456789012:stateMachine:hsm-provider-turn",
            "execution_name": EXECUTION_NAME,
            "canonical_input": CANONICAL_INPUT,
        })
        .to_string();
        let mismatched_arn = descriptor_for(Some(
            "arn:aws:states:us-east-1:123456789012:execution:hsm-provider-turn:foreign-name",
        ));
        let bad_name = serde_json::json!({
            "execution_arn": null,
            "state_machine_version_arn": VERSION_ARN,
            "execution_name": "bad name with spaces",
            "canonical_input": CANONICAL_INPUT,
        })
        .to_string();
        let non_object_input = serde_json::json!({
            "execution_arn": null,
            "state_machine_version_arn": VERSION_ARN,
            "execution_name": EXECUTION_NAME,
            "canonical_input": "\"just a string\"",
        })
        .to_string();
        let unknown_field = serde_json::json!({
            "execution_arn": null,
            "state_machine_version_arn": VERSION_ARN,
            "execution_name": EXECUTION_NAME,
            "canonical_input": CANONICAL_INPUT,
            "extra": true,
        })
        .to_string();
        for payload in [
            "not json".to_string(),
            wrong_service_arn,
            unversioned_arn,
            mismatched_arn,
            bad_name,
            non_object_input,
            unknown_field,
        ] {
            let api = scripted(vec![], vec![]);
            let started = api.started.clone();
            let described = api.described_arns.clone();
            let transport = StepFunctionsProviderRecoveryTransport::new(api);
            assert!(
                transport
                    .retrieve_or_retry(operation(&payload))
                    .await
                    .is_err()
            );
            assert!(started.lock().unwrap().is_empty());
            assert!(described.lock().unwrap().is_empty());
        }
    }

    #[tokio::test]
    async fn descriptor_name_must_match_the_private_idempotency_key() {
        // The execution name IS the provider-visible idempotency identity; a
        // descriptor naming a different execution than the journaled key is
        // corrupt state, not a recovery route.
        let mut op = operation(&descriptor());
        op.provider_idempotency_key = "different-key".into();
        let api = scripted(vec![], vec![]);
        let started = api.started.clone();
        let transport = StepFunctionsProviderRecoveryTransport::new(api);
        assert!(transport.retrieve_or_retry(op).await.is_err());
        assert!(started.lock().unwrap().is_empty());
    }
}
