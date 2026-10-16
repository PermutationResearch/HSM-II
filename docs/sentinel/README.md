# Sentinel pilot preparation

Sentinel's product focus is evidence-backed reputation for agents and tools: verified outcomes and human corrections help explain which work needs review. It complements existing gateways, firewalls, identity, and prompt guardrails, including infrastructure customers already run with Cloudflare. A dedicated Cloudflare integration has not been implemented or verified.

These are reviewable launch materials, not a production release. The revised content was applied to the local source folders after checking original hashes; no publication was performed:

- `/Users/cno/sentinel-website` → `staged-website/` contains revised landing-page copy, JavaScript, styles, and a local symlink to the original assets for preview.
- `/Users/cno/sentinel-docs` → `staged-docs/` contains replacement documentation and corrected site metadata at the original paths. It is a content overlay, not a standalone docs build.

Preview the website with `python3 -m http.server 8765 --directory docs/sentinel/staged-website`, then open `http://localhost:8765`. The asset symlink is for this local checkout; deployment uses the original website assets. The page uses clearly labeled illustrative examples, has no fabricated customer endorsement, live volume, savings, latency guarantee, dynamic-pricing guarantee, public service URL, or contact endpoint.

## Positioning

**Promise:** give teams operating agents better evidence for review decisions.

**Buyer:** an operator or platform owner accountable for repeated agent/tool failures and expensive manual review.

**First workflow:** one recurring agent task with stable identities, observable completion, human review, and meaningful costs when results fail.

**Proof required:** compare Sentinel recommendations against the existing review policy and demonstrate a measurable improvement without excessive false alarms or reviewer burden.

Prompt inspection, network protection, bot management, and generic gateway functionality are outside the launch wedge. Dynamic pricing and cross-network portability remain research hypotheses and are excluded from the pilot promise. Existing infrastructure remains part of the customer stack. Do not claim compatibility is certified or that an integration exists until it has been tested.

## Pilot and release gates

1. Locate the current reputation-api server source and deployment owner. Audit tenant isolation, authentication, feedback authorization, replay protection, persistence, secrets, billing, recovery, and dependencies. The Company OS adapter establishes a consumer contract, not proof the external server satisfies it.
2. Validate one native API contract end to end: authenticated query, stable identity, score/confidence/evidence/reasons/model version, verified-outcome acceptance receipt, idempotent retry, and visible unavailable state. Reject ambiguous payloads and never reinterpret native scores as normalized probabilities.
3. Start with observation only. Keep current authorization and approval policy. Demonstrate completed work → verified outcome → accepted receipt → history update → explained advisory route. Verify outages and cold start cannot display as positive trust.
4. Recruit 3–5 design partners with the same repeated workflow. Agree on a fixed pilot price, baseline, duration, outcome definitions, data handling, and success thresholds before onboarding. No customer outreach has been executed by this document.
5. Measure prevented failures, review minutes per task, false alarms, evidence coverage, feedback delivery success, and query latency p50/p95/p99. Compare to existing policy on the same workload; record disagreements and human corrections. Include infrastructure and integration costs in the business case.
6. Expand only after a paying customer demonstrates measured value and the security/reliability gates pass. Publish accurate service URLs, enrollment/contact details, privacy/terms, security and support documentation, operational ownership, and measured performance before general availability.

Pilot targets must be agreed with a design partner rather than invented here. One verified paying customer with a useful result is the next commercial milestone. Approval enforcement is a separate rollout decision after the observation pilot.

## Material still outstanding

The external API source and live deployment have not been audited here. Public hosting, legal policies, customer evidence, pricing validation, operational support, load tests, and certified infrastructure integrations remain outstanding. Local website and docs source files now contain this overlay; originals are retained under `originals/` for rollback. Markdown exports and the website Markdown mirror were regenerated. Publication requires the service and legal details and the normal release workflow.
