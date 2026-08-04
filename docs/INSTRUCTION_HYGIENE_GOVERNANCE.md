# Instruction Hygiene Governance

Instruction hygiene is proposal-only. The scheduled personal-agent pass may ask
an LLM to compress an instruction file, but it cannot replace `AGENTS.md`, an
agent briefing, a skill, or any other instruction file.

Each proposal is written under:

```text
<HSMII_HOME>/memory/hygiene-proposals/<proposal-id>/
  proposal.json
  candidate.md
  proposal.diff
```

`proposal.json` binds the source and candidate SHA-256 digests, proposer,
relative target path, protected-rule digests, and validation result. Canonical
`AGENTS.md` paths are marked explicitly. List proposals with:

```bash
cargo run --bin hsm_hygiene -- list
```

## Separate-verifier workflow

The verifier must generate and retain their Ed25519 private key outside any
directory writable by the autonomous agent. The trusted-verifier policy must
also be operator-controlled. The CLI rejects either trust artifact when it is
inside `HSMII_HOME`.

```bash
cargo run --bin hsm_hygiene -- keygen \
  --verifier reviewer-name \
  --signing-key-output /operator-controlled/reviewer.key \
  --trusted-verifier-output /operator-controlled/trusted-hygiene-verifiers.json

cargo run --bin hsm_hygiene -- sign \
  --proposal /path/to/proposal.json \
  --verifier reviewer-name \
  --signing-key-file /operator-controlled/reviewer.key

cargo run --bin hsm_hygiene -- apply \
  --proposal /path/to/proposal.json \
  --approval /path/to/approval.json \
  --trusted-verifiers-file /operator-controlled/trusted-hygiene-verifiers.json \
  --backup-root /operator-controlled/hygiene-backups
```

Signing fails when the verifier is the autonomous proposer or protected rules
were deleted or paraphrased. Applying independently rechecks the signature,
proposal hash, source hash, candidate hash, target containment, and protected
rules. Source drift or candidate tampering requires a fresh proposal and review.

Before replacement, apply creates and verifies a unique backup in the required
operator-controlled backup directory outside `HSMII_HOME`. Backup failure stops
the operation. The final replacement is atomic, and an `applied.json` receipt is
written beside the proposal.

The verifier signature proves control of a configured private key. It is only
as strong as the storage boundary around that key and the trusted-verifier
policy; neither should be placed in an agent-writable workspace.
