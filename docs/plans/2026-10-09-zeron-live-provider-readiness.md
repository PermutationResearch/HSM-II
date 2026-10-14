# Zeron live provider and worker readiness

The desktop refresh now checks the company-bound provider selection instead of leaving provider, model, and worker rows as placeholders.

- `scripts/company-os-provider-readiness.mjs` reads a private selection at `<auth home>/company-os-tenants/<company id>.provider.json`. Its schema is `hsm.company_os.provider_selection.v1`, with `company_id`, `harness` (`codex` or `omp`), `provider` (`openai-codex`), `expected_account`, and optional `model`. The account is an operator-selected expectation, never inferred from a successful login exit. This selection configures readiness; it does not override a chat's model picker.
- The installed Codex app server refreshes and reads its account, lists current visible models with bounded pagination, and reads current rate limits. The subprocess receives only its provider login context; Company OS bearer and principal tokens are excluded. Its lifetime is owned and joined. Wrong accounts, unsupported models, exhausted quota, and unavailable probes remain distinct outcomes.
- Model access means the selected model is visible and the live account quota check permits ordinary usage. It does not mean a chat reply succeeded. Shared action completions continue to carry `chatReplyVerified: false`.
- Authenticated `GET setup-readiness?live_credentials=true` adds a bounded worker-provider credential probe. It uses the API process's actual worker configuration and OpenRouter key, rather than a saved human token or old worker run. The provider receives a read-only key-info request. The response exposes only a fixed status/message/source/time. Historical setup checks and their overall readiness retain their existing meaning.
- Worker credential acceptance proves credential validity, not credits, task admission, delegated grants, or successful worker execution. Credentials for unsupported providers/custom endpoints remain explicitly unverified.

The existing native action bridge runs these source-checkout scripts, so the provider checks require no GUI rebuild. The worker endpoint requires an API rebuild and supervised restart.

Verification commands:

```sh
node --test scripts/company-os-provider-readiness.test.mjs scripts/company-os-readiness.test.mjs web/company-console/scripts/workspace-readiness.test.mjs
node scripts/company-os-readiness.mjs --json
bash scripts/agent-red-squigglies.sh
node scripts/shared-tree-doctor.mjs --attribute
```

The projection regression failed before integration and passed afterward. Provider tests exercise wrong-account selection, unsupported models, exhausted/refused quota, missing quota evidence, company mismatch, redaction, real NDJSON subprocess pagination, provider-only environment, and joined shutdown. Four isolated Rust HTTP tests exercise worker credential acceptance, 401/403 rejection, unavailable/malformed responses, and response size limits; the rejected-key regression was proven red/green in an isolated copy.
