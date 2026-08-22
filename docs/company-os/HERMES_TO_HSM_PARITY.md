# Hermes To HSM Parity

HSM-II does not embed Hermes as its operating spine. Company OS owns tasks,
memory, policy, execution, artifacts, and receipts; Hermes behavior is measured
as an import or compatibility source.

The machine-readable ledger is
`config/hermes-hsm-parity.v1.json`. It records one status per capability and
links every claim to implementation and proof files. Run:

```bash
node scripts/hermes-hsm-parity-audit.mjs
node scripts/imported-hermes-skill-proof.mjs --check
```

Statuses are evidence levels, not roadmap percentages. In particular,
`integration_proven` means deterministic components were exercised together;
it does not mean a credentialed production side effect occurred. Live Telegram,
Discord, Slack, provider, media, and voice actions remain explicit operator
gates.

Imported skill proof is similarly layered. The generated report executes
structural integrity, HSM activation/materialization, and one explicit offline
fixture against every repo-local Hermes import, binding each result to a
content hash. Executable packages run safe local syntax or behavior paths;
documentation-first packages validate their exact imported file inventory,
frontmatter identity, and documented anchor. The resulting `121/121` is an
offline artifact/fixture result, not credentialed provider delivery, live
transport parity, or promotion evidence.
