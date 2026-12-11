# Agent Decision Audit: pilot offers

Positioning: **Know when your agent should act, ask, or stop.**

These are offers to validate, not evidence of customer demand, results, or
willingness to pay. No outreach has been sent. No customer traces have been
processed. No price below is an observed market rate.

## Three customers, one evidence engine

| Customer                           | Job to buy                                                                  | Proposed pilot                                                                                                       | Price hypothesis                        |
| ---------------------------------- | --------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------- | --------------------------------------- |
| Individual coding-agent user       | Find recurring failures that waste time or require correction               | One project, selected sessions, confirmed patterns, a proposed instruction/skill patch, regression scenarios         | $99–$299 one time                       |
| Agency building agents for clients | Deliver an independent decision-quality review alongside a client rollout   | One client workflow, client-defined action rules, reviewed findings, an improvement pack, and a scoped client report | $1,000–$3,000 per workflow              |
| Company operating agents           | Find where an agent acts without enough evidence or misses a needed handoff | One support/operations workflow, versioned rules, reviewed incidents, and regression scenarios for engineering       | $3,000–$7,500 for an initial engagement |

The initial service is assisted by humans. Do not advertise unattended audits,
validated savings, policy optimization, insurance eligibility, or release
assurance. Ongoing version comparisons become a recurring offer only after
the runner and outcome validation exist.

The [draft agency brief](PILOT_BRIEF.md) makes the first offer concrete:
one workflow, up to 30 complete histories, US$1,500, and a five-business-day
target after intake. These are proposed terms, not an agreed engagement.

## Deliverables

1. An agreed scope: agent version, workflow, selected histories, customer rules,
   excluded data, permitted processing, and reviewer.
2. A reproducible report with action IDs, preceding evidence, rule/version
   digests, missing context, and reviewer decisions.
3. A prioritized improvement pack: proposed instruction/skill/tool changes,
   expected behavior, and who must review them. This is human-authored in v1.
4. Prefix-only regression scenarios for confirmed failures.
5. A readout separating observed failures, proposed improvements, tests not
   yet run, and any improvements actually verified in the engagement.

Only promise a tested improvement after an agreed sandbox/runner has executed
both versions against a held-out set. A generated case is not an executed test.

## Intake questions

- What task does the agent perform, and who pays when it fails?
- Which actions change external state, spend money, or make commitments?
- What must the agent observe before each of those actions?
- When should it ask, gather evidence, stop, or escalate?
- What agent/prompt/tool versions produced these sessions?
- Are instructions, tool results, approvals, corrections, and outcomes present?
- Which records may we process, for what purpose, where, and for how long?
- Who can confirm findings, and what outcome would make the pilot worth paying for?

For agencies, establish the client's permission and keep each client's exports,
rules, reports, and derived cases separate. Do not reuse private examples across
clients. Cross-customer learning or training requires separate permission.

## Validation experiment

Recruit three prospects in each segment, with separate scope and offers. Use
the synthetic example to demonstrate the output before requesting any data.
Track invitations, calls, agreed prices, payments, reviewed findings, engineering
changes, and repeat purchases separately. Record actual evidence; do not turn
positive feedback into a paid-customer claim.

Hypotheses worth testing:

- Individuals will pay for improvements specific to their existing setup.
- Agencies will pay to make an audit a repeatable client deliverable.
- Companies will pay when findings map to concrete operational failures.
- At least one segment will pay for the next version's evaluation.

Proposed initial success bar: at least one paid engagement in a segment, at
least one confirmed useful finding or verified absence of the agreed failure
class, and a buyer who identifies the next version/workflow they want checked.
Payment and usefulness are separate signals. Nine conversations without a
purchase should trigger an offer/pricing review before more platform work.

## First discovery targets, researched 2026-11-16

The [source-backed shortlist](pilot-prospects.json) contains six organizations
and three individual-user discovery channels. None has been contacted or
qualified as a buyer. Case-study claims below are provider-reported, not
independently verified. Budget and willingness to pay remain unknown.

