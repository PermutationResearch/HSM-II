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
this protocol. Its credential-free harness proves idempotent resubmission,
durable persistence of the provider-generated replacement invocation ARN,
retrieval-after-restart, status refusal, and exact matching of the pre-bound S3
output destination. It is not a production approval: the asynchronous API
publishes output through its configured data destination, so an installed
adapter must additionally prove authenticated, generation-bound readback of
the completed output object before returning text to a recovered agent. It must
use a dedicated credential boundary, fixed regional endpoint and model policy,
bounded encrypted payload/output handling, and a test harness that demonstrates
retry-after-lost-response, retrieval-after-restart, failed status, object
mutation/substitution resistance, tenant isolation, and public-metadata
redaction.

Until that adapter and its evidence exist, no current LLM route may advertise
`idempotency_and_retrieval`.
