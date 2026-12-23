# Company OS desktop experience review

The first thing a returning operator should be able to do is start work. Keep the composer in place as the workspace comes online. A page should show what is known, what the operator can do and what still needs attention.

## Baseline

The earlier design failed the generic UI check. The setup checklist competed with chat, a temporary connection state looked like a broken installation, and generic prompts ignored the operator's goals. Keep the familiar composer, searchable picker, keyboard shortcuts and the separation of approval from execution.

This is a qualitative review of the native macOS experience before this pass. The score is a design assessment, not a performance benchmark or accessibility certification.

| Dimension         | Points out of 4 | Main observation                                                                                    |
| ----------------- | --------------: | --------------------------------------------------------------------------------------------------- |
| Accessibility     |               2 | Clicking a workflow row worked, but keyboard selection was missing.                                 |
| Performance       |               1 | Optional reads blocked useful content. Returning to a page repeated work.                           |
| Responsive layout |               2 | A run with no detail left two large, empty regions.                                                 |
| Theming           |               3 | Shared typography and surfaces worked well. Status messages drew too much attention during startup. |
| Anti-patterns     |               2 | Setup, connection state and repeated suggestions competed with the next task.                       |

**10/20, significant work needed.** Three major issues and three minor issues drove the changes below. Paths are relative to `external/company-os-desktop`.

| Priority | Location                                                                                              | Operator impact and change                                                                                                                                                    |
| -------- | ----------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| P1       | `apps/zeron/src/main.rs` around 316 and `crates/ui/src/company.rs` around 744                         | Startup looked like a failed connection. Allow drafting during managed startup, verify identity, then load company work ahead of optional diagnostics.                        |
| P1       | `crates/ui/src/shell.rs` around 4960 and `crates/ui/src/company/connectors.rs` around 796             | Reopening a page reset progress. Keep views within the active company, warm the directory and preserve a valid selection. Discard the old company's state when scope changes. |
| P1       | `crates/engine/src/company_surfaces.rs` around 2440 and `crates/ui/src/workflow_story.rs` around 1100 | A story error discarded the entire run list. Show the authorized summary and linked task. Only the full story can supply replay and decision controls.                        |
| P2       | `crates/ui/src/company/starters.rs` around 43                                                         | Repeated review prompts crowded out the active goal. Offer up to three editable suggestions across review, planning and work in progress.                                     |
| P2       | `crates/ui/src/workflow_story.rs` around 970                                                          | Pointer-only selection excluded keyboard users. Give rows a label, visible focus, Enter and Space activation. Check focus order and contrast with assistive technology.       |
| P2       | `crates/ui/src/pickers/directory.rs` around 30                                                        | A short connected list hid discovery. Keep the directory searchable and distinguish catalog entries from usable models.                                                       |

## How the design should behave

- **Jakob, Hick and Miller.** Preserve the T3 chat layout and familiar search. Keep a short set of company-specific choices beside the composer. Leave provider comparisons and routing details in the picker, following the OMP reference.
- **Fitts and von Restorff.** Make the row the target. Use the accent for focus and selection. Reserve attention cues for requests that actually need a person.
- **Doherty.** Draw local controls first. Keep valid content in place during refresh. Missing evidence, an empty result and a connection in progress are different states.
- **Goal gradient and peak-end.** Carry the active goal and review count into navigation. End a run with the available result and evidence. A completed status by itself does not establish that the goal was reached.

These choices follow the Visuals Bible's stable workspace and comparison patterns and the [Company OS UX principles](UX_PRINCIPLES.md).

## Findings from the installed build

The first live pass exposed a mismatch between the activity log and the business queue. Failed and cancelled historical runs had inflated the review count. A test goal and generated phase had displaced business priorities. The sidebar now counts unfinished business tasks that require a decision. The current workspace's task links precede the run history. The full ledger retains internal records.

An authenticated list request succeeded while the story endpoint returned HTTP 500. The server reported a missing database permission. The summary view keeps the list useful without granting access or synthesizing a result. Resolution of that permission is a separate service operation.

## Acceptance checks

1. Cold launch with a slow local API. Type a draft, visit Connectors and return. The draft should survive. A real failure must still offer recovery.
2. Complete the Passport for two different companies. Verify that only commissioned tasks and confirmed goals drive suggestions. A draft must never authorize connectors, create permissions or start a job on click.
3. Filter the connector directory and revisit it. Switch companies and check that the old account, task and workflow selection disappear.
4. Make a story request return HTTP 500 while the list succeeds. Check the summary and task. Restore the story and check that replay and current authorized actions return.
5. Compare a ready provider, an unconnected directory entry and an automatic pool. Verify keyboard operation, narrow widths, long labels and screen reader output.

The remaining review priorities are `/harden` for partial service availability, `/adapt` for long content and `/polish` for focus and visual consistency. Run them individually or together, then repeat `/audit` against measured results.
