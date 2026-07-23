# Provider crash-recovery contracts

Task 12C permits automatic recovery across an outbound provider boundary only
when the selected provider interface documents both of these properties for
the same operation:

1. A caller-supplied stable token makes a repeated submission non-duplicating.
2. The caller can retrieve the exact operation/result after a worker crash, or
   resubmit the exact encrypted request under that token and retrieve the
   resulting operation.

The private tool-cycle journal persists the operation ID, idempotency key, and
the exact opaque request payload together in encrypted form. The resume planner
will not produce `retrieve_or_retry` for legacy records that lack the payload.
It never gives those values to public run events or Console projections.

## Current production status

Ollama and OpenRouter are `reconcile_only`. They may replay an already
encrypted accepted response, but an intent-only crash must stop for
reconciliation. Neither is approved for automatic retrieval or retry.

## Evaluated candidate: Amazon Bedrock asynchronous inference

The public API documentation currently supplies the two interface primitives
needed for a future, separately configured adapter:

- [`StartAsyncInvoke`](https://docs.aws.amazon.com/bedrock/latest/APIReference/API_runtime_StartAsyncInvoke.html)
  accepts `clientRequestToken`, documented as an idempotency token that ensures
  requests are not duplicated, and returns an `invocationArn`.
- [`GetAsyncInvoke`](https://docs.aws.amazon.com/bedrock/latest/APIReference/API_runtime_GetAsyncInvoke.html)
  retrieves an invocation by ARN and returns the client token, invocation ARN,
  output configuration, and an `InProgress`, `Completed`, or `Failed` status.

The repository contains a non-promoted, trait-backed candidate transport for
this protocol. Its credential-free harness proves exact resubmission of the
token/model/body/output tuple when no provider-generated ARN was durably
recorded, durable persistence of the returned ARN, retrieval-after-restart,
status refusal, strict text-output decoding, and exact matching of the pre-bound
S3 output destination. It does not model `GetAsyncInvoke` returning “missing” as
proof that an earlier request did not execute; once an ARN is known, lookup
failure remains ambiguous and fails closed.

This is not a production approval. The asynchronous API publishes output
through its configured data destination, and a pre-bound S3 URI does not detect
same-key object mutation. An installed adapter must additionally prove
authenticated readback bound to immutable/versioned object evidence before
returning text to a recovered agent. It must use a dedicated credential
boundary, fixed regional endpoint and model policy, bounded encrypted
payload/output handling, and a test harness that demonstrates retry after a
lost `StartAsyncInvoke` response, retrieval after restart, failed status,
same-key object mutation and destination-substitution resistance, tenant
isolation, and public-metadata redaction.

Until that adapter and its evidence exist, no current LLM route may advertise
`idempotency_and_retrieval`.

There is an additional promotion gate for Task 12C: the configured asynchronous
model must be documented to produce the text response consumed by the native
agent loop. The generic API reference describes an opaque JSON `modelInput` and
S3 output destination, but the official AWS code examples currently found for
`StartAsyncInvoke` exercise media generation (for example, Nova Reel video),
not an agent text turn. That is insufficient evidence for a text-provider
promotion. The scaffold therefore remains useful protocol test code but is not
an eligible production Task 12C route until AWS documents and an installed test
proves a fixed text model, response schema, and authenticated output readback.

The candidate also verifies the returned invocation ARN, client request token,
model ARN, and S3 destination before readback. Matching only the S3 URI is not
enough: a substituted control-plane result must fail before any object fetch.

## Evaluated candidate: OpenAI Responses background mode

The official background-mode guide documents asynchronous creation and
authenticated retrieval of a response by its response ID. That satisfies the
retrieval half of the contract after the ID has been durably recorded. The
current official Responses API reference and background-mode guide reviewed for
this task do not document an idempotent create token that lets a caller recover
the response ID when the create request completed but its HTTP response was
lost. Without that first-boundary guarantee, a broker cannot safely resubmit an
ambiguous create, so this route also remains `reconcile_only`.

## Evaluated broker candidate: AWS Step Functions Standard + Bedrock InvokeModel

An AWS-managed Standard workflow is a stronger candidate than calling an
asynchronous model API directly:

- [`StartExecution`](https://docs.aws.amazon.com/step-functions/latest/apireference/API_StartExecution.html)
  is documented as idempotent for a Standard workflow when the execution name
  and input match a running execution. It returns the same response; after the
  execution closes, the name remains reserved for 90 days and a repeated start
  returns `ExecutionAlreadyExists`. Express workflows do not have this property.
- [Standard workflow execution semantics](https://docs.aws.amazon.com/step-functions/latest/dg/choosing-workflow-type.html)
  are documented as exactly once: tasks and states are not run more than once
  unless the state machine explicitly specifies `Retry` behavior. Standard
  execution state is durable and its history remains queryable.
- [`DescribeExecution`](https://docs.aws.amazon.com/step-functions/latest/apireference/API_DescribeExecution.html)
  retrieves the execution input, version ARN, status, and successful JSON
  output. Its results are explicitly eventually consistent, so a recent
  not-found or nonterminal observation is never proof that a start failed.
- The [optimized Step Functions Bedrock integration](https://docs.aws.amazon.com/step-functions/latest/dg/connect-bedrock.html)
  officially documents `bedrock:invokeModel` for text models and gives a direct
  LLM example. A direct bounded JSON result avoids the mutable S3-output problem
  in the asynchronous-inference candidate.

Any implementation must use a version ARN, never an unqualified state machine
or mutable alias; derive and persist a deterministic execution name and exact
canonical input before dispatch; use a Standard workflow with no `Retry` or
operator redrive path; call one fixed text model through the optimized
`bedrock:invokeModel` integration; enforce a strict bounded output schema; and
bind partition, region, account, state-machine version, execution identity, and
tenant. Recovery must treat eventual-consistency gaps as pending/ambiguous and
must never start a differently named execution. A closed-name
`ExecutionAlreadyExists` response is not itself the result: recovery still has
to retrieve and verify the pre-bound execution identity.

### Credential-free contract implementation (non-promoted)

`StepFunctionsProviderRecoveryTransport` in `src/company_os/provider_recovery.rs`
implements this design behind the `StepFunctionsExecutionApi` trait and is
covered by twelve credential-free contract tests. What the contract enforces:

- The execution name IS the provider-visible idempotency identity and must
  equal the journaled private idempotency key; a descriptor naming a different
  execution is corrupt state, not a recovery route.
- With no durably recorded execution identity, recovery resubmits the exact
  version-ARN/name/canonical-input tuple. A `Started` response must return
  exactly the deterministically derived execution ARN; an
  `ExecutionAlreadyExists` conflict records the derived identity as pending
  and is never trusted as a result by itself.
- With a recorded identity, every lookup failure fails closed with zero start
  calls (eventual consistency is ambiguity, not absence). Readback binds the
  execution ARN echo, name, pinned state-machine version ARN, exact canonical
  input string, and a zero redrive count before any output is trusted;
  different input on a same-name execution is rejected as a foreign side
  effect, and any redriven execution is rejected because redrive re-executes
  states.
- Succeeded output must match the strict deny-unknown-fields
  `{"assistant_text": ...}` envelope inside the 512,000-byte bound; `Running`,
  `PendingRedrive`, `Failed`, `TimedOut`, and `Aborted` all fail closed.

This broker remains an evaluated design with a tested local contract, not an
installed provider. The repository still has no credentialed version-pinned
state machine, least-privilege execution role, installed deterministic
execution-ARN harness, lost-response/fast-close test against real AWS, or
verified model-output fixture. The transport is referenced by no runtime
selector, and none may advertise it until those installed gates pass.
