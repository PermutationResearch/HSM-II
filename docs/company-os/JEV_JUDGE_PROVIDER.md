# JEV judge provider

JEV is available as the Company OS classification provider. It is deliberately
separate from the free-form LLM chain: its TypeSafe System One endpoint answers
a bounded choice question and returns a selected label, calibrated confidence,
and the complete probability distribution. It cannot generate an agent reply.

Configure it with:

```bash
export TYPESAFE_API_KEY='...'
export TYPESAFE_DEFAULT_MODEL='jev-latest' # optional
export HSM_JUDGE_PROVIDER_ORDER='jev,model'
```

`TYPESAFE_BASE_URL` defaults to `https://api.typesafe.ai`. The `model` backend
is a normal configured Company OS LLM and is used when JEV is unavailable. Its
JSON-only fallback provides a selected label, but does not claim calibrated
uncertainty; its selected label is represented as probability `1.0`.

Callers construct a `JudgeRequest` with explicit state, instructions, and a
mutually exclusive label-to-criteria map, then call `JudgeClient::judge`. The
request is rejected before dispatch unless it contains 2–255 non-empty labels.
Callers should preserve the returned provider, model, confidence, and
probability map in any operational receipt.

Use JEV for bounded classifications such as thinking-level routing,
unexpected-stop classification, completion checks, and fixed action selection.
Do not use it to produce free text or to bypass deterministic authorization and
policy gates.