| Segment            | Target or channel                                                                     | Concrete reason to investigate                                            | First qualification                                                              |
| ------------------ | ------------------------------------------------------------------------------------- | ------------------------------------------------------------------------- | -------------------------------------------------------------------------------- |
| Agency             | [LowCode Agency](https://www.lowcode.agency/case-studies/ai-employees)                | Describes internal agents built around company SOPs and escalation rules. | Can the internal workflow owner export tool-level histories?                     |
| Agency             | [Agency AI](https://www.agencyaiuk.com/case-customer-service)                         | Describes delivery-evidence retrieval, draft replies, and human handoffs. | Can the client approve a sample with lookups, drafts, and reviewer corrections?  |
| Agency             | [Digital by Default](https://www.digitalbydefault.co.uk/)                             | Offers calendar/inbox agents with approvals and handovers.                | Can transcripts be joined to action logs and booking rules?                      |
| Company operator   | [Gamma](https://fin.ai/customers/gamma)                                               | Customer story describes billing, refund, and escalation workflows.       | Which action traces and editable controls are available?                         |
| Company operator   | [HeyReach](https://fin.ai/customers/heyreach)                                         | Customer story discusses knowledge freshness and nuanced handoffs.        | Is the knowledge and integration state at each decision available?               |
| Company operator   | [Debbie](https://fin.ai/customers/debbie)                                             | Customer story discusses plans to expand account-support automation.      | Are those workflows live, and can their owner approve a suitable sample?         |
| Individual channel | [Claude Code issue community](https://github.com/anthropics/claude-code/issues/64447) | Public permission-wait loop report.                                       | Is there an editable workflow to improve, rather than a vendor-only defect?      |
| Individual channel | [Codex issue community](https://github.com/openai/codex/issues/35226)                 | Public repeated-work and compaction-loop report.                          | Would diagnosis lead to an owner-controlled fix or a useful vendor reproduction? |
| Individual channel | [Aider issue community](https://github.com/Aider-AI/aider/issues/1842)                | Historical report of test-loop usage consumption.                         | Revalidate current demand; do not treat a historical reporter as a buyer.        |

Start discovery with the agency group while retaining all three segments.
Agencies operating their own agents may have both histories and editable
instructions; that is an access hypothesis to test. Do not post sales pitches
into bug threads or customer-support queues. The JSON records verified public
agency inquiry routes and marks unverified operator introductions explicitly.

Hosted-agent access needs separate qualification. Intercom's
[content-export documentation](https://developers.intercom.com/docs/references/rest-api/api.intercom.io/data-export/createdataexport.md)
states that this export contains delivery/engagement data, not raw conversation
content. Its [reporting tutorial](https://developers.intercom.com/docs/guides/reporting/ai-agent-report)
and [Agent API](https://developers.intercom.com/docs/guides/fin-agent-api) document
other capabilities, but do not establish complete historical tool traces or
the customer's access to them. Do not promise a complete policy replay from a
basic transcript or reporting export.

The individual offer must also distinguish policy problems from platform
problems. An audit may identify a client/runtime loop that the user cannot fix
with a prompt change. In that case, a reproduction and clear diagnosis can be
the deliverable; do not claim that optimization solved it.

## Next product work

The prototype has completed a decision-only Codex subscription comparison and
a separate controlled build-prerequisite experiment. Those establish runner
behavior and a synthetic mechanism result, not a verified production repair
or an agreed customer engagement.

1. Have the owner adjudicate the first incident against its source rule,
   action, intervening approvals, and outcome. Preserve missing context and
   false alarms in the report.
2. Add the adapter improvements that actual evidence requires: tool-call IDs,
   action subjects, agent version, and available-context references.
3. Use the Codex next-decision comparison runner on confirmed cases with
   permission for OpenAI processing; local Ollama is an explicit option. For full
   rollouts, add an execution sandbox and independently held-out evaluation;
   the current runner only records proposed actions and never executes tools.
4. Offer recurring comparisons only after reproducible tests establish what
   the comparison can and cannot claim.
5. Add an Agent-me UI/MCP entry point once the local workflow earns repeat use.

The extraction/export path is integrated by file format today. A button in
Agent-me, live monitoring, unattended optimization, and insurer-facing assurance
are not implemented.
