# Live Credential Checks

`scripts/company-os-live-checks.mjs` separates local readiness, read-only identity validation, and real outbound side effects.

```bash
node scripts/company-os-live-checks.mjs --json
HSM_LIVE_CREDENTIAL_CHECKS=1 node scripts/company-os-live-checks.mjs --validate --json
```

The validation mode calls only read-only identity/model endpoints: Telegram `getMe`, Slack `auth.test`, Discord `users/@me`, and provider model listings. It never sends a message or incurs a model completion.

The `--send` mode is an admission record only. It requires `HSM_LIVE_SEND_AUTHORIZATION=I_UNDERSTAND_REAL_SIDE_EFFECTS`, an explicit channel, destination, and message, and still does not bypass the channel worker's governed outbox and receipt path. No live send is considered proven until that worker produces a delivery receipt tied to the same company, task, run, and attempt.
