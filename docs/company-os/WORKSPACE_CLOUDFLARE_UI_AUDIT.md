# Company OS workspace UI audit

Date: 2026-08-08  
Scope: every destination listed by the Operate surface directory  
Target: a calm, dense, light control plane inspired by Cloudflare OS

## Product contract

Every operator route should use the same grammar:

1. A compact route header with one primary action.
2. A narrow status strip for health, blockers, freshness, and budget.
3. One dominant operator object: queue, table, workbench, graph, or transcript.
4. Filters and search directly above that object.
5. Detail and raw evidence in a selected-row inspector, drawer, or disclosure.
6. Neutral surfaces and separators. Orange is reserved for active intent, focus,
   and the primary action; green, amber, and red communicate real state only.

Avoid nested card galleries, permanent raw JSON, marketing-style metrics, rainbow
category colors, dark cockpit panels inside the light shell, and multiple actions
with equal visual weight.

Grades describe current source structure, not feature completeness: **A** is aligned,
**B** needs hierarchy polish, **C** is mixed, and **D** is a visual-system outlier.

## Route-by-route review

| Surface | Route | Grade | Dominant operator object | Required UX change | Wave |
|---|---|---:|---|---|---:|
| Overview | `/workspace/dashboard` | B | task and approval queue | Make the queue primary; demote decorative charts and excess status color. | 2 |
| Scenario rehearsal | `/workspace/scenarios` | C | scenario list + results | Use master/detail with the selected scenario, evidence, and recommendations in one results pane. | 2 |
| Voice intake | `/workspace/voice` | A- | capture and reviewed transcript | Keep capture first; move requirements, evidence, and recovery into compact disclosures. | 1 |
| Diff review | `/workspace/review` | C | file list + diff + evidence | Build a three-pane review workbench and add route context during loading/error states. | 2 |
| Search | `/workspace/search` | B | result rows + preview | Increase keyboard-first row density and expose type, provenance, and a preview inspector. | 2 |
| Files | `/workspace/files` | C | file tree/table + preview | Establish a fixed toolbar, compact tree/table, document preview, and metadata inspector. | 2 |
| Daemons | `/workspace/daemons` | C | daemon registry | Replace demo/package cards with rows for state, owner, schedule, next wake, and last receipt. | 2 |
| Daemon flows | `/workspace/workflows` | C | compiled flow list/DAG | Remove decorative lane cards and saturated colors; expose blocking reasons and run state. | 2 |
| Daemon runs | `/workspace/routines` | B | run history | Separate definitions from runs and surface coalescing reason, next execution, filters, and receipts. | 2 |
| One-click tasks | `/workspace/automations` | C | command catalogue | Show outcome, permission/risk, duration, and receipt in searchable rows. | 2 |
| Admission | `/workspace/mission-control` | B- | start-now decision queue | Put admission decisions first; move lease, claim, and policy evidence behind drill-down. | 2 |
| SOPs | `/workspace/playbooks` | D | SOP inventory + editor | Remove legacy dark panels; use an inventory list and one selected SOP composer. | 1 |
| Context canvas | `/workspace/context-canvas` | C+ | source browser + branch canvas | Start from real searchable artifacts and distinguish source, transformation, and result structurally. | 2 |
| Governance | `/workspace/governance` | B- | authority ledger | Add authority summary, durable table headers, filters, and a semantic secret/warning pattern. | 2 |
| Grants | `/workspace/permissions` | B- | grants inventory | Make the grants table default; move creation to a drawer and summarize policy before raw JSON. | 2 |
| Connectors | `/workspace/credentials` | C | provider/account inventory | Show auth, owner, scope, last test, expiry, and state; remove rainbow categories and dark secret cards. | 1 |
| Models | `/workspace/models` | B- | provider/model endpoint table | Add reachability, latency, defaults/fallbacks, secret source, and test receipts. | 2 |
| Agents | `/workspace/agents` | D | roster table + agent detail | Replace the OLED palette; make roster/work/budget primary and move hiring promotion to Hire. | 1 |
| Coordination | `/workspace/coordination` | D | channels + transcript + ledger | Convert to semantic light primitives and clarify the hierarchy between presence, reply, and moderation. | 1 |
| Hire | `/workspace/hire` | C | provisioning templates | Replace sales cards and wage comparisons with capabilities, model/cost, permissions, and review/provision steps. | 2 |
| Squads | `/workspace/squads` | C | routing registry | Use a squads table plus a selected-row editor with policy validation and preview. | 2 |
| Council | `/workspace/council` | D | decision ledger + transcript | Replace the retro terminal and rainbow identities with a light decision ledger and expandable transcript. | 1 |
| Skills | `/workspace/marketplace` | C | searchable skill catalogue | Show source, installed version, trust, linked agents, and change plan in comparable rows. | 1 |
| Business Data | `/workspace/business-data` | B | data-quality queue | Add persistent health/freshness/filter controls and make failed checks the operator queue. | 2 |
| Sync | `/workspace/sync` | B- | sync health and staged activation | Add last run, freshness, diffs, conflicts, and a review-before-activate workflow. | 2 |
| Map | `/workspace/graph` | C | graph + selected-node inspector | Add search, filters, legend, recency, and live/saved distinction; demote raw JSON. | 2 |
| Activity | `/workspace/intelligence` | C | attention and workflow queue | Add a decisive triage header, saved views, ownership, and separation of activity/memory/goals. | 2 |
| Dialogue branches | `/workspace/dialogue` | B | session timeline + branch graph | Replace opaque session-ID entry with a session picker, provenance, timeline, and mutation impact review. | 2 |
| Spend | `/workspace/costs` | C+ | spend table + budget variance | Add time range, thresholds, forecast, and agent/model/task drill-down; hide raw JSON by default. | 2 |
| System health | `/workspace/runtime` | D | service incident queue | Unify the four panels behind health, priority, dependency, last-check, and remediation fields. | 1 |
| Notify | `/workspace/notifications` | B- | connector/routing table | Add delivery health, routing rules, rate limits, last evidence, and test-send feedback. | 2 |
| Agent Pixels | `/workspace/pixels` | C | operations canvas + equivalent list | Keep pixel art secondary; add an accessible task list, filters, and selected-agent command panel. | 2 |
| Browser agent | `/workspace/browser-lab` | D | run lifecycle + evidence | Replace the local lab cockpit with environment, permission, target, lifecycle, evidence, and remediation. | 1 |
| Dead Star | `/workspace/dead-star` | D | contributor/royalty ledger | Use a calm ledger with settlement totals, filters, evidence, and explicit confirmation/risk framing. | 1 |
| Blueprint | `/workspace/architecture` | B | architecture inventory/map | Connect the readable reference to ownership, versions, live health, dependencies, and incidents. | 2 |
| Settings | `/workspace/settings` | D | grouped preferences | Replace implementation vocabulary and the dark feature matrix with outcome groups, apply/reset, and history. | 1 |

