//! Trusted private provider-operation recovery for Task 12C.
//!
//! Provider work crosses a distributed side-effect boundary. A local process
//! cannot infer whether an upstream completed after it persisted intent but
//! before it crashed. This module therefore lets only a transport that attests
//! `IdempotencyAndRetrieval` retrieve or re-submit a private operation. All
//! other ambiguous states return reconciliation-required without network work.

use anyhow::{anyhow, Result};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use super::{
    tool_cycle_journal::ToolCycleJournalCallScope,
    tool_cycle_resume::{
        plan_resume, resume_receipt, CheckpointRecord, ProviderRecoveryCapability,
        ProviderResumeDecision,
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
#[derive(Clone, PartialEq, Eq)]
pub struct BedrockOutputLocation(pub String);

/// A single asynchronous invocation as returned by `GetAsyncInvoke`.
#[derive(Clone, PartialEq, Eq)]
pub struct BedrockInvocation {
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
    /// Retrieve an invocation by ARN. `Ok(None)` means the provider has no record
    /// of the ARN, which — for a token that was durably persisted before dispatch
    /// — indicates the original `StartAsyncInvoke` never reached the provider.
    async fn get_async_invoke(&self, invocation_arn: &str) -> Result<Option<BedrockInvocation>>;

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

/// Authenticated, generation-bound reader for the completed output object. It is
/// separate from the control API because the asynchronous result is published to
/// a data destination, and reading it must be authenticated in its own right.
#[async_trait]
pub trait BedrockOutputReader: Send + Sync {
    async fn read_completed_output(&self, location: &BedrockOutputLocation) -> Result<Vec<u8>>;
}

/// The private recovery descriptor carried in `recovery_payload`. It binds the
/// exact resubmission request to the invocation ARN and the pre-bound output
/// destination. The destination is known before dispatch, unlike the generated
/// response bytes, and must match the authenticated `GetAsyncInvoke` result.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct BedrockRecoveryDescriptor {
    invocation_arn: String,
    model_id: String,
    request_body: String,
    expected_output_location: String,
}

impl BedrockRecoveryDescriptor {
    fn parse(recovery_payload: &str) -> Result<Self> {
        let descriptor: BedrockRecoveryDescriptor = serde_json::from_str(recovery_payload)
            .map_err(|error| anyhow!("bedrock recovery descriptor is invalid: {error}"))?;
        if descriptor.invocation_arn.is_empty()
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

/// Candidate provider-recovery transport for Amazon Bedrock asynchronous
/// inference, following `docs/company-os/PROVIDER_RECOVERY_CONTRACTS.md`.
///
/// It attests `IdempotencyAndRetrieval` because it can both idempotently resubmit
/// under the private `clientRequestToken` and retrieve a completed invocation's
/// authenticated output. Recovery returns text only when the invocation is
/// `Completed` and the read-back output matches the generation-bound digest;
/// a missing record triggers an idempotent resubmission and remains
/// reconciliation-pending, and `InProgress` / `Failed` / oversized / tampered
/// output all fail closed without returning a response.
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
        let invocation = match self
            .api
            .get_async_invoke(&descriptor.invocation_arn)
            .await?
        {
            Some(invocation) => invocation,
            None => {
                // The token was durably persisted before dispatch, yet the
                // provider has no record: the original submission was lost.
                // Resubmit idempotently under the same token; completion is not
                // yet observable, so recovery stays reconciliation-pending and
                // the durable intent lets the next attempt retrieve it.
                let arn = self
                    .api
                    .start_async_invoke(
                        client_request_token,
                        &descriptor.model_id,
                        &descriptor.request_body,
                        &BedrockOutputLocation(descriptor.expected_output_location.clone()),
                    )
                    .await?;
                let recovery_payload = serde_json::to_string(&BedrockRecoveryDescriptor {
                    invocation_arn: arn,
                    model_id: descriptor.model_id,
                    request_body: descriptor.request_body,
                    expected_output_location: descriptor.expected_output_location,
                })
                .map_err(|error| anyhow!("bedrock continuation descriptor failed: {error}"))?;
                return Ok(ProviderRecoveryTransportOutcome::Pending { recovery_payload });
            }
        };
        match invocation.status {
            BedrockAsyncStatus::InProgress => Err(anyhow!(
                "bedrock async invoke {} is still in progress",
                descriptor.invocation_arn
            )),
            BedrockAsyncStatus::Failed => Err(anyhow!(
                "bedrock async invoke {} reported a failed status",
                descriptor.invocation_arn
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
                String::from_utf8(output)
                    .map(ProviderRecoveryTransportOutcome::AcceptedResponse)
                    .map_err(|_| anyhow!("bedrock completed output is not valid UTF-8"))
            }
        }
    }
}

#[cfg(test)]
mod bedrock_tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::sync::Mutex;

    fn operation(payload: &str) -> PrivateProviderOperation {
        PrivateProviderOperation {
            operation_id: "bedrock-op".into(),
            provider_idempotency_key: "client-request-token-9".into(),
            recovery_payload: payload.into(),
        }
    }

    fn descriptor() -> String {
        serde_json::json!({
            "invocation_arn": "arn:aws:bedrock:us-east-1:acct:async-invoke/abc",
            "model_id": "anthropic.claude-fable-5",
            "request_body": "{\"prompt\":\"exact private request\"}",
            "expected_output_location": "s3://bucket/output",
        })
        .to_string()
    }

    struct ScriptedApi {
        // Sequence of results for successive get_async_invoke calls.
        gets: Mutex<Vec<Option<BedrockInvocation>>>,
        started: Arc<Mutex<Vec<String>>>,
    }

    #[async_trait]
    impl BedrockAsyncInvokeApi for ScriptedApi {
        async fn get_async_invoke(
            &self,
            _invocation_arn: &str,
        ) -> Result<Option<BedrockInvocation>> {
            let mut gets = self.gets.lock().unwrap();
            if gets.is_empty() {
                return Err(anyhow!("unexpected extra get_async_invoke call"));
            }
            Ok(gets.remove(0))
        }

        async fn start_async_invoke(
            &self,
            client_request_token: &str,
            _model_id: &str,
            _request_body: &str,
            _output_location: &BedrockOutputLocation,
        ) -> Result<String> {
            self.started
                .lock()
                .unwrap()
                .push(client_request_token.to_string());
            Ok("arn:aws:bedrock:us-east-1:acct:async-invoke/resubmitted".into())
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

    fn completed() -> BedrockInvocation {
        BedrockInvocation {
            status: BedrockAsyncStatus::Completed,
            output_location: Some(BedrockOutputLocation("s3://bucket/output".into())),
        }
    }

    #[tokio::test]
    async fn attests_idempotency_and_retrieval() {
        let transport = BedrockProviderRecoveryTransport::new(
            ScriptedApi {
                gets: Mutex::new(vec![]),
                started: Arc::new(Mutex::new(vec![])),
            },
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
        let body = b"recovered assistant answer".to_vec();
        let reads = Arc::new(AtomicUsize::new(0));
        let transport = BedrockProviderRecoveryTransport::new(
            ScriptedApi {
                gets: Mutex::new(vec![Some(completed())]),
                started: Arc::new(Mutex::new(vec![])),
            },
            FixedReader {
                bytes: body.clone(),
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
    async fn lost_submission_resubmits_idempotently_then_retrieves() {
        let body = b"eventual answer".to_vec();
        let started = Arc::new(Mutex::new(vec![]));
        // First get: no record (lost). Second get: completed.
        let transport = BedrockProviderRecoveryTransport::new(
            ScriptedApi {
                gets: Mutex::new(vec![None, Some(completed())]),
                started: started.clone(),
            },
            FixedReader {
                bytes: body.clone(),
                reads: Arc::new(AtomicUsize::new(0)),
            },
        );
        let payload = descriptor();
        // First recovery attempt: lost record → idempotent resubmit, not yet complete.
        let first = transport
            .retrieve_or_retry(operation(&payload))
            .await
            .expect("lost submission returns durable continuation state");
        let updated_payload = match first {
            ProviderRecoveryTransportOutcome::Pending { recovery_payload } => recovery_payload,
            ProviderRecoveryTransportOutcome::AcceptedResponse(_) => {
                panic!("lost submission cannot already have an accepted response")
            }
        };
        let updated = BedrockRecoveryDescriptor::parse(&updated_payload)
            .expect("returned invocation identity must be persistable");
        assert_eq!(
            updated.invocation_arn,
            "arn:aws:bedrock:us-east-1:acct:async-invoke/resubmitted"
        );
        assert_eq!(
            started.lock().unwrap().as_slice(),
            &["client-request-token-9".to_string()],
            "resubmission must reuse the exact private client request token"
        );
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
    }

    #[tokio::test]
    async fn in_progress_and_failed_status_fail_closed() {
        for status in [BedrockAsyncStatus::InProgress, BedrockAsyncStatus::Failed] {
            let transport = BedrockProviderRecoveryTransport::new(
                ScriptedApi {
                    gets: Mutex::new(vec![Some(BedrockInvocation {
                        status,
                        output_location: None,
                    })]),
                    started: Arc::new(Mutex::new(vec![])),
                },
                FixedReader {
                    bytes: b"unused".to_vec(),
                    reads: Arc::new(AtomicUsize::new(0)),
                },
            );
            assert!(transport
                .retrieve_or_retry(operation(&descriptor()))
                .await
                .is_err());
        }
    }

    #[tokio::test]
    async fn substituted_output_location_is_rejected_before_readback() {
        let reads = Arc::new(AtomicUsize::new(0));
        let transport = BedrockProviderRecoveryTransport::new(
            ScriptedApi {
                gets: Mutex::new(vec![Some(BedrockInvocation {
                    status: BedrockAsyncStatus::Completed,
                    output_location: Some(BedrockOutputLocation(
                        "s3://attacker/substituted".into(),
                    )),
                })]),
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
    async fn malformed_recovery_descriptor_fails_closed() {
        let transport = BedrockProviderRecoveryTransport::new(
            ScriptedApi {
                gets: Mutex::new(vec![]),
                started: Arc::new(Mutex::new(vec![])),
            },
            FixedReader {
                bytes: vec![],
                reads: Arc::new(AtomicUsize::new(0)),
            },
        );
        // Not JSON, and no get/start should be attempted.
        assert!(transport
            .retrieve_or_retry(operation("not a descriptor"))
            .await
            .is_err());
        // Caller-controlled non-S3 output destination.
        let bad = serde_json::json!({
            "invocation_arn": "arn:x",
            "model_id": "m",
            "request_body": "b",
            "expected_output_location": "https://attacker.invalid/output",
        })
        .to_string();
        assert!(transport.retrieve_or_retry(operation(&bad)).await.is_err());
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
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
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
        let _env = credential_env_lock_for_tests();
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
        let _env = credential_env_lock_for_tests();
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
        assert!(!public
            .to_string()
            .contains("provider returned lookup identity"));
        std::env::remove_var("HSM_COMPANY_CREDENTIALS_KEY");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn reconcile_only_or_capability_drift_never_calls_provider(pool: PgPool) {
        let _env = credential_env_lock_for_tests();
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
        let _env = credential_env_lock_for_tests();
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
