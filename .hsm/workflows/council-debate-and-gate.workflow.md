---
name: Council debate and gate
version: 1
description: Collect bounded independent positions, synthesize the decision record, review it, and require DRI approval.
tags: [council, decision, approval]
inputs:
  decisionQuestion: string
  decisionCriteria: string
outputs:
  positions: array
  decisionRecord: artifact
driPolicy: decision-dri
capabilities: [analysis, debate, review]
budgets:
  maxTokens: 60000
  maxSpendMicros: 5000000
  maxDurationSeconds: 7200
  maxParallelism: 3
---

```hsm-workflow
<Sequence id="council">
  <Parallel id="positions" maxConcurrency="3">
    <Task id="advocate" profile="standard" output="advocatePosition" capabilities="analysis,debate" sandbox="isolated" egress="none" tokenBudget="10000" />
    <Task id="skeptic" profile="reviewer" output="skepticPosition" capabilities="analysis,debate" sandbox="isolated" egress="none" tokenBudget="10000" />
    <Task id="operator" profile="standard" output="operatorPosition" capabilities="analysis,debate" sandbox="isolated" egress="none" tokenBudget="10000" />
  </Parallel>
  <Task id="synthesize" profile="auto" output="decisionRecord" capabilities="analysis" sandbox="workspace" egress="none" tokenBudget="14000" />
  <Review id="decision-review" profile="reviewer" independent="true" capabilities="review" sandbox="workspace" egress="none" tokenBudget="8000" />
  <Approval id="decision-gate" authority="dri" when="decision.ready" />
</Sequence>
```
