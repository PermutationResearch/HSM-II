---
name: workflow-debug-until-green
description: Use the governed debug-until-green workflow for a reproducible defect that needs bounded diagnose-repair-validate iterations and regression review.
---

# Debug until green workflow

Select `.hsm/workflows/debug-until-green.workflow.md` only when `failureEvidence` and `expectedBehavior` are concrete enough to reproduce.

The loop is capped at five iterations. A failed validation starts a truthful new iteration; it never rewrites the prior attempt. Exhaustion is a human-gate or blocked outcome, not success. Final success requires passing validation evidence and an independent regression review.
