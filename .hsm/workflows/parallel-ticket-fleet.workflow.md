---
name: Parallel ticket fleet
version: 1
description: Plan a bounded ticket wave, execute isolated worker slots, integrate, validate, and independently review.
tags: [tickets, parallel, integration]
inputs:
  ticketFleet: array
  integrationPolicy: string
outputs:
  ticketResults: array
  integratedChange: artifact
  validation: evidence
driPolicy: fleet-dri
capabilities: [planning, code, tests, review]
budgets:
  maxTokens: 120000
  maxSpendMicros: 10000000
  maxDurationSeconds: 21600
  maxParallelism: 4
---

```hsm-workflow
<Sequence id="ticket-fleet">
  <Task id="plan-wave" profile="standard" output="wavePlan" capabilities="planning" sandbox="workspace" egress="none" tokenBudget="10000" />
  <Parallel id="ticket-wave" maxConcurrency="4">
    <Task id="ticket-slot-1" profile="auto" when="tickets.slot1.ready" output="ticket1" capabilities="code,tests" tools="editor,shell" sandbox="isolated" egress="restricted" tokenBudget="20000" />
    <Task id="ticket-slot-2" profile="auto" when="tickets.slot2.ready" output="ticket2" capabilities="code,tests" tools="editor,shell" sandbox="isolated" egress="restricted" tokenBudget="20000" />
    <Task id="ticket-slot-3" profile="auto" when="tickets.slot3.ready" output="ticket3" capabilities="code,tests" tools="editor,shell" sandbox="isolated" egress="restricted" tokenBudget="20000" />
    <Task id="ticket-slot-4" profile="auto" when="tickets.slot4.ready" output="ticket4" capabilities="code,tests" tools="editor,shell" sandbox="isolated" egress="restricted" tokenBudget="20000" />
  </Parallel>
  <Task id="integrate" profile="auto" output="integratedChange" capabilities="code" tools="editor,shell" sandbox="workspace" egress="none" tokenBudget="16000" />
  <Task id="validate" profile="standard" output="validation" capabilities="tests" tools="shell" sandbox="workspace" egress="none" tokenBudget="8000" />
  <Review id="fleet-review" profile="reviewer" independent="true" capabilities="review" sandbox="workspace" egress="none" tokenBudget="6000" />
</Sequence>
```
