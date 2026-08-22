---
name: Debug until green
version: 1
description: Diagnose and repair a reproducible defect until focused validation passes or the bounded loop exhausts.
tags: [debugging, repair, validation]
inputs:
  failureEvidence: artifact
  expectedBehavior: string
outputs:
  diagnosis: artifact
  repair: artifact
  validation: evidence
driPolicy: owning-dri
capabilities: [debugging, code, tests]
budgets:
  maxTokens: 70000
  maxSpendMicros: 6000000
  maxDurationSeconds: 10800
  maxParallelism: 2
---

```hsm-workflow
<Sequence id="debug-delivery">
  <Task id="reproduce" profile="standard" output="reproduction" capabilities="debugging,tests" tools="shell" sandbox="workspace" egress="none" tokenBudget="8000" />
  <Loop id="debug-loop" maxIterations="5" until="validation.passed">
    <Task id="diagnose" profile="auto" output="diagnosis" capabilities="debugging" tools="shell" sandbox="workspace" egress="restricted" tokenBudget="10000" />
    <Task id="repair" profile="auto" output="repair" capabilities="code" tools="editor,shell" sandbox="workspace" egress="restricted" tokenBudget="10000" />
    <Task id="validate" profile="standard" output="validation" capabilities="tests" tools="shell" sandbox="workspace" egress="none" tokenBudget="6000" />
  </Loop>
  <Review id="regression-review" profile="reviewer" independent="true" capabilities="review" sandbox="workspace" egress="none" tokenBudget="6000" />
</Sequence>
```
