# Agent decision audit pilot

Find where your agent acted without enough evidence, changed a constraint,
or repeated a failed approach. Get the source records, a proposed repair,
and tests your engineering team can rerun.

## Draft scope and price

For an agency delivering an agent to a client: one workflow, one agent
version, and up to 30 complete task histories. Draft fixed fee: **US$1,500**.
Target delivery: five business days after the scope and required inputs are
agreed. Price and timing need agreement before work begins.

## Required inputs

- The instructions, business rules, and tool definitions in effect for the
  selected agent version.
- Selected task histories with tool arguments, results, approvals, user
  corrections, and available outcomes. Successful sessions help identify
  false alarms as well as useful behavior.
- A workflow owner who can resolve ambiguous rules and confirm findings.
- The agency's and client's agreed permission for the selected records and
  processing destination. Codex analysis sends those inputs to OpenAI.

An intake check establishes whether the records support the requested audit
before the engagement is agreed. A transcript without action evidence may
support a narrower review.

## Deliverables

1. A decision report linking each finding to the applicable rule, preceding
   evidence, action, and available outcome. Missing context and disputed
   findings remain visible.
2. A prioritized repair proposal identifying what the team can change in its
   instructions, tools, or execution checks.
3. Regression scenarios for owner-confirmed findings, including controls
   where the agent should proceed.
4. An executed test of one proposed repair when an agreed sandbox is
   available, with original and changed behavior reported separately.
5. A 30-minute readout and the evidence files needed to reproduce the audit.

A report can find no supported failure within the agreed scope. Historical
logs alone cannot establish what would have happened after a different
action. A controlled mechanism test does not establish production savings
or certify an agent for release.

## Completion and follow-up

The owner reviews the findings and receives the report, repair proposal,
and regression files. Any test that needs an unavailable runner is identified
with its remaining requirement. A separate scope can compare the next agent
version after the team implements a repair.

The pilot does not install changes, run customer actions against live
systems, or reuse client histories for training or other customers.
