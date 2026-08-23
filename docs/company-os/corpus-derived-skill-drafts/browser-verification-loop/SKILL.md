---
name: browser-verification-loop
description: Verify an interactive browser change by combining semantic page-state inspection with rendered visual evidence. Use after navigation or UI edits when source/build checks alone cannot prove the requested behavior; do not use merely to connect or configure a browser runtime.
---

# Browser verification loop

Treat DOM/JavaScript state and rendered pixels as complementary evidence. A
page can look correct while holding the wrong state, or expose correct state
while rendering unusably.

## Workflow

1. Identify the exact tab, origin, route, viewport, and acceptance behavior.
2. Inspect semantic state before acting: relevant DOM, accessibility state,
   values, visibility, console errors, and any application state needed for the
   claim.
3. Perform only the interaction required by the acceptance case.
4. Inspect the rendered result visually at the relevant viewport.
5. Re-read semantic state after the interaction when the visual result alone
   cannot prove persistence, event handling, navigation, or data correctness.
6. Stop when both evidence types support the acceptance claim. If they
   disagree, report the mismatch and preserve both observations.

The observed corpus alternated JavaScript inspection, navigation, and visual
inspection in several orders. That recurrence supports using both channels; it
does not require a fixed sequence when one check is irrelevant.

## Boundaries

- Reuse an existing preview/browser session when it is healthy; avoid duplicate
  servers or profiles.
- Confirm the intended tab before clicks or typing.
- Keep credentials and private content out of logs and screenshots.
- Do not turn read-only verification into an external mutation or account
  action without separate authority.
- Report the tested route and viewport, the semantic assertion, the visual
  assertion, and any console/runtime failure.

This reviewed source draft is retained for provenance. The promoted portable
copy is `skills/browser-verification-loop/SKILL.md`; canonical tenant-skill
promotion remains separately governed.
