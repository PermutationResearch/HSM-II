# Zeron connector verification — 2026-09-07

The operator rejected Services as an administrator setup screen. This revision
changes the account experience and fixes the gap between OAuth persistence and
agent tool execution. Provider registration remains an installation dependency;
no live Google or Microsoft account was connected in this verification.

## Product behavior

- **Connectors → Accounts** lists familiar account apps, with account identity,
  connection health, search, and simple filters. **Advanced → Developer** keeps
  custom MCP servers and other integration setup separate.
- Connect opens the selected provider's approval URL directly. Native progress,
  callback, cancel, expiry, retry, and saved-account presentation use the
  existing Company OS authority. The user is not sent to Company Console.
- Missing publisher registration produces one short installation message.
  Administrator details and permissions/activity are disclosed on demand.
- The effective catalog includes Outlook and all ten reviewed OAuth identities,
  even on the older eight-entry registry seed. Company overrides, including
  disabled entries, take precedence.
- Nine account apps supply 16 reviewed read-only tools. OAuth saves the account
  and installs those tools atomically. Every call requires an explicit account
  UUID chosen from discovered account identities. The normal admitted tool
  execution, credential broker, and receipts remain in the call path.
- Google Ads has zero native account tools here and requires its separately
  configured developer-token/Executor integration. No send, delete, publish,
  document edit, or other new provider write tool is advertised.
- Reconnect invalidates old refresh claims. Token/client reads use one claimed
  credential version; final activation rechecks connector availability.
  Token refresh preserves native data-access verification and supplies a
  token-bound version for subsequent health updates.
- Outlook, Gmail, Drive, Calendar, Analytics, and YouTube check a minimal data
  API before recording checked access. Docs, Sheets, and Slides remain
  unverified until a caller-selected document read succeeds. 401 requests
  reconnect; 403 records a permission problem; document 404 does not revoke
  the account.

The preceding Home/composer, agents, and workflow changes are retained. This
revision boots into the company Home screen and keeps the same task context
when opening Connectors.

## Installed artifacts

- Native source: independent Git repository `external/company-os-desktop`.
- Application: `/Users/cno/Applications/Company OS.app`.
- Desktop hash and final API hash are recorded in the final evidence below.
- Desktop build command, from the desktop repository:
  `RUSTC_WRAPPER= CARGO_PROFILE_DEV_DEBUG=0 cargo build -p company-os-desktop --offline`.
- API build command:
  `RUSTC_WRAPPER= bash scripts/cargo-reliable.sh build --bin hsm_console --offline --config 'profile.dev.package.hyper-stigmergy.debug=0'`.
- Installer verifies its ad-hoc signature and preserves
  `/private/tmp/company-os-desktop-review/Company OS before UX.app`.
- API updates use the existing supervisor, existing configuration, and existing
  schema. No unrelated pending migration was applied.

## Checks performed

| Check | Evidence |
| --- | --- |
| Native Company UI (`company::`) | Final source: 36 passed, 26.56s build |
| Native CompanySurfaces | 38 passed, including six OAuth/readiness RPC fixtures |
| Canonical account catalog / identity | 4 production-module tests passed |
| Provider request construction | 5 extracted production-helper tests passed |
| Provisioning SQL | Passed on isolated Postgres temporary tables; two accounts, no duplicate tools, source conflict preserved, full rollback |
| Reconnect SQL race | Passed: old refresh claim cleared, generation advanced, stale write affects zero rows |
| Renewal access evidence | Passed: native token renewal leaves unverified access NULL and records separate refresh time |
| Root library check | Passed; existing unused `resolve_document_brand_profile` warning |
| Root OAuth suite | Not run: wrapper exit 78; free space below required 24 GiB |
| Mutation authorization inventory | 442 routes; zero classification errors, undiscovered helpers, or review required |
| Drift and shared-tree guards | Exit 0; existing generated-file warning and three unrelated migration warnings |

