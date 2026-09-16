# Company OS review pack

The platform/launch review (`docs/company-os/PLATFORM_GRADE_REVIEW_2026-09-15.md`)
covers ship-readiness: outage, rollback, DX, SLOs. Company OS is also the layer
that holds knowledge, process, people, tools, and agents, then acts. These
eleven reviews ask what that review cannot: who may act, on what truth, with
what blast radius, and whether the company still runs when the OS is wrong.

Every prompt in this pack uses one header and one output contract:

```text
Product: Company OS (HSM-II)
Stage claimed: Design | Alpha | Beta | GA
Mode: kernel | ontology | authority+agents | workflow | adoption |
      isolation | compliance | integrations | continuity | strategy
Do not invent evidence. UNPROVEN = not PASS.
Verdict: APPROVE / APPROVE WITH WAIVERS / REVISE / REJECT
Findings: CRITICAL / WARNING / SUGGESTION, each with evidence path:line,
          required change, owner type, phase blocked.
Waivers: owner, expiry date, compensating control. No open-ended waivers.
```

| # | Review | Run when | Catches what the platform review misses | Prompt |
|---|---|---|---|---|
| 0 | Platform / launch | every major ship | outage, rollback, DX, SLOs | done 2026-09-15 |
| 1 | Company kernel | before first customer or internal rollout | a suite of apps with a chatbot, not an OS | to write |
| 2 | Ontology / source of truth | before agents write anything | duplicate customers, two versions of "done", fake metrics | to write |
| 3+4 | Authority + agent governance (combined) | before any write tool reaches an agent | an agent invoices a client, fires someone, inherits the founder's token; injection via CRM notes; silent actions; unbounded spend | [full prompt](2026-09-15-company-os-authority-and-agent-governance-review-prompt.md); **run 2026-09-15: REVISE**, see [`docs/company-os/AUTHORITY_AND_AGENT_GOVERNANCE_REVIEW_2026-09-15.md`](../company-os/AUTHORITY_AND_AGENT_GOVERNANCE_REVIEW_2026-09-15.md) |
| 5 | Workflow / process fidelity | before replacing Asana/HubSpot | the OS encodes a broken process and scales it | to write |
| 6 | Human adoption | Alpha to Beta | nobody opens it; work still starts in Slack | to write |
| 7 | Multi-tenant isolation | before selling it | tenant A's board deck in tenant B's agent context | partly executed: `docs/security/multi-tenancy-rls.md`, probe evidence |
| 8 | Compliance / employment / finance | before HR, payroll, invoices, contracts | illegal retention, unsigned contracts, tax-wrong invoices | to write |
| 9 | Integration / anti-corruption | before connecting many SaaS tools | sync loops, stale CRM as truth, webhook storms | to write |
| 10 | Failure / continuity tabletop | before it becomes system of record | founder leaves, SSO dies, agent corrupts the ledger | to write |
| 11 | Strategy / complexity rent | quarterly | ERP + agent lab instead of one job | to write |

Sequence for the first internal OS: 1 and 2, then 3+4, then one workflow (5)
not five, then 10 as a tabletop, then 6 after 14 days of real use. Run the
platform prompt only when that slice is the production path. Run 7 and 8
before selling. Run 11 every quarter.
