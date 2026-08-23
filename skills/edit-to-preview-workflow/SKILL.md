---
name: edit-to-preview-workflow
description: Carry a frontend source change through the correct local preview and route-specific behavioral verification. Use when implementation changes visible or interactive UI; do not use for documentation-only or backend-only edits.
metadata:
  category: frontend-verification
  provenance: corpus-derived-reviewed-2026-08-23
---

# Edit-to-preview workflow

An accepted source patch is not evidence that user-facing behavior works.
Close the loop through the owning package's real preview path.

## Workflow

1. Identify the frontend package, documented validation and preview commands,
   target route, and acceptance behavior.
2. Make the scoped edit and run the focused static check that covers syntax,
   types, or the relevant build contract.
3. Reuse a healthy preview server when possible. Otherwise start the canonical
   package preview, retain its logs, and wait for explicit readiness instead of
   a fixed sleep.
4. Navigate directly to the affected route and reproduce the operator-visible
   behavior.
5. Verify semantic state and rendered output. Use the
   `browser-verification-loop` skill when both evidence channels are needed.
6. Inspect the focused diff and record the exact checks, route, viewport, and
   observed result. Quote preview or build failures accurately.

## Stop conditions

- Stop and diagnose when the canonical preview does not compile or become
  ready.
- Stop when verification would require credentials, production mutation, or
  an unapproved external action.
- Do not claim interactive or visual success from a static build alone.
