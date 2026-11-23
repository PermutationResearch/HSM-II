# Corpus dataset readiness

The private Codex/Claude corpus is **not ready** for fine-tuning, preference
optimization, or trajectory export. Search and aggregate analysis are useful
now; training requires stronger source, rights, label, and contamination
evidence.

The machine-readable state is
[`config/ai-corpus-dataset-readiness.v1.json`](../../config/ai-corpus-dataset-readiness.v1.json).
Validate it with:

```bash
node scripts/validate-ai-corpus-dataset-readiness.mjs
```

The validator derives `ready` from every required gate. It refuses export when
any required gate is non-passing and rejects evidence containing private
absolute paths or credential-shaped strings.

## Current blockers

- Retained artifacts predate the 2026-11-19 redaction rules (vendor tokens,
  JWTs, cut-off private-key blocks, credential-named keys, personal contact
  details). They must be re-normalized and re-verified.
- Representative adapter-fidelity sampling is not retained.
- Licensing, proprietary-code, personal-data, third-party-content, and
  retention-rights review is incomplete.
- Search content hashes are not a training deduplication policy.
- Successful, unsuccessful, corrected, and disputed outcomes are not reviewed
  labels.
- User corrections are not yet provenance-bound preference pairs.
- No conversation-grouped train/validation/held-out split or contamination
  audit exists.

## Governed route to readiness

1. Sample each retained adapter/source for fidelity and branch/tool-event correctness.
2. Complete privacy, rights, licensing, and retention review.
3. Deduplicate at conversation and example level without crossing split groups.
4. Label outcomes and preference pairs with independent review and provenance.
5. Freeze conversation-grouped train, validation, and held-out eval splits.
6. Re-run redaction and contamination gates, then update the readiness manifest
   with evidence.
7. Export only after every required gate passes; remote processing still needs
   separate explicit authority.

No training examples, preference pairs, or remote uploads were created in the
current corpus program.
