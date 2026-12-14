# HSM-II Visuals Bible

[Open the gallery](visuals/index.html) · [Portfolio inventory](VISUAL_SOURCES.md) · [Design skill](../skills/hsm-ii-visuals/SKILL.md)

**Start with the next decision.** A visitor needs a reason to try a product. An analyst needs a trustworthy comparison. A person approving a dispatch needs the recipient, evidence and consequences. Those three jobs deserve different screens.

This guide is for people and agents building HSM-II and the surrounding portfolio. Open `docs/visuals/index.html` from a local checkout in a browser. No build, login or network is required. Search with `/`, open a frame, select its numbered annotations and use the arrow keys to compare examples. **Patterns** lets you place two screens side by side. **Review** has a session-only checklist. GitHub renders this guide and the linked images. It displays HTML as source.

## 1. Choose a starting point

| What must the person do?  | Start with                                                                                                      | Preserve                                                      | Leave behind                                        |
| ------------------------- | --------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------- | --------------------------------------------------- |
| Understand an offer       | [Company OS](visuals/images/site-1360.webp), [Slop/acc](visuals/images/slop-1360.webp)                          | Clear claim, visible action, real output nearby               | Cinematic backdrops behind working data             |
| Make a careful commitment | [Agent-Me activity](visuals/images/agent-me.webp), [Company OS approval](visuals/images/company-hsm-proof.webp) | Selected scope, review, consequence, receipt                  | A generic confirmation with no target               |
| Compare many objects      | [App Intel](visuals/images/app-1360.webp), [Research Desk](visuals/images/research-options-smile.webp)          | Stable units, filters, provenance, inspectable details        | Unlabeled estimates, auto-sorting under the pointer |
| Return to ongoing work    | [Hearth](visuals/images/hearth.webp), [Lieu](visuals/images/lieu-1360.webp)                                     | History, active object, stable input, supporting rail         | A new welcome sequence on every visit               |
| Tell a story              | [Harness Atlas](visuals/images/atlas-1360.webp), [Personal site](visuals/images/personal-1360.webp)             | A deliberate reading measure and one memorable visual gesture | Repeating an intro on every section                 |
| Adjust a tool             | [Gridray](visuals/images/gridray.webp), [X Cozy Theme](visuals/images/x-cozy-theme.webp)                        | Direct preview, selected state, undo, clear exit              | Settings that require guessing the result           |

These choices are defaults for new work. When matching an explicit reference, record the precise screen, state, viewport, asset and behavior. List discrepancies before editing. Preserve a deliberate exception to a default when it is part of the requested design. Report any remaining mismatch.

## 2. What gives the work its character

### App Intel · put the question above the numbers

![App Intel Explore with fictional store records, a comparison headline, controls and a six-column grid](visuals/images/app-1360.webp)

The headline establishes the comparison. The market comes second in a quieter tone. Search locates an app, the category strip narrows the population and the sort control changes how results are ranked. Strong artwork makes the grid scannable. Keep its color inside the media so it never competes with the filter state.

- **Explore** uses a 3:4 tile because an app is visually recognizable. Anchor rank on the tile and attach the unit and estimate label to the value. When an image is missing, reserve the same area and show an initial.
- **Trends** answers a different question. [The map](visuals/images/app-intel-trends.webp) encodes market size by area and growth by color. State the window and population. Give small regions a searchable table equivalent with exact values.
- **Evidence** must travel with the value. Chart position is observed. Daily revenue or installs are modeled bands. A rank beyond the observed chart depth is a bound. A missing value is unknown. Keep these distinct when sorting, opening detail, exporting or reading without color.
- **Narrow screens** move store and region into their own row, reduce the grid to two columns and keep metric controls by the results. See the [390 px capture](visuals/images/app-390.webp). Make a clipped category strip keyboard-scrollable and scroll the chosen category into view.

The Explore screenshots use synthetic listings and icons. The Trends image is an older portfolio preview. Neither supplies current market data.

### Agent-Me · change the visual language when the job changes

| Introduce ownership                                                                                     | Review a selection                                                                                  |
| ------------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------- |
| ![Agent-Me landscape and separate actions for reviewing and submitting](visuals/images/agent-1360.webp) | ![Agent-Me sample workspace with activity and a selection summary](visuals/images/agent-me.webp)    |
| The scene and italic line give the claim personality. Check white text over the brightest crop.         | The records become the subject. Keep sample status, selection count and export destination visible. |

Use the same nouns across the transition. A user who chooses **Review** should land on a readable selection with the ability to remove items. A subsequent submission should identify exactly what will leave the device. Test the zero-selection state and the return path.

### Company OS · make consequential decisions legible

Use the [existing Console tokens](../web/company-console/app/globals.css) and [UX principles](company-os/UX_PRINCIPLES.md) for working software. The historical dark industrial direction in `.impeccable.md` is useful context. Current Console CSS uses Geist, light and OS-selected dark themes, mint interaction and amber rank or money. Company Passport has its own [commissioning guidance](../.interface-design/system.md). Reuse the live token names when adapting older examples.

