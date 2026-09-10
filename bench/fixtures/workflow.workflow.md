---
name: Customer operations incident response
version: 12
description: Triage an operational signal, investigate in parallel, repair, review, approve, and wait for verification.
tags: [company-os, incident, delivery, governed, reviewed]
inputs:
  incident: hsm.company_os.signal.v1
  company: hsm.company_os.company_ref.v1
outputs:
  resolution: hsm.company_os.run_story.v1
  evidence: hsm.company_os.evidence_bundle.v1
driPolicy: incident-owning-dri
capabilities: [company-context, code, diagnostics, evidence, review]
budgets:
  maxTokens: 48000
  maxSpendMicros: 2500000
  maxDurationSeconds: 7200
  maxParallelism: 4
---

This fixture resembles a production Company OS workflow definition. Prose is
intentionally present because authoring documents may contain it around the
strict workflow fence.

```hsm-workflow
<Sequence id="incident-response" label="Incident response">
  <Task id="hydrate-context" label="Hydrate company context" profile="standard" output="context" capabilities="company-context,evidence" tools="company_get_context" sandbox="read-only" egress="none" contextBudgetTokens="8000" tokenBudget="4000" />
  <Task id="classify-signal" label="Classify signal" profile="standard" output="classification" capabilities="diagnostics" tools="company_diagnostics" sandbox="read-only" egress="none" contextBudgetTokens="6000" tokenBudget="3000" />
  <Parallel id="investigation" label="Parallel investigation" maxConcurrency="4">
    <Task id="inspect-run-story" label="Inspect run story" profile="standard" output="run-story-findings" capabilities="evidence" tools="company_get_run_story" sandbox="read-only" egress="none" tokenBudget="3500" />
    <Task id="inspect-ledger" label="Inspect task ledger" profile="standard" output="ledger-findings" capabilities="company-context,evidence" tools="company_get_task" sandbox="read-only" egress="none" tokenBudget="3500" />
    <Task id="inspect-runtime" label="Inspect runtime health" profile="standard" output="runtime-findings" capabilities="diagnostics" tools="company_diagnostics" sandbox="read-only" egress="none" tokenBudget="3500" />
    <Task id="inspect-governance" label="Inspect approvals" profile="standard" output="governance-findings" capabilities="evidence" tools="company_list_approvals" sandbox="read-only" egress="none" tokenBudget="3500" />
  </Parallel>
  <Loop id="repair-loop" label="Repair and verify" maxIterations="3" until="verification.passed">
    <Task id="frame-repair" label="Frame repair" profile="standard" output="repair-plan" capabilities="code,diagnostics" sandbox="workspace-write" egress="none" tokenBudget="5000" />
    <Task id="implement-repair" label="Implement repair" profile="auto" output="implementation" capabilities="code" sandbox="workspace-write" egress="none" tokenBudget="10000" />
    <Task id="run-verification" label="Run verification" profile="standard" output="verification" capabilities="diagnostics,evidence" sandbox="workspace-write" egress="none" tokenBudget="5000" />
    <Review id="independent-review" label="Independent review" independent="true" profile="reviewer" output="review" capabilities="review,evidence" sandbox="read-only" egress="none" tokenBudget="5000" />
  </Loop>
  <Approval id="release-approval" label="Release approval" authority="owning-dri" when="risk.consequential" />
  <Task id="publish-resolution" label="Publish resolution evidence" profile="standard" output="resolution" capabilities="evidence" tools="company_update_task" sandbox="workspace-write" egress="none" tokenBudget="3000" />
  <Wait id="observe-stability" label="Observe stability" predicate="runtime.stable" />
</Sequence>
```
