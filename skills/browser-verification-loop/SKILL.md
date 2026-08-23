---
name: browser-verification-loop
description: Verify an interactive browser change with both semantic page-state inspection and rendered visual evidence. Use after navigation or UI edits when source/build checks alone cannot prove the requested behavior; do not use merely to connect or configure a browser runtime.
metadata:
  category: verification
  provenance: corpus-derived-reviewed-2026-08-23
---

# Browser verification loop

Treat DOM or JavaScript state and rendered pixels as complementary evidence. A
page can look correct while holding the wrong state, or expose correct state
while rendering unusably.

## Workflow

1. Identify the exact tab, origin, route, viewport, and acceptance behavior.
2. Inspect the semantic state needed for the claim: relevant DOM,
   accessibility state, values, visibility, console errors, and application
   state.
3. Perform only the interaction required by the acceptance case.
4. Inspect the rendered result visually at the relevant viewport.
5. Re-read semantic state when pixels alone cannot prove persistence, event
   handling, navigation, or data correctness.
6. Stop when both evidence types support the acceptance claim. If they
   disagree, report the mismatch and preserve both observations.

Change the order when one evidence channel is needed earlier to locate the
target. The invariant is complementary semantic and visual proof, not a fixed
tool sequence.

## Boundaries

- Reuse a healthy preview and browser session instead of starting duplicates.
- Confirm the intended tab before clicks or typing.
- Keep credentials and private content out of logs and screenshots.
- Do not turn verification into an external mutation or account action without
  separate authority.
- Report the route and viewport, semantic assertion, visual assertion, and any
  console or runtime failure.
