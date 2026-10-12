# Company OS maturity gates

Company OS has nine published maturity claims. Their canonical definitions are
in `config/company-os-maturity-gates.v1.json`; the verifier is
`scripts/company-os-maturity-report.mjs`.

The gates exist to prevent a narrow green check from becoming a broad product
claim. Unit tests, a healthy API, a correctly settled run, or a convincing demo
can support a gate, but none of them silently proves customer release readiness,
retrieval quality, connector operability, or safe production promotion.

## The nine gates

| Gate | Treatment |
| --- | --- |
| Customer desktop release | Eliminate the gap with signed clean-machine lifecycle evidence. |
| Approval and projection coverage | Eliminate the gap for every release-supported capability. |
| Explicit connector lifecycle | Preserve consent; productize setup, health, recovery, and revocation. |
| Memory capture and source coverage | Preserve deliberate writes; expose omissions, provenance, and honest misses. |
| Measured memory retrieval quality | Prove grounding, freshness, abstention, isolation, latency, and cost on versioned company cases. |
| Governed eval-to-runtime activation | Keep eval winners inert until exact reviewed activation and rollback. |
| Governed trace-to-skill and policy promotion | Keep trace-derived changes inert until rerun, evaluation, independent verification, and approval. |
| Cross-harness broker conformance | Keep Pi and OMP on broker/ACP and prove the same contract across Codex, Claude Code, Pi, and OMP. |
| Integrity/quality separation | Always report truthful execution settlement separately from result quality. |

## Evidence contract

Each gate has a file named `<gate_id>.json` in the evidence directory. The file
must conform to `schemas/company_os_maturity_evidence.v1.json` and include:

- the exact maturity-manifest SHA-256;
- the exact release subject (`source.tree_digest` from the release manifest);
- generation and expiry timestamps;
- a top-level pass/fail/unknown status;
- one entry for every requirement declared by the gate; and
- at least one proof artifact per requirement, addressed by a relative path and
  SHA-256;
- provenance naming the source revision, command, run URI, and environment;
- Ed25519 signatures from a trusted producer and an independent verifier over
  the entire evidence document, including artifact digests and signer roles.

Proof paths cannot be absolute or escape the evidence directory. The verifier
reads each proof file and recomputes its digest. A pointer to a missing or
changed file cannot make a gate pass.
For `connector_lifecycle.provider_canary`, `evidence_kind` must be
`provider_sandbox` or `live`. Signers attest that every supported connector was
actually exercised with credentials against that provider. Offline fixtures
remain useful for CI but cannot establish supported status.

Example shape:

```json
{
  "schema": "hsm.company_os.maturity_evidence.v1",
  "gate_id": "integrity_quality_separation",
  "manifest_digest": "sha256:<digest of config/company-os-maturity-gates.v1.json>",
  "subject": "sha256:<release source.tree_digest>",
  "generated_at": "2026-09-06T12:00:00Z",
  "expires_at": "2026-09-13T12:00:00Z",
  "status": "pass",
  "provenance": {
    "source_revision": "<tested source revision>",
    "run_uri": "<immutable CI or clean-machine run URI>",
    "command": "<exact verification command>",
    "environment": "<runner image or supported clean-machine target>"
  },
  "attestations": [
    { "role": "producer", "key_id": "<approved producer key>", "signature": "<base64 Ed25519 signature>" },
    { "role": "verifier", "key_id": "<approved verifier key>", "signature": "<base64 Ed25519 signature>" }
  ],
  "checks": [
    {
      "id": "two_axis_contract",
      "status": "pass",
      "summary": "The shared result contract exposes independent verdicts.",
      "artifacts": [
        {
          "path": "integrity-quality/two-axis-contract.json",
          "sha256": "sha256:<proof file digest>"
        }
      ]
    }
  ]
}
```

The example is intentionally incomplete because the canonical manifest, not
this document, owns the full requirement list.

## Signer trust and release baseline

`config/company-os-maturity-signers.v1.json` is an independently controlled
release input. It starts with no trusted keys, so release proof cannot pass
until the release owner enrolls real producer and verifier public keys. Do not
enroll locally generated test keys to bypass that requirement. Each entry has
`key_id`, `role` (`producer` or `verifier`), `principal`, `public_key` (Ed25519
SPKI PEM), `gate_ids`, and optional `revoked: true`. Distinct key IDs alone do
not prove independence: both principals and public keys must differ.

The approved release workflow must protect this registry, the maturity
manifest, and verifier code from candidate/evidence authors. Review additions,
scope changes, and revocations outside the evidence producer. Pin those inputs
from the approved release workflow; a signature cannot protect a verifier or
trust registry that the evidence author can replace. The verifier accepts no
public key supplied inside an evidence artifact and exposes no CLI signer
override. The JavaScript API accepts a registry for controlled embedding/tests;
an embedding host owns that same trust boundary.

To sign, populate all provenance, checks, and both `{role, key_id}` entries.
`attestationPayload(evidence)` from
`scripts/company-os-maturity-attestation.mjs` returns the UTF-8 bytes: recursively
sorted object keys, preserved array order, no whitespace or trailing newline,
and the `signature` fields omitted only from the top-level attestation entries.
Both parties sign those same bytes using Ed25519 and append base64 signatures.
The independent verifier must inspect the immutable run and results before
signing. Private keys stay in each signer's credential boundary. The aggregator
validates signatures and hashes; the signers remain accountable for whether
the referenced checks actually prove the declared requirement.

