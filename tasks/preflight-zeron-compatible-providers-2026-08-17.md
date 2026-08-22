# Preflight: Zeron compatible providers (2026-08-17)

- Goal: add selectable OpenRouter free-model and local OpenAI-compatible
  harnesses without exposing the supplied credential or bypassing Company OS
  governance.
- Risk 1: shared-tree edits conflict → inspect status and patch only the
  desktop fork files needed for this feature.
- Risk 2: provider schema/stream mismatch → add model-filter, SSE, and local
  loopback adapter tests with bounded/redacted errors.
- Risk 3: low disk/build-cache failure → use `RUSTC_WRAPPER=` and focused
  checks; remove only validated stale temporary build artifacts.
- Abort if: implementation requires passing Company OS credentials, policy
  context, tools, or business data to an ungoverned direct provider.

