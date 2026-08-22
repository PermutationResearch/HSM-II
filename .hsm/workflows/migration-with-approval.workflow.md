---
name: Migration with approval
version: 1
description: Inventory and rehearse a migration, require approval, execute once, validate, and gate cutover.
tags: [migration, approval, rollback]
inputs:
  migrationPlan: artifact
  rollbackPlan: artifact
outputs:
  rehearsal: evidence
  migrationReceipt: evidence
  validation: evidence
driPolicy: migration-dri
capabilities: [migration, tests, review]
budgets:
  maxTokens: 80000
  maxSpendMicros: 8000000
  maxDurationSeconds: 14400
  maxParallelism: 2
---

```hsm-workflow
<Sequence id="migration">
  <Task id="inventory" profile="standard" output="inventory" capabilities="migration" tools="shell" sandbox="workspace" egress="none" tokenBudget="10000" />
  <Task id="rehearse" profile="auto" output="rehearsal" capabilities="migration,tests" tools="shell" sandbox="isolated" egress="restricted" tokenBudget="18000" />
  <Review id="rehearsal-review" profile="reviewer" independent="true" capabilities="review" sandbox="workspace" egress="none" tokenBudget="8000" />
  <Approval id="execute-gate" authority="dri" when="rehearsal.passed" />
  <Task id="execute-migration" profile="standard" output="migrationReceipt" capabilities="migration" tools="shell" sandbox="workspace" egress="restricted" tokenBudget="18000" />
  <Task id="validate-migration" profile="standard" output="validation" capabilities="tests" tools="shell" sandbox="workspace" egress="none" tokenBudget="12000" />
  <Approval id="cutover-gate" authority="dri" when="validation.passed" />
</Sequence>
```
