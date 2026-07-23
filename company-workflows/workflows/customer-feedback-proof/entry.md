---
title: Triage customer feedback into verified work
on: CustomerTicket
agent: ResearchAnalyst
output:
  verdict: enum[bug, feature, question, duplicate, no_action]
  evidence_refs: list[str]
  recommended_next_step: str
emits:
  - Company.ProofRequested
---

A customer opened ticket `{{ event.ticket_id }}`:

Subject: `{{ event.subject }}`

Body:

{{ event.body }}

Decide whether this ticket points at real Company OS work. Search memory and
available sources before recommending action. Return a typed verdict, evidence
refs, and the smallest next step. Do not create work if the evidence is weak.
