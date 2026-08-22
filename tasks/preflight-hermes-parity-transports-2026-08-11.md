# Preflight: HSM Hermes-Parity Transports And Proof

Goal: deliver real Telegram, Discord, and Slack transports; lifecycle-complete
external adapters; a machine-checked Hermes parity ledger; skill proof
infrastructure; and disposable PostgreSQL gateway E2E evidence.

- Risk 1: this expands runtime surfaces during the consolidation freeze. If it
  introduces a new execution mode, stop that slice and use the required
  governed dependency rather than bypassing the freeze.
- Risk 2: the shared tree and migration stream are highly concurrent. Use
  additive, isolated files and attribute foreign failures before editing
  adjacent code.
- Risk 3: live platform credentials or shared databases could create external
  side effects. Use signed fixtures and disposable infrastructure; keep real
  sends policy-gated.

Abort if: completion requires exposing connector secrets, weakening tenant or
receipt controls, applying untracked schema to a shared database, or sending a
real customer-visible message without explicit authorization.

