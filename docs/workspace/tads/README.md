# Workspace technical architecture documents

Use this directory for architecture that crosses repository boundaries, including Research Chat,
Company OS, Hearth and HSM-II. This is the versioned workspace documentation home. It is a convention,
not a claim that all current integrations have been verified or adopted.

Each TAD records:

- Its identifier, scope, status and owner review.
- Each participating repository and the commit or exported contract it references.
- Ownership, interfaces, trust boundaries and data flow.
- The authoritative record for every factual assertion, and the tests or receipts that verify it.
- Consequences and conditions for revision.

Agent-authored TADs declare `Status: proposed`. The owner adopts them in a reviewed commit. A canvas,
review folder, bot memory or generated graph may link to a TAD; it does not replace the TAD or its sources.

Research Chat's source mapping is in `web/research/schemas/source-truth.mjs`. Its proposed package decision
is `web/research/adr/0001-source-of-truth-and-write-back.md`. No historical cross-system claims are imported
or adopted by establishing this folder.