Regression tests were shown red with the relevant fix disabled in an isolated
copy: missing Outlook catalog entry, overwritten company override, absent
account choices, null Microsoft `mail` fallback, missing account selection,
account ID leaking into provider arguments, stale refresh overwrite, and refresh falsely marking access Connected. The
restored catalog and request tests passed; the fixed reconnect SQL fixture
passed. These tests do not contact live providers.

The initial native fixture run had 23 passes and 15 socket-permission failures
(`Operation not permitted`). The compiled test binary passed all 38 with
loopback permission. A production-schema provisioning probe failed before
fixture writes with Postgres `42501: permission denied for function
company_set_tenant_context`. The successful SQL probe uses only isolated
**temporary tables**, so it does not establish production RLS/admission or
vault correctness.

Four database-backed OpenAPI account/health tests and five OAuth provider
contract tests remain unexecuted in the monolithic root harness. Earlier
same-task dependency-free OAuth session fixtures passed seven tests. Live
consent, provider refresh, and an actual mailbox read remain unverified.

## Live checks

- The installed app booted Home normally and opened the native Connectors view.
- Read-only catalog GET returned HTTP 200 with 16 unique catalog entries,
  including ten account apps and 16 reviewed native operations across nine apps.
- Native Refresh loaded Outlook, Gmail, Drive, Calendar, Docs, Sheets, Slides,
  Analytics, YouTube, and the sign-in-only Google Ads entry.
- At the end of the initial implementation, authenticated Google/Microsoft
  readiness was `supported=true, ready=false`. The later provisioning results
  below supersede that configuration status.
- Additional final desktop walkthrough evidence is recorded below.

## Remaining deployment requirement

Company OS needs its own Microsoft/Google OAuth app registrations and compatible
callbacks. Microsoft registration is now configured as recorded below; account
consent and Google registration remain pending. Configuration and supported operations are documented in
`docs/company-os/DESKTOP_CONNECTOR_SIGN_IN.md`. Do not describe this installation
as having a working live Outlook/Gmail connection until consent and an actual
account read have been observed.

## Shared checkout and resources

Unrelated work was preserved. The known migration warnings concern
`20260905020000__run_ledger_rebase_after_durable_cancel_columns.sql`,
`20260905030000__company_configuration_snapshot_timezone_canonicalization.sql`,
and `20260906010000__company_run_quality_verdicts.sql`. The generated-file warning
concerns `web/company-console/architecture/measured.generated.ts`.

The disk guard refused the full test link at 734288 KiB free. Only superseded
root library artifacts produced in this session were removed for the final
rebuild; source, company records, credentials, and rollback binaries were kept.
The earlier same-task global receipt coverage check failed on shared drift in
unrelated run-control/pause routes; no global baseline was changed to hide it.


## Final build evidence

- Installed desktop SHA-256:
  `cf354d081a0fa841dfb87184355eeb3d3e4f8a6a93c5821f7b8570f9f2a4536e`.
- Final desktop build passed in 27.31 seconds; signature verification passed.
- API SHA-256:
  `acd908bcf10f90a3fdbf5cedda248740682d65c78c855443ea51aa02dbc5d71c`.
- Final API build passed in 2m58s; its existing supervisor restarted the idle
  service. Read-only catalog/readiness checks passed after the restart.
- Final code review found no remaining blockers in the token/version/health
  fixes. That statement is source-review evidence, not live OAuth evidence.

- Final native walkthrough: Accounts shows Outlook and the Google app list;
  Outlook details describe mailbox read/search with read-only access, and
  administrative requirements remain secondary. Advanced shows the separate
  custom/community-server actions and other credential-based integrations.
- The last CUA launch initially showed Loading while its window was in the
  background. Bringing it to the foreground displayed Home; no resize or
  framework patch was needed. This is recorded as observed behavior rather
  than a proven backend startup failure.

