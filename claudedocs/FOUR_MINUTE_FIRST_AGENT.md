# Four-Minute First Agent — Onboarding Design (Draft 1)

Status: GROUNDED; Slice 1 LANDED 2026-09-01 (pack manifest v2 + contract tests
+ hire-page pack preselection + passport receipt CTA). Epic:
hsm-four-minute-first-agent-9sqp; slices: hsm-4min-roster-materialization-rggi,
hsm-4min-first-task-receipt-125e, hsm-4min-oneclick-pkce-connect-mrku,
hsm-4min-unify-roster-presets-nzwo, hsm-4min-zeron-desktop-parity-vsmh.
Key repo facts vs draft 1: install.sh already automates the substrate (Docker,
five lane roles, credentials); console already has the 5-stage Passport wizard
(CompanyPassportOnboarding.tsx), a hire grid (workspace/hire), and a first-run
demo-task tracker (FirstRunOnboarding.tsx); PKCE OAuth is fully implemented
server-side (src/api/appliance.rs) and wired to no UI; agent_definitions.rs is
a zero-caller parser whose mcp[] field already models per-agent connector
needs; three roster preset lists disagree (desktop 7 / console 8 / definitions
unused). Teach-by-demo literature: claudedocs/TEACH_BY_DEMONSTRATION_RESEARCH.md.
Date: 2026-09-01
Goal: match Grok Bot's "download to first bot in 4 minutes" moment through the
Company OS substrate — Passport + Expression pack + starter agents — from the
company console or the Zeron desktop app, without giving up governed authority.

## Why this exists

Grok Bot's onboarding arc (verified against docs.x.ai/grok-bot, 2026-09-01):

1. Download app, sign in (~1 min).
2. "What tools do you use every day?" grid — answers only shape starter-bot
   suggestions; nothing is connected or authorized at this step.
3. Create first bot from a suggested role, write a prose "charter".
4. Connect tools later via Settings → Plugins → Marketplace (~220 connectors,
   OAuth, account-level: every bot shares one cloud computer, one set of logins).
5. No-plugin fallback: bot hits a login wall in its cloud browser, hands the
   user the screen ("take over the computer"), user authenticates (credential
   typed into the live page, never into chat), hands back; session persists for
   all bots.

Their weakness, from their own docs: zero per-bot isolation — "Every Bot on
your account uses one persistent cloud computer. They share its files, browser
sessions, and logins." Guardrails are prose in a charter.

Company OS's weakness, from our own ledger: commissioning is an operator
ritual (Passport interview over MCP, Postgres cluster with five lane URLs,
roles, migrations, company_agents rows, delegations, broker auth). Time to
first receipted agent action on a fresh machine is measured in hours, not
minutes.

Design principle: **copy the arc, not the architecture.** Same four-minute
emotional beat (download → pick who you are → meet your team → first finished
work), but every step lands in the governed substrate: connection is plumbing,
authority is a scoped, expiring, receipted delegation per agent.

## What already exists (live evidence, 2026-09-01)

- `company_passport_industry_packs` serves 4 server-authored packs
  (schema_version 1): `property_management` (reference implementation:
  Gestion Velora), `professional_services`, `retail_ecommerce`,
  `general_business`. Each carries:
  - `workflows` (e.g. maintenance intake, finance reconciliation, AGM prep)
  - `default_controls` (e.g. "external communications require approval",
    "payments require approval", "fines and legal notices are blocked")
  - `required_sources` (e.g. banking, invoice register, maintenance log)
- Passport session machinery: `company_passport_start / answer / prepare /
  get / commission` — conversational, durable sessions, explicit authority +
  change-set confirmations, commissioning writes scoped host authority out of
  band. This is the moat; the confirmations stay.
- One commissioned company (Gestion Velora) proves the path end-to-end.
- Server healthy: 12 supervised workers, governance canaries firing
  (unauthorized-actor and expired-delegation refusals continuously exercised).
- Agents gallery in the console (bead vj6n closed; follow-ups x097/ex1j/zv6v:
  blob avatars, `agent_definitions` HTTP listing route for roster presets,
  receipt ids through mutation responses).
- MCP connector surface: `company_os_mcp_connectors` / `company_os_mcp_connector`,
  plus the external `mcp-registry` server (list/search/suggest connectors).
- integrations.sh (researched): a free machine-readable catalog of ~5.2k
  integration specs (MCP/OpenAPI/GraphQL/CLI) with REST + MCP APIs — a
  discovery feed, NOT an OAuth broker. Usable to populate/suggest the grid.

## The gap, named

Packs today configure the **interview**. They do not seed a **roster**.
Connectors today are a **listing**. They are not a **connect flow**.
Passport today is **MCP/CLI-only** (to verify). It is not a first-run screen.
Nothing measures **time-to-first-receipt**, so the 4-minute claim would be
marketing until instrumented.

## The four-minute arc (target experience)

