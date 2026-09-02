# Agent runtime hardening

Active project to close the gaps found by the 2026-08-30 HSM-II agent-runtime architecture fitness audit. The acceptance bar is one canonical, embeddable, crash-recoverable runtime contract with ACP-native handoff, measured prompt/schema overhead, compaction-safe recall, provider-semantic continuity, kernel sandbox evidence, and retired or explicitly isolated legacy control loops.

Current verified state:

- Reusable session checkpoints, deterministic continuation/fork/recovery, consume-once claims, and an atomic file-backed resume store are implemented.
- ACP stdio can save, load, validate, consume-once claim, restore, and generation-advance provider sessions under host-verified workspace, principal, and policy authority.
- Prompt/schema overhead, repeated compaction preservation, scoped spilled-output recall, and OpenAI/Anthropic reasoning continuation have executable tests.
- Company Console AgentChat now executes directly through `ProviderTurnExecutor` with registry-backed governed tools, shared provider/tool run-scope journals, gateway-owned provider authority, exact policy-evidence composition, and existing prompt receipt/settlement boundaries.
- Runtime, transport, and CLI/ACP suites were green on 2026-08-30.

Open gates:

- Prove the new Linux workspace/entry device+inode binding and existing cancellation/escape matrix on Linux; macOS managed-sandbox restrictions are not valid positive evidence.
- Prove the AgentChat cutover against a live Company OS database/provider fixture and decide whether remaining non-canonical `/agent` consumers are retired or explicitly isolated.
- Turn evals into release gates across empty/deferred/full tool surfaces and hosted/local/mid-tier model classes.
- Audit ACP as a thin interoperability adapter while keeping identity, effects, receipts, capabilities, and workspace checkpoints Company OS-owned.
