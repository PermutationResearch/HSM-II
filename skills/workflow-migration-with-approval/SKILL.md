---
name: workflow-migration-with-approval
description: Use the governed migration-with-approval workflow for migrations requiring rehearsal evidence, independent review, pre-execution approval, validation, and a cutover gate.
---

# Migration with approval workflow

Select `.hsm/workflows/migration-with-approval.workflow.md` only with explicit `migrationPlan` and `rollbackPlan` artifacts.

Rehearsal is isolated and cannot authorize execution. The migration task may start only after the rehearsal review and DRI execution gate. Validation and the cutover approval are separate receipts. Ambiguous external effects stop for reconciliation rather than replaying automatically.
