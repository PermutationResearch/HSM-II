---
name: workflow-parallel-ticket-fleet
description: Use the governed parallel-ticket-fleet workflow for a bounded wave of isolated tickets that must integrate, validate, and receive independent review.
---

# Parallel ticket fleet workflow

Select `.hsm/workflows/parallel-ticket-fleet.workflow.md` for at most four ready ticket slots with a declared `integrationPolicy`.

Each slot owns isolated work and exact spend evidence. Empty slots remain skipped. Integration begins only after the deterministic join, and parent success is impossible while a required slot, validation, or fleet review remains unresolved.
