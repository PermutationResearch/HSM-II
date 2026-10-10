# Harness broker acceptance

`scripts/company-os-harness-broker-acceptance.py` separates installed CLI
readiness from real Company OS broker sessions. It never substitutes the test
signer, a fake executable, or the direct vendor shim for the governed broker.

Collect read-only installed executable hashes/versions and local CLI auth status:

```bash
python3 scripts/company-os-harness-broker-acceptance.py --output /private/tmp/fresh-harness-readiness.json
```

The report intentionally exits 1 and remains blocked. Installed versions and
local login status do not prove server admission, provider eligibility, approval
continuation, receipt delivery, settlement or independent release acceptance.
Pi/OMP remain unknown until their actual broker session is exercised.

A real run additionally requires `--execute --plan /absolute/private-plan.json`.
The plan and each referenced admission file must be owned regular files, mode
0600 (or more restrictive), never symlinks. It contains `api_base` and 1–24
`cases`. Each case specifies:

- exact `company_id`, `principal`, `provider` (`codex`, `claude-code`, `pi`, `omp`)
  and `model`, matching the server-issued signed run-capability grant;
- `admission_file`, holding an `environment` object with the signed grant,
  signature, and canonical broker host-model-binding metadata;
- `scenario`: `normal`, `cancel`, `timeout`, `crash`, `provider_failure`, or
  `approval_continuation`;
- a bounded explicit acceptance `prompt`, `timeout_seconds` from 1 to 120,
  and optional `intervention_after_seconds` for cancellation/crash.

Use existing Company OS admission to obtain each grant and a fresh run identity.
This runner cannot mint, sign, refresh, or broaden a grant. The real broker
verifies its signature, expiry, workspace, scopes, model, policy and credentials.
Adapter executable overrides and alternative verifying-key files are refused.
The runner disables `.env` reconstruction for the broker to prevent fixture
executable overrides; it uses installed harness defaults and existing host login
stores. A model requiring a credential available only in `.env` remains blocked.
Company API bearer and principal credentials remain host environment variables
(`HSM_COMPANY_API_BEARER_TOKEN`/`HSM_COMPANY_API_BEARER` and
`HSM_COMPANY_PRINCIPAL_TOKEN`/`HSM_PRINCIPAL_TOKEN`); do not put them in the plan.

Before provider launch, the runner reads the exact admitted run story using
those credentials. Redirects are refused before any credential can reach a
Location target or provider launch. It then initializes the actual broker ACP process, creates
a session in the one grant-bound workspace and sends the explicit prompt.
Cancel sends ACP `session/cancel`. Crash intentionally kills only the owned
broker process group. A deadline enforces owned-process cleanup; it does not
establish a server-governed timeout by itself. Provider failure and approval
continuation require actual provider/Company OS observations; the runner does
not inject fake transports or automatically approve a permission request.

The immutable report stores protocol structure, frame/diagnostic hashes,
process outcomes, and a bounded secret-free ledger observation with the exact
run-story hash. It does not retain raw credential bytes, prompts, model text,
free-text stderr or grant/signature bytes. Existing reports cannot be replaced.
All live cases remain `needs_review`; the matrix remains blocked until
independent review binds actual admission/model/tool grants, credential
isolation, approval continuation, turn receipts and terminal settlement to the
release. Missing harness/scenario cells remain explicit. This report is a
supporting proof artifact, not a signed maturity-evidence bundle.

Boundary tests:

```bash
python3 -m unittest discover -s scripts -p test_harness_broker_acceptance.py -v
```

Those tests use synthetic grant metadata solely to prove refusal/privacy and
immutable-output boundaries. They are never reported as live harness sessions.

Ledger readback refuses redirects and requires HTTPS for remote origins; plaintext HTTP is accepted only for an explicit loopback host. Credentials are never sent before this origin check.