- At approximately 900 pixels wide, the account list and Outlook detail remained
  readable. The original width was restored. **Check again** completed inside
  Zeron and continued to report missing provider configuration. The app was left
  open on Outlook in Accounts, with administrator details collapsed.

- Latest shared-tree doctor: exit 0, zero fatal conditions, four warnings. The
  fourth is an unrelated new `.github/workflows/company-os-credential-boundary.yml`
  file absent from `origin/main`; the three migration warnings remain.

## OAuth provisioning follow-up

- Inspected the canonical environment files without displaying credential
  values. Neither provider had an OAuth registration configured there. No
  Google/Azure/1Password CLI or matching cloud CLI configuration was present.
- Existing Chrome sessions provided Google Cloud access and Gestion Velora
  Microsoft Entra administrator access. The in-app browser's Google session
  was signed out; that did not establish that provider administration was blocked.
- Created Google Cloud project `company-os-velora` with display name Company OS.
  Its consent form is prepared for Company OS; Internal audience is disabled
  for this project. External starts in Testing with an explicit test-user list.
  Audience selection remains blocked by automatic approval review pending the
  user's approval; no Google OAuth client or account connection was created.
- Prepared Google's API activation form for Gmail, Drive, Calendar, Sheets,
  Docs, Slides, Analytics Admin, YouTube Data v3, and Google Ads. The form
  explicitly targets `company-os-velora`. Automatic approval review rejected
  activation pending explicit approval of that set. None were enabled by this
  follow-up. Google Ads additionally requires its developer token/integration.
- The operator answered **Leave Google pending** to the bundled Google setup
  request. Do not continue Google audience/API/client/account setup without a
  later instruction to resume it. The separate Outlook permission request has
  not been answered.
- Created Microsoft Entra application Company OS in Gestion Velora's tenant,
  with a native/public-client callback
  `http://127.0.0.1:43821/connector/callback`. The registration is single-tenant;
  an earlier multitenant/personal-account proposal was rejected by automatic
  approval review and was narrowed before creation.
- Saved the Microsoft client ID, tenant ID, and callback in the existing
  ignored `.env`, atomically, with mode 0600 and a protected pre-edit backup.
  Existing configuration values were preserved. No Microsoft client secret is
  needed for this public-client flow.
- Prepared delegated `User.Read`, `Mail.Read`, `openid`, `email`, and
  `offline_access` permissions. Saving the additional permission requirements
  was rejected by automatic approval review; the form remains pending.
  No tenant-wide admin consent was granted, and no account consent was completed.
- Authenticated readiness probe passed: Microsoft `supported=true, ready=true`,
  no missing setup variables; Google `supported=true, ready=false`, missing
  client ID and secret. The existing supervisor's current API process loaded
  the saved settings; this follow-up did not terminate or restart the service.
- CUA inspected the installed desktop: Accounts → Outlook shows **Connect**,
  “Continue with Microsoft in your browser to approve access,” and **Not
  connected**. The screenshot confirms the native entry point and honest state;
  it does not establish a completed OAuth flow.
- No production code or installed binaries were changed by this follow-up.
  Builds and unit tests were not rerun for this configuration-only change.
  Actual provider consent, token refresh, and an admitted mailbox read remain
  unverified. The provider tabs are preserved for the pending approvals.
- Follow-up checks: protected configuration source/precedence check passed;
  whitespace checks passed for all three edited documentation files;
  `agent-red-squigglies.sh` exited 0 with the existing generated-file warning;
  `shared-tree-doctor.mjs --attribute` exited 0 with zero fatal conditions and
  the same four warnings listed above.
- Source-only audit of the six non-account entries found separate bearer,
  API-key, or custom MCP paths for Slack, GitHub, Notion, Stripe, BaseLayer, and
  generic OpenAPI. No complete native OAuth authorization flow exists for them;
  Google/Microsoft configuration does not activate them. No credentials or
  provider registrations for those entries were changed by this follow-up.