Minute 0–1 — **Open Zeron (or console), meet the Passport.**
- First-run screen IS the Passport, rendered as a short conversational form,
  not an operator transcript. Industry pack picker up front (4 tiles today).
- Substrate provisioning happens underneath during the conversation:
  bundled/managed Postgres, migrations, five lane URLs, roles — zero of it
  user-visible. (Repo-grounding pending: what `docker-compose.company-os.yml`
  / local-auth fixtures already automate.)

Minute 1–2 — **Expression pack: meet your team.**
- Choosing a pack materializes a starter roster from `agent_definitions`
  presets — the Company OS answer to Grok Bot's six ready-made bots — each
  agent card showing three things Grok can't render:
  1. What it owns (pack workflow, e.g. "inbox triage").
  2. What it may do — its actual delegation scope with expiry, derived from
     the pack's `default_controls`, shown as enforced rules, not prose.
  3. What it must ask a human for (the approval verbs).
- User can rename/toggle agents; "hire" = create company_agents row +
  scoped delegation + signed roster event. Two taps, both receipted.

Minute 2–3 — **Tool grid (suggestion-first, exactly like Grok).**
- "What tools does your company use?" grid. Selections do NOT authorize
  anything — they rank connector suggestions (fed by mcp-registry +
  optionally the integrations.sh catalog) and tag which starter agents want
  which sources (packs' `required_sources` drive the defaults).
- Connect is per-tile, OAuth where a connector exists; the granted connection
  is account-level plumbing, but each agent's ACCESS to it is a separate
  scoped grant visible on the agent card. Skippable entirely — the first-run
  task must not depend on any external connection.

Minute 3–4 — **First finished work = first receipt.**
- The pack designates a first task that needs no external tools (e.g.
  general_business: "monthly operating review scaffold from the operating
  register template"; property_management: "maintenance intake case from a
  sample email"). The starter agent runs it immediately after hire.
- The completion screen is the run story: what ran, under which delegation,
  what was refused (if anything), the receipt chain. The user's first
  impression of Company OS output is proof, not chat.
- Instrument it: a `time_to_first_receipt` measurement recorded from
  first-run start to first task receipt, so the 4-minute claim is a tracked
  metric with evidence, not copy.

## Architecture deltas (to be confirmed against repo map)

1. **Pack schema v2**: add `starter_roster` (agent definition refs: name,
   charter text, workflow binding, delegation scope template, model tier,
   approval verbs) and `first_task` (template task requiring no connectors)
   to server-authored packs. Packs stay server-authored and versioned.
2. **Roster materialization verb**: a governed commissioning step
   (extension of `company_passport_commission` or a follow-on verb) that,
   from a commissioned company + chosen pack, creates agents + delegations +
   the first task atomically, emitting signed events. Idempotent; re-running
   must not duplicate the roster.
3. **agent_definitions presets route** (bead ex1j) becomes the read side the
   console/Zeron gallery renders during minute 1–2.
4. **Connector grid UI** in console (and Zeron later): tiles from
   `company_os_mcp_connectors` + mcp-registry suggestions; per-tile connect;
   per-agent access grants surfaced on agent cards. OAuth broker work is a
   separate later slice — the grid can ship listing + suggest + manual-config
   first.
5. **First-run detection**: console/Zeron shows Passport when
   `company_os_list_companies` is empty; otherwise normal app.
6. **Substrate bootstrap**: one command / bundled service that stands up
   Postgres + roles + migrations + five lane URLs (candidate: harden the
   existing docker-compose + local-auth path into the app's first-run).
7. **Telemetry**: time_to_first_receipt event.

## Slices (implementation order, beads to file)

- S1 (server): pack schema v2 — starter_roster + first_task on the four
  packs; serve via industry_packs; contract tests.
- S2 (server): roster materialization — governed, atomic, idempotent,
  receipted. This is the heart.
- S3 (console): first-run Passport screen + pack picker + roster review
  ("hire your team") wired to S2. Builds on agents gallery + ex1j.
- S4 (console): tool-suggestion grid (suggest + tag, no OAuth yet) fed by
  mcp-registry; per-agent source tags from required_sources.
- S5 (server+console): first_task auto-run post-hire + run-story completion
  screen + time_to_first_receipt metric.
- S6 (later): OAuth connect flows per connector; Zeron desktop parity;
  integrations.sh catalog feed.

Known dependencies/risks: unattended execution bugs (hsm-6j5k, hsm-29im)
gate S5's "it just ran" moment — the first task must run through a path
proven live, or synchronously in-process. Sequencing vs those beads to be
decided at bead-filing time.

## Non-goals (this epic)

- Hosted always-on compute (e4q stays operator-gated).
- Teach-by-demonstration.
- Shipping an embedded OAuth broker for hundreds of SaaS apps (grid ships
  suggestion-first, like Grok's own step 2, which also connects nothing).