| Screen                | What stays in view                                                       | What opens on demand                                                    |
| --------------------- | ------------------------------------------------------------------------ | ----------------------------------------------------------------------- |
| Intake and ontology   | Company, acting role, source, permitted use, selected rule version       | Source snapshot, lineage, excluded records and reason                   |
| Evaluation or release | Baseline, candidate, dataset, held-out results, failures, active release | Case-level deltas, checkpoint identity, activation and rollback history |
| Approval              | Exact action, recipient, consequence, authority and decision             | Inputs, policy version, evidence, expiry and refusal reason             |
| Field verification    | Destination acknowledgment, observed result, responsible person and time | Source check, receipt, correction and previous version                  |

In the [tool approval inbox](../web/company-console/app/workspace/approvals/ToolApprovalInbox.tsx), approval explicitly leaves execution unconfirmed. Carry that precision into new work. A sample sequence follows. Display only controls the actual backend supports.

| Evidence now              | Show                             | Appropriate next step                          |
| ------------------------- | -------------------------------- | ---------------------------------------------- |
| Proposal only             | Awaiting approval                | Review the scope                               |
| Authorized proposal       | Approved · execution unconfirmed | Check dispatch                                 |
| Timeout after submission  | Outcome unknown                  | Reconcile with the destination before retrying |
| Contractor acknowledgment | Order accepted                   | Collect the completion report                  |
| Current field check       | Repair verified                  | Inspect the retained evidence                  |
| Task reopened             | New check required               | Show prior evidence as historical              |

Keep a stable object name across all six states. Color, icon and text should agree. A bright green check on the second row can imply a finished repair. Use neutral confirmation and say what is still outstanding. Try **Patterns → Authority** in the gallery.

## 3. Composition, type and color

### Choose the grid by the repeated task

1. For a story, sketch the headline, action and one image before adding navigation. Place the most detailed part of the image away from the text. [Sentinel](visuals/images/sentinel-1360.webp) uses a centered axis. [Slop/acc](visuals/images/slop-1360.webp) uses a left text column and a right wall of output.
2. For selection, group controls by scope. Keep global company or store selection above local filters. Put sorting by the collection, actions by the selected item, and the result beside the action that changed it.
3. For repeated work, begin with a list or table. Add a detail pane only when it prevents losing position. Preserve selection, scroll, query and filters when it closes. On narrow screens use a separate detail view with a clear return.
4. For comparison, align like values across rows. Prefer a small multiple or a shared table when users must compare exact quantities. Use a grid of cards when the images themselves distinguish the choices.

Use these dimensions as a starting prototype. Existing component and reference measurements take precedence.

| Role                      | Starting size / line height | Use                                                                   |
| ------------------------- | --------------------------- | --------------------------------------------------------------------- |
| Editorial display         | 44–104 px / 0.98–1.08       | Short headings. Check accents, descenders and translated line breaks. |
| Page and section title    | 24–36 px / 1.15–1.25        | Name the current object or decision.                                  |
| Reading text              | 16–19 px / 1.5–1.65         | Hold instructions at roughly 55–72 characters per line.               |
| Controls and compact rows | 14–16 px / 1.35–1.5         | Use weight and alignment before adding another color.                 |
| Metadata                  | 12–14 px / 1.4–1.5          | IDs, units, provenance. Promote essential warnings to body size.      |

Use Geist Sans for Console interface text, Geist Mono for aligned figures and IDs, and Instrument Serif selectively for emphasis. Atlas pairs a reading serif with a quiet secondary line. App Intel declares Inter Tight and Stack Sans Headline with system fallbacks. Local offline captures can show those fallbacks. Verify the font that actually loaded before attempting a pixel match.

**Spacing communicates relationship.** Try 4 px within an icon–label pair, 8 between label and value, 12–16 between controls, 24 between related groups and 40–64 at a change of subject. Reduce within-group space before removing context. Leave a visible gap between a destructive action and its ordinary neighbor.

| Palette       | Roles sampled from source                                          | Boundary                                               |
| ------------- | ------------------------------------------------------------------ | ------------------------------------------------------ |
| Console light | Canvas `#fafafa`, text `#17181a`, intent `#066a4b`, rank `#8a5c00` | Use semantic aliases so dark mode follows the product. |
| App Intel     | Paper `#fff`, inset `#f3f2ed`, ink `#1d1d1f`, focus `#2d6ae3`      | Reserve saturated variety for the app artwork.         |
| Harness Atlas | Ink `#0b0d0b`, paper `#eef0e7`, signal `#e06749`                   | Use signal sparingly to orient a reader.               |
| Dwelling      | Tracing paper `#f1efe8`, graphite `#242520`, pencil `#5f6257`      | Warm neutrals support spatial records and diagrams.    |

Inspect foreground and background together. Aim for at least 4.5:1 for ordinary text and 3:1 for large type and essential non-text controls. Check both themes, disabled explanations, overlays and keyboard focus. Keep a text or shape cue for selection, errors, series and trend direction. The **Foundations** sampler exposes the source colors, type size and motion example.

