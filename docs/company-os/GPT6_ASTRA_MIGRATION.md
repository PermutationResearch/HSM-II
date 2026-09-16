# GPT-6 Astra Migration

This repository is prepared for an opt-in GPT-6 Astra rollout through the
Responses API. The existing Chat Completions adapter remains available for
providers and local gateways that have not moved to Responses.

## Runtime contract

- Set the model to `gpt-6-astra`.
- Construct `OpenAiResponsesConfig` and use `OpenAiResponsesModel`.
- Keep reasoning enabled. The adapter defaults to `low`; callers can raise it
  with `with_reasoning_effort` for harder work.
- Do not send `temperature`, `top_p`, or `top_logprobs`.
- Send `prompt_cache_options.ttl` as `30m`.
- Preserve the shared provider transport's idempotency and reconciliation
  behavior; the Responses adapter is still `ReconcileOnly` until a provider
  retrieval contract is wired into the runtime.

## Agent instructions

Astra should be given explicit behavioral instructions at the host prompt
boundary:

1. Infer the requested scope and carry authorized work through to completion.
2. Do the reversible and read-only work before asking a question or approval.
3. State that user instructions take precedence over skill or file guidance.
4. Delegate parallelizable work when collaboration tools are available and it
   improves time or quality.
5. Run checks proportionate to the change and avoid redundant broad reruns.
6. Keep messages to other agents and the final response legible.

These instructions belong in the host/system prompt, not in model-specific
tool schemas. They should be composed with the repository's existing
`AGENTS.md` policy and must not weaken approval, sandbox, or governance rules.

## Deliberate follow-ups

GPT-6 Astra supports async tool calling, mid-turn steering, and changing
reasoning effort with `configuration_update` items. This adapter does not
enable those features yet because the current `ProviderAttempt` and tool loop
do not represent pending tool work or continuation updates. Add them only with
corresponding durable state, tool-loop, and recovery tests.

## Verification

The adapter tests cover the request shape, Responses output decoding, streamed
text, streamed function arguments, reasoning configuration, and cache TTL.
Before enabling Astra in production, add a provider-backed smoke test that
exercises a tool call and records the exact model, reasoning effort, endpoint,
and cache policy in the run evidence.
