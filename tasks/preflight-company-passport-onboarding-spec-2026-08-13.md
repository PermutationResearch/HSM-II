# Preflight — Company Passport onboarding specification

Goal: Produce an approved, implementation-ready Company Passport design standard and product specification that unifies self-serve and assisted Company OS integration.

Risk 1: The specification duplicates or contradicts existing onboarding APIs. If this happens, map each proposed capability to the current draft, contract, apply, owner-bootstrap, and go-live endpoints and identify the exact extension rather than inventing a parallel system.

Risk 2: A polished interface hides governance or credential risk. If this happens, require explicit platform-to-tenant authority transfer, one-time credential handoff, evidence-linked decisions, and idempotent apply receipts in the acceptance criteria.

Risk 3: The plan is too broad to execute. If this happens, separate the durable foundation, usable M1, assisted operations, and later intelligence into independently verifiable phases.

Abort if: completing the specification would require overwriting active uncommitted implementation work in the shared Company OS tree.

Verification: check the final documents for required sections, internal links, explicit data/API contracts, security boundaries, failure states, acceptance tests, and staged delivery criteria.
