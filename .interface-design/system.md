# Company OS interface system — Company Passport

## Approved direction

Company onboarding is a durable integration engagement, not a temporary form. The interface should feel like a calm commissioning binder: precise enough for an auditor, approachable enough for a company owner, and explicit about what is known, approved, activated, or still unsafe.

The signature is the **Company Passport**: one resumable record that connects company identity, source evidence, operating rules, authority, integrations, and verified go-live.

## Human and outcome

- Primary human: a company owner or operations lead who understands the business but should not need to understand Company OS infrastructure.
- Assisted human: an integration specialist coordinating evidence, decisions, technical setup, and authority handoff with the customer.
- Required outcome: establish a trustworthy company workspace, prove it works, and leave a receipt that another operator can audit or resume.
- Emotional target: calm, guided, and consequential. Never playful, magical, or technically intimidating.

## Domain vocabulary

Use language from an incorporation file, operating binder, control register, evidence dossier, commissioning inspection, authority handoff, and signed receipt.

Preferred nouns:

- Company Passport
- evidence
- fact
- decision
- operating rule
- approval
- authority
- verification
- exception
- receipt
- handoff

Avoid exposing beginner-facing implementation language such as migration versions, bearer tokens, platform principals, database URLs, contract IDs, internal decision-mode slugs, or worker/runtime names.

## Color world and tokens

The physical color world is paper white, graphite, blueprint blue, verification green, exception amber, stop red, and warm filing-cabinet neutrals.

Use the existing Company Console tokens rather than new one-off colors:

- Canvas / paper: `--background`, `--nd-black`
- Primary sheet: `--card`, `--nd-surface`
- Raised or selected sheet: `--apple-surface-2`, `--nd-surface-raised`
- Inset control: `--muted`, `--apple-surface-3`
- Primary graphite: `--foreground`, `--nd-text-primary`
- Secondary graphite: `--muted-foreground`, `--apple-secondary-label`
- Tertiary metadata: `--apple-tertiary-label`
- Blueprint action and focus: `--primary`, `--nd-interactive`, `--ring`
- Verified: `--nd-success`
- Needs decision: `--nd-warning`
- Blocked or destructive: `--destructive`, `--nd-accent`
- Quiet boundary: `--border`, `--apple-separator`, `--nd-border`
- Emphasized boundary: `--nd-border-visible`

Color is semantic. Blue means an available action or current location; green means evidence-backed completion; amber means a decision or document is still required; red means activation is blocked or an action is destructive.

## Depth and surfaces

Use **borders and subtle surface shifts only** inside the workspace. Do not mix in dramatic shadows, gradients, or floating dashboard cards.

Elevation:

1. Canvas — `--background`
2. Passport sheet — `--card` with quiet boundary
3. Selected/active row — `--apple-surface-2`
4. Popover/dialog — existing popover token and one restrained shadow supplied by the shared component
5. Inset fields and drop zones — slightly darker `--muted` surface

The left Passport rail shares the canvas color with the main content and is separated by one quiet border. It must not become a differently colored sidebar world.

## Typography

- Display and page title: Instrument Serif through `font-serif`; use for the company name, Passport title, readiness number, and final receipt title.
- Interface and body: Inter through `font-sans`; use for questions, evidence, decisions, and actions.
- Labels, IDs, timestamps, and receipt metadata: Geist Mono through `font-mono`; uppercase labels use the existing `nd-label` / `pc-page-eyebrow` treatment.
- Use tabular numerals for progress, counts, dates, and monetary thresholds.
- Hierarchy depends on family, weight, and tracking—not size alone.

## Spacing and geometry

- Base unit: 4 px.
- Micro gaps: 4–8 px.
- Control internals: 8–12 px.
- Card padding: 16 px compact, 20 px standard, 24 px for a major review sheet.
- Section separation: 24–32 px.
- Major stage separation: 40–48 px.
- Radius: 6 px controls, 8 px cards/sheets, 12 px dialogs. Avoid pill shapes except statuses and compact filters.
- Desktop grid: 248–272 px Passport rail, flexible working sheet, optional 304–336 px decision/evidence rail.
- Tablet: collapse the decision rail into a drawer.
- Mobile: Passport stages become a top progress control; preserve one primary action at the bottom.

## Signature patterns

### 1. Passport rail

Always shows five checkpoints:

1. Identity
2. Evidence
3. Operating model
4. Controls & integrations
5. Verified go-live

