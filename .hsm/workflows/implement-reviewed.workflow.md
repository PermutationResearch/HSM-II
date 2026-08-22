---
name: Implement reviewed
version: 1
description: Implement, validate, independently review, and repair before a consequential ship gate.
tags: [delivery, review, governed]
inputs:
  objective: string
  acceptanceCriteria: string
outputs:
  implementation: artifact
  validation: evidence
driPolicy: owning-dri
capabilities: [code, tests, review]
budgets:
  maxTokens: 60000
  maxSpendMicros: 5000000
  maxDurationSeconds: 7200
  maxParallelism: 2
---

```hsm-workflow
<Sequence id="delivery">
  <Task id="implement" profile="auto" output="implementation" capabilities="code,tests" tools="editor,shell" sandbox="workspace" egress="restricted" tokenBudget="28000" />
  <Loop id="review-loop" maxIterations="3" until="review.approved">
    <Task id="validate" profile="standard" output="validation" capabilities="tests" tools="shell" sandbox="workspace" egress="none" tokenBudget="8000" />
    <Review id="review" profile="reviewer" independent="true" capabilities="review" sandbox="workspace" egress="none" tokenBudget="8000" />
    <Task id="repair" profile="auto" when="!review.approved" capabilities="code,tests" tools="editor,shell" sandbox="workspace" egress="restricted" tokenBudget="12000" />
  </Loop>
  <Approval id="ship-gate" authority="dri" when="risk.consequential" />
</Sequence>
```