## 4. Components and behavior

| Pattern               | Build it this way                                                                                                               | Failure to test                                                                                             |
| --------------------- | ------------------------------------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------- |
| Navigation            | Mark the current page, preserve a visible exit, and distinguish global, page and selection scope.                               | Deep link, Back, role change, long French label                                                             |
| Search and filters    | Show active scope, result count, a clear action and a useful zero-match state.                                                  | Late response replacing a newer query                                                                       |
| Form                  | Keep persistent labels, examples and units. Associate the error with its field and preserve correct input.                      | Failed save, denied field, expired session                                                                  |
| Menu or dialog        | Use a menu for a short command list. For a blocking decision, name the object, explain impact, support Escape and return focus. | Keyboard-only use and a long body at 200% zoom                                                              |
| Table                 | Keep the header, time window, sort direction and first identifying field available. Right-align comparable numbers.             | Unknown versus zero, extremely long ID, partial data                                                        |
| Chart                 | Label axes, source, units, time zone and baseline. Give a text summary and an equivalent table.                                 | Missing intervals, stale feed, differing scales                                                             |
| Empty or loading view | Reserve final geometry. A first visit offers a start, zero matches offers reset, an unavailable service offers recovery.        | [Dwelling](visuals/images/dwelling-1360.webp) shows why a failed read can be mistaken for an empty account. |
| Feedback              | Confirm what actually changed. Keep failures and consequential receipts reachable after a toast disappears.                     | Duplicate submission and unconfirmed external effect                                                        |

Write controls with a verb and object. Replace “Continue” with “Review 4 records” when that is the action. For [Voice Commander](visuals/images/voice-1360.webp), an example recovery message is “Settings could not load. Retry before previewing the command.” Keep the exception in diagnostic detail. Preserve the user’s original words.

### Motion, media and accessibility

- Use a 120–180 ms response for selection and roughly 180–260 ms for a panel entering. Move a few pixels with opacity and transform. Reserve longer sequences for voluntary storytelling. In reduced motion, render the final state immediately.
- For live feeds, update values in place. Let the user opt into resorting. Never move the target between pointer-down and selection. Announce meaningful changes without reading every tick aloud.
- Match image treatment to the subject. Product photos need a consistent horizon and crop. Art needs correct aspect and scale. ROBEL’s room preview is useful because it answers “Will this fit?” Preserve known measurements in 3D and label approximate views.
- Define the focal point for desktop and phone, set explicit dimensions, provide alt text for meaningful media, and hide decorative layers from assistive technology. Keep a still poster for motion. Use icons from the product’s existing set with accessible names.
- Design for keyboard, touch and zoom. Aim for 44 px targets for frequent touch actions. Support visible focus, escape and return. A sticky footer must never conceal the focused action. Move overflow into a labeled local region. Keep the page itself within the viewport.

### Implementation example

A responsive decision row can use existing Console tokens. Give the approval and the field result separate labels even when both fit on one line.

```html
<section class="decision" aria-labelledby="order">
  <h2 id="order">Work order 148</h2>
  <p role="status">Approved. Execution is unconfirmed.</p>
  <a href="#evidence">Review dispatch evidence</a>
</section>
```

```css
.decision {
  display: flex;
  flex-wrap: wrap;
  align-items: baseline;
  gap: 8px 24px;
  padding: 16px 0;
  color: var(--text);
  border-block-start: 1px solid var(--border-base);
}
.decision > * {
  margin: 0;
  overflow-wrap: anywhere;
}
.decision p {
  flex: 1 1 22ch;
}
.decision a {
  color: var(--accent-mint);
}
.decision a:focus-visible {
  outline: 2px solid currentColor;
  outline-offset: 4px;
}
```

Connect the link to an existing evidence region and populate status from the authoritative record. Test the refusal and unknown paths as carefully as success.

## 5. Finish a design review

1. **Write the job.** State the user, their decision, where they are working, what they must know and the consequence of a mistake.
2. **Choose two frames.** Pick one for hierarchy and another for behavior. Name the transferable detail and the part that would hurt this task. Use the exact supplied reference when one exists.
3. **Run the task.** Try a first visit, repeat use, denial and recovery. Test keyboard, reduced motion, desktop, phone, long translated copy and zoom. Capture the result at the reference dimensions. An indexed screenshot alone cannot verify a workflow.
4. **Report the gap.** Record the route, component, state, expected behavior, actual behavior and smallest fix. Check the same state after the change. For Company OS, verify the CLI, relevant API and visible outcome before claiming live behavior.
5. **Maintain the library.** Keep customer information, identifiers, credentials and unlicensed assets out of examples. Record source, date, width, sample status and limitation. Update [the inventory](VISUAL_SOURCES.md) and [gallery data](visuals/collection.js) together. Reuse the nearest token or component before creating one.

## Corrections

- Include App Intel and the wider portfolio when deriving HSM-II visual and interaction guidance.
- Treat each annotated screenshot or recording as a report about a specific component and state.
- Match supplied references exactly and disclose the precise remaining gap.
- Prove the operator workflow before visual polish.
