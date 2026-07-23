---
title: Review evidence and create proof bead
after:
  - entry
agent: OperatorReviewer
output:
  approved: bool
  bead_title: str
  receipt_summary: str
---

Review the triage output from `entry`.

If the verdict is actionable and evidence-backed, create or update a Bead with
the next task, attach the evidence refs, and pause for human approval when the
action is risky. If the verdict is not actionable, write a no-op receipt that
explains why.