`release_baseline.required_ids` pins the minimum product capabilities against
the existing `docs/company-os/supported-capabilities.json`. Desktop and approval
gates fail if any baseline capability is absent, duplicated, or anything other
than `release-supported`, or if the inventory remains blocked. A status-only
downgrade cannot remove an obligation. Changing the baseline requires an
explicit product/security scope review; its new manifest digest invalidates
every old evidence bundle and requires new independent signatures.

`config/company-os-approval-projection-inventory.v1.json` is the binding
closure ledger for that work. It lists every baseline capability in the same
order and records its authority path, bounded projection, customer-native
destination, executable test location, and remaining blockers. As of
2026-09-06, seven rows are partial and five are missing; none is complete.
`scripts/company-os-approval-projection-inventory.test.mjs` rejects omitted,
duplicated, out-of-repository, or paper-complete rows. A row may become
`complete` only when all four evidence links exist, its blockers are empty,
and the release baseline is promoted to `release-supported` in the same
reviewed change.

## Running the verifier

Inspect the current state without converting missing evidence into a skip:

```bash
node scripts/company-os-maturity-report.mjs \
  --release-manifest runs/market-readiness/<run>/release-manifest.json \
  --evidence-dir runs/company-os-maturity/current
```

Require every gate to pass and write a durable report:

```bash
node scripts/company-os-maturity-report.mjs \
  --release-manifest runs/market-readiness/<run>/release-manifest.json \
  --evidence-dir runs/company-os-maturity/current \
  --write runs/market-readiness/<run>/maturity-report.json \
  --strict
```

`scripts/company-os-market-readiness.sh` runs the strict form automatically.
It stores the resulting `hsm.company_os.maturity_report.v1` artifact beside the
other release evidence.

## Collecting review evidence

`scripts/company-os-maturity-evidence-bundle.mjs` copies digest-checked proof
artifacts into a new immutable review directory. Supply a JSON receipt bundle
with schema `hsm.company_os.maturity_receipts.v1`, the exact release `subject`,
the four attestation `provenance` fields, and `checks`. Each check names its
`gate_id`, requirement `id`, `status`, `summary`, `evidence_kind`, `subject`,
`source_revision`, `completed_at`, and relative digest-bound `artifacts`.
Artifact paths must stay inside the receipt directory, including after symlink
resolution. The collector refuses stale, mismatched, duplicate or unknown
checks and preserves the oldest proof timestamp; copying does not renew proof.

```bash
node scripts/company-os-maturity-evidence-bundle.mjs \
  --manifest config/company-os-maturity-gates.v1.json \
  --receipts runs/market-readiness/<run>/receipts.json \
  --output runs/market-readiness/<run>/review-evidence
```

These are unsigned review drafts. Missing checks remain `unknown`, with no
proof artifacts; the collector does not make signatures or infer results from
source files. The strict report still fails until every requirement is proved
and the producer and independent verifier sign the reviewed claims. A synthetic
retrieval corpus or offline broker fixture must be labelled `offline_fixture`;
it cannot establish customer quality or a credentialed provider canary.

## Fail-closed behavior

A gate fails when:

- its evidence file is absent or invalid;
- the manifest or release subject does not match;
- the evidence is expired, from the future, or older than the gate's freshness
  limit;
- the top-level result or any required check is not `pass`;
- a required check is missing or an unknown check is injected; or
- any proof artifact is absent, outside the evidence directory, or has a digest
  mismatch;
- either attestation is missing, invalid, untrusted, revoked, outside its gate
  scope, or shares the other signer's principal or public key;
- a mandatory capability was removed, downgraded, duplicated, or lacks its
  required desktop surface/evidence; or
- a connector provider canary offers only fixture or unclassified evidence.

The report has only `pass` or `fail` at the release layer. Detailed requirement
states retain `pass`, `fail`, `unknown`, or `missing`, so operators can see why
the release is still closed.

The nine-row strict report authorizes only the full nine-gap maturity claim.
The desktop lifecycle candidate is produced earlier by the existing self-serve
desktop program; a desktop distribution decision additionally requires all
applicable frozen product obligations. Passing its lifecycle does not authorize
unevidenced memory, connectors, or harnesses, or the broader maturity claim.

The run trust contract requires all 12 integrity/quality combinations, including
`fail/not_evaluated`, `unknown/pass`, and all `needs_review` combinations. Only
`pass/pass` is eligible for a positive recommendation, with both axes visible.
See Phase 1A of the nine-gap plan for the complete decision table. Miss diagnostics
must not disclose inaccessible source existence. Runtime policy activation
retains the existing pre-activation held-out/canary and human rollback rules.

## Evidence ownership

The gate manifest names the accountable owner and source paths. Evidence
producers remain separate from this aggregator. A test or release workflow must
write proof only for behavior it actually exercised; it must not manufacture
passing evidence from source inspection or a prior run.

In particular:

- terminal settlement evidence feeds execution integrity, not outcome quality;
- LongMemEval supports memory evidence but does not replace company-specific
  retrieval cases and tenant checks;
- ACP/broker tests prove Pi/OMP governance only when those harness rows were
  actually exercised; and
- an eval score never counts as production activation or rollback evidence.