## Delivery order

### Wave 1 — one visual system

- Keep `.cf-os-shell` as the canonical light token boundary.
- Remove or translate legacy GitHub/OLED neutral backgrounds, borders, and text.
- Flatten `WorkspacePagePattern` into header, state strip, and progressive disclosure.
- Convert the D-grade pages to semantic primitives without changing their behavior.

### Wave 2 — operator hierarchy

- Standardize compact headers, filter toolbars, table rows, status cells, and inspectors.
- Give each route one dominant object and one primary action.
- Move raw JSON and low-level receipts behind disclosure without removing evidence.

### Wave 3 — interaction verification

- Check keyboard order, focus visibility, empty/loading/error states, and narrow layouts.
- Capture rendered route screenshots only through an approved localhost browser path.
- Run route-specific interaction tests for dangerous and authority-bearing actions.

## Changes applied with this audit

- The shared route-state scaffold now uses a flat status strip and collapsed
  Requirements, Evidence, and Recovery disclosures instead of four permanent cards.
- The workspace light-shell compatibility map covers the common GitHub/OLED neutral
  utilities found in legacy pages, including their borders and muted text.
- Legacy blue primary fills map to the workspace orange intent token.
- System Health and Settings use the shared semantic page-title treatment.

The compatibility map is an interim migration layer. New and substantially edited
surfaces should use semantic tokens and shared primitives directly rather than adding
more literal-color translations.
