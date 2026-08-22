# Company Passport shadow commissioning

This is the controlled path for the second and every subsequent company. It proves that onboarding is repeatable without borrowing Gestion Velora-specific authority, data, or defaults.

## Entry conditions

- An authorized company lead is present and identified.
- The operator chooses a versioned industry pack.
- Source documents are provided through the Passport evidence uploader.
- No production connector has write or send authority.

## Shadow cycle

1. Create the Passport. Record the `session_created` receipt and preserve its session ID.
2. Upload representative evidence. Confirm every accepted file has a SHA-256 hash and either an `evidence_extracted` or redacted `evidence_failed` receipt.
3. Generate the operating draft. Review workflow-specific SLAs; one urgent workflow must not change unrelated workflows.
4. Review server-normalized controls. External communications and money require approval. Legal, fines, contracts, budgets, access changes, and physical work remain blocked.
5. Configure any required source freshness policies. Activation must refuse missing or stale proof.
6. Run the proposed monthly workflow in shadow mode beside the company’s current process. Compare completeness, totals, exceptions, owners, evidence links, and completion times.
7. Resolve every material discrepancy or record an explicit accepted exception.
8. Obtain separate change-set and authority confirmations.
9. Commission once. Preserve the `onboarding_applied` receipt hash, owner-principal handoff, selected pack/version, and acceptance record.

## Acceptance checklist

- [ ] A refresh or second browser resumes the server Passport.
- [ ] A stale browser save returns a version conflict and cannot overwrite current state.
- [ ] Unsupported, mismatched, binary-text, or over-5-MB evidence is rejected before extraction.
- [ ] Office/PDF parser failure is visible and leaves a redacted receipt.
- [ ] Duplicate policies are merged using the stricter result.
- [ ] No inferred onboarding workflow starts with automatic execution authority.
- [ ] Required stale sources stop commissioning.
- [ ] Optional background workers remain stopped when the global worker switch is off.
- [ ] The shadow report matches the manual control process or differences are approved.
- [ ] Commissioning creates exactly one company and one hash-chained final receipt.

## Promotion decision

Passing commissioning authorizes the workspace and the reviewed controls only. It does not authorize payments, sending, contracts, legal action, fines, budget changes, access changes, or physical work. Each later capability expansion requires its own governed change set and receipt.
