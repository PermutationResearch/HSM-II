# Open JEV judge provider

Company OS integrates the independent [Open JEV project](https://github.com/zhihz/openjev)
as an optional local classification provider. Open JEV is a research preview
inspired by TypeSafe's Jev; it is not TypeSafe Jev, is not affiliated with
TypeSafe, and does not contain TypeSafe's proprietary code, weights, or RLCD
implementation.

Open JEV is deliberately separate from the free-form LLM chain. Its local
`POST /decide` endpoint answers bounded choice questions and returns the
selected candidate plus a probability distribution over the supplied
candidates. It cannot generate an agent reply.

## Configure it

Start the Open JEV server by following that repository's local setup, then set:

```bash
export OPENJEV_BASE_URL='http://127.0.0.1:8766'
export HSM_JUDGE_PROVIDER_ORDER='openjev,model'
```

`openjev` is the canonical provider name; `jev` remains an accepted shorthand.
No TypeSafe API key is used. When `OPENJEV_BASE_URL` is present and no explicit
order is configured, Company OS tries Open JEV and then the normal model
backend. The `model` backend is a configured Company OS LLM fallback.

Callers construct a `JudgeRequest` with explicit state, instructions, and a
mutually exclusive label-to-criteria map, then call `JudgeClient::judge`.
Company OS translates that request to Open JEV's text state and
`questions[].options[]` contract. Open JEV accepts 2–8 options, up to 20,000
state characters, and up to 2,000 characters for the question and each option
description. A request outside those limits can fall through to the next
configured backend.

The returned `confidence` field is the selected candidate's probability mass.
Open JEV describes its distribution as uncalibrated and conditional on the
supplied candidate labels, so Company OS must not present it as calibrated
real-world certainty. Operational receipts should retain the provider, local
model revision, selected score, complete probability map, and latency.

## Company OS utilities

### Governed skill selection

Company OS exposes a read-only Open JEV skill selector:

```text
POST /api/company/companies/:company_id/company-skills/recommend
```

The request carries `request`, optional structured `context`, and optional
`explicitSkills` slugs. It requires an authenticated company-agent read
principal. Only canonical Company Skills that are promoted, trusted, and
enabled are eligible.

The design adapts [SkillRanker](https://github.com/Dicklesworthstone/skillranker)'s
context-aware shortlist, explicit-request precedence, real abstention option,
and full-distribution receipts to Open JEV's much smaller 2–8 option window.
It also follows [z0intelligence](https://github.com/kvnloo/z0intelligence)'s
direction of learning from versioned decisions and outcomes instead of raw
chat dumps.

Explicit skill slugs resolve deterministically without invoking Open JEV. For
an inferred recommendation, Company OS uses a deterministic lexical prefilter
to reduce the eligible roster to at most seven skills, adds a real `__none__`
eighth option, and invokes the local Open JEV provider. This endpoint never
falls back to a normal LLM while claiming Open JEV evidence.

The result is advisory only. It contains the selected skill (or an abstention),
the complete conditional candidate distribution, `__none__` probability,
prefilter evidence, immutable skill versions and content hashes, roster and
request digests, model revision, token count, and latency. It does not load or
execute a skill, alter permissions, or mutate lifecycle state. These receipts
are intentionally sufficient to bind a later first-class Decision Episode;
the selector does not create a parallel feedback or personalization ledger.

### AgentChat integration

AgentChat uses the same selector before every responding turn. The product
default is `recommend`: it makes an advisory recommendation but keeps the
prompt unchanged. Operators can switch a turn to `off` or `auto_load`; a
per-request value takes precedence over a company metadata value, then a
process default, then this fallback:

```json
{
  "message": "Prepare the release checklist",
  "skillSelectionMode": "auto_load",
  "explicitSkills": ["release-audit"]
}
```

1. Request `skillSelectionMode`: `off`, `recommend`, or `auto_load`.
2. `companies.metadata.agent_chat_skill_selection_mode` with the same values.
3. `HSM_AGENT_CHAT_SKILL_SELECTION_MODE` with the same values.

`recommend` returns the sealed recommendation receipt but leaves the AgentChat
prompt unchanged. `auto_load` adds the body of only the selected promoted,
trusted, enabled Company Skill to that turn's prompt **when it clears the
deterministic auto-load admission policy**. A directly named eligible skill is
an explicit operator choice. An inferred OpenJEV choice must have at least
0.45 selected conditional probability mass, lead `__none__` by at least 0.20,
and lead the runner-up skill by at least 0.30. If it misses any gate, AgentChat
reports the advisory recommendation as `recommended` and does not project the
skill body. The receipt and Decision Episode preserve the policy version, raw
conditional masses, and margins; none are calibrated confidence or evidence
that the skill will produce a successful outcome. It is still guidance only:
it cannot grant a tool, permission, approval, or execution authority.
`enqueue` only persists an input and deliberately does not select a skill;
`respond` and `obtain` select after their effective input is assembled.

Once AgentChat has a run receipt, it opens and resolves an advisory Decision
Episode with the candidate-set and model evidence. When the turn terminates it
appends a **preliminary** operational observation for success or error. That
observation is useful trace evidence, not a claim that the reply was high
quality or that a skill caused the result; a verifier or later evidence must
establish a mature outcome before learning promotion can rely on it.

Open JEV, Company Skill lookup, and Decision Episode recording all fail open:
AgentChat continues normally and returns a warning in `skill_selection`.

### Evaluation judge

The first wired use is the optional semantic judge in the agent evaluation
runtime. Enable it with:

```bash
export HSM_EVAL_LLM_JUDGE=1
```

When a turn misses a deterministic rubric, the evaluator can ask Open JEV to
choose between `pass` and `fail`. The resulting provider, model revision,
selected score, and full candidate distribution are preserved in the judge
notes and contribute to the rubric evidence. This signal does not override a
failed deterministic, grounding, or tool-shape gate.

Other good bounded-decision candidates inside Company OS are task-intake
routing, fixed tool selection, unexpected-stop classification, and completion
review. Those paths are not wired to Open JEV yet. Any future use must remain
advisory at authorization boundaries: a probabilistic classification cannot
bypass policy, approval, permission, or deterministic completion evidence.