Each checkpoint shows a semantic state, missing-item count, responsible reviewer, and last activity. The state names are `Not started`, `In progress`, `Needs decision`, `Ready for review`, `Verified`, and `Blocked`.

### 2. Evidence-linked fact card

A fact card contains the plain-language fact, source citation, confidence, reviewer verdict, and the downstream rules or workflows it affects. Confidence never substitutes for approval.

### 3. Decision card

A decision card asks one concrete question, explains the consequence, identifies the authorized decision maker, and offers mutually exclusive choices. It preserves the prior answer and decision receipt after revision.

### 4. Integration change set

Before activation, show exactly what will be created, reused, changed, skipped, or left pending. Every group is expandable. Retry behavior and dedupe keys are visible in operator detail, not customer copy.

### 5. Commissioning receipt

The final surface is a signed go-live receipt containing verification results, authority handoff, created/reused/skipped/failed counts, remaining exceptions, approvers, timestamps, and evidence links. No confetti or generic success illustration.

## Core interaction rules

- The opening choice is `Set up my company` or `Set up with an integration specialist`; `Import an existing Company OS workspace` is secondary.
- Self-serve and assisted setup use the same session and data model.
- Save after every meaningful answer, upload, review verdict, and decision.
- Never ask a question already answered by accepted evidence.
- Show what changed when a new document or answer revises the draft.
- Activation is staged: review change set, authorize, apply idempotently, verify, hand off.
- A blocked requirement explains what is missing, why it matters, who can resolve it, and the next action.
- Technical preflight runs behind the interface; expose only actionable business-language failures.

## States

Every stage and action must implement:

- Loading with stable skeleton dimensions
- Empty with a concrete next action
- Saved / autosaved receipt
- Offline or API-unreachable recovery
- Validation error next to the relevant fact or decision
- Authorization required
- Concurrent update conflict with compare-and-resolve
- Partial provisioning with explicit retry-safe receipt
- Expired invite or handoff link
- Read-only completed Passport

## Motion

- 120–180 ms deceleration for hover, selection, disclosure, and save acknowledgment.
- 180–240 ms for drawers and stage transitions.
- No bounce or celebratory motion.
- Respect `prefers-reduced-motion`; status must never depend on animation.

## Accessibility

- Meet WCAG 2.2 AA for the complete Passport path, including invitation, upload, review, authorization, and receipt screens.
- All status colors also require text and an icon.
- Minimum 44 px mobile targets and 36 px desktop controls.
- Keyboard order follows Passport rail, working sheet, then decision rail.
- Every upload, fact, decision, and change-set group has an accessible name.
- Upload must support a standard file picker and paste; drag-and-drop is never the only path.
- Long stages begin with a linked error/missing-requirement summary, while each item retains its inline message.
- Announce autosave, validation, apply, and verification results through an appropriate live region.
- Keep focus on the failed item after validation and move focus to the receipt title after successful activation.
- Session and invitation expiry warnings are announced before timeout and never erase an unsaved answer.

## Copy voice

Use direct, respectful business language:

- `What we learned`
- `Where this came from`
- `Needs your decision`
- `What Company OS will create`
- `Ready to verify`
- `Activation stopped safely`

Avoid `Approve all`, `AI-generated`, `magic`, `autopilot`, and internal enum values. Explain consequence before asking for authority.

French and English are separate, complete `fr-CA` and `en-CA` catalogs. Use locale-aware dates, times, numbers, currency, and plural rules; never construct sentences by concatenating translated fragments. The customer can change display language without changing the preserved language of evidence, decisions, or receipts.

## Reusable components

- `CompanyPassportRail`
- `PassportStageHeader`
- `ReadinessStrip`
- `EvidenceFactCard`
- `SourceCitationChip`
- `DecisionCard`
- `MissingRequirementList`
- `IntegrationPermissionCard`
- `ChangeSetReview`
- `AuthorityHandoffCard`
- `CommissioningChecklist`
- `CommissioningReceipt`

These components share tokens and geometry but use internal layouts suited to their content. Do not reduce the Passport to a grid of identical metric cards.

## Defaults explicitly rejected

- Generic linear wizard → persistent, resumable Passport with evidence and decisions visible across stages.
- Blank intake form → document-first evidence ingestion plus targeted questions.
- Percentage-only progress → checkpoint readiness with missing items and accountable reviewer.
- One `Approve all` action → reviewable change set and explicit activation authorization.
- Confetti success page → commissioning receipt and remaining-exception register.
- Customer-visible infrastructure setup → operator preflight and plain-language recovery.
