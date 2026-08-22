---
name: Research plan implement
version: 1
description: Gather evidence, produce a reviewed plan, wait for required inputs, implement, and validate.
tags: [research, planning, delivery]
inputs:
  question: string
  deliveryGoal: string
outputs:
  researchBrief: artifact
  implementationPlan: artifact
  implementation: artifact
driPolicy: owning-dri
capabilities: [research, planning, code, review]
budgets:
  maxTokens: 80000
  maxSpendMicros: 7000000
  maxDurationSeconds: 14400
  maxParallelism: 3
---

```hsm-workflow
<Sequence id="research-delivery">
  <Parallel id="research" maxConcurrency="3">
    <Task id="repository-evidence" profile="standard" output="repositoryEvidence" capabilities="research" tools="shell" sandbox="workspace" egress="none" tokenBudget="10000" />
    <Task id="external-evidence" profile="standard" output="externalEvidence" capabilities="research" sandbox="isolated" egress="allowlisted" tokenBudget="12000" />
    <Task id="risk-evidence" profile="reviewer" output="riskEvidence" capabilities="review" sandbox="workspace" egress="none" tokenBudget="8000" />
  </Parallel>
  <Task id="plan" profile="auto" output="implementationPlan" capabilities="planning" sandbox="workspace" egress="none" tokenBudget="12000" />
  <Review id="plan-review" profile="reviewer" independent="true" capabilities="review" sandbox="workspace" egress="none" tokenBudget="8000" />
  <Wait id="required-inputs" predicate="inputs.ready" />
  <Task id="implement" profile="auto" output="implementation" capabilities="code,tests" tools="editor,shell" sandbox="workspace" egress="restricted" tokenBudget="22000" />
  <Task id="validate" profile="standard" output="validation" capabilities="tests" tools="shell" sandbox="workspace" egress="none" tokenBudget="8000" />
</Sequence>
```
