# Zeron / Company OS live QA — October 13, 2026

**Result: live chat is blocked. Component tests pass; the platform is not verified end to end.**

Tested the installed `/Users/cno/Applications/Company OS.app` (0.2.100, executable dated October 9), the local API at port 3847, Console at port 3050, and current OptChat/OpenUI/SVG source. The installed app predates some current changes. This report does not certify a newly built desktop.

## Findings

| # | Severity | Finding | Evidence / disposition |
|---|---|---|---|
| 1 | High | Native and Console chat reject principal credentials | Native retry: run admission HTTP 401; Console task creation HTTP 401. Neither returned the requested assistant answer. Open. |
| 2 | High | Saved desktop model ID is outside the governed catalog | Initial native send rejected `company-os-policy`. Selected the current catalog policy entry and retried; the retry reached admission and then hit finding 1. Saved-default migration remains unverified. |
| 3 | High | Local API was down; disk exhaustion is recorded | Prior runtime log contains database `No space left on device` and logging `ENOSPC`. API recovered using the installed runtime without building or migrating. Free space subsequently fell to about 510 MiB. Recurrence risk remains. |
| 4 | High | Provider readiness is insufficient | ReadCompanyControl reports ChatGPT subscription disconnected, model access failed, worker credentials stale/unknown. Startup logs also record OpenRouter HTTP 402 `Insufficient credits`. These startup errors are not attributed to the later native chat, which failed before provider execution. |
| 5 | Medium | Lessons cannot read decision evidence | Native Lessons says “Decision evidence isn't available to this account” and asks for administrator access. Expected policy denial versus stale credentials is unresolved. No permission was expanded. |

There are four high and one medium findings. Findings 1, 4, and 5 may share an authentication cause; the evidence does not establish that they do.

### Reproduction: native chat

1. Open the installed app, Home → Company AgentChat.
2. Send: `QA smoke: reply exactly ZERON_QA_READY. Do not call tools or modify company records.`
3. With the saved Company OS policy selection, observe: `harness protocol error: model \`company-os-policy\` is not in the governed catalog for CompanyOs`.
4. Open the model picker and select the catalog Company OS policy entry rather than the retained selected-only entry.
5. Send: `Reply exactly ZERON_QA_READY. Do not call tools or modify records.`
6. Observe: `harness protocol error: Company OS run admission returned HTTP 401: invalid, expired, revoked, inactive, or ambiguous principal token`.

Expected: the exact assistant answer plus governed run evidence. Actual: terminal error, no assistant answer. QA chat ID: `5e1a632a-6e69-47ad-ae23-318e4896a6c5`.

![Native chat admission failure](screenshots/native-chat-admission.jpg)

### Reproduction: Console chat

1. Open `http://127.0.0.1:3050/workspace/start`.
2. Submit: `Desktop QA smoke: reply exactly ZERON_QA_READY. Do not call tools, create tasks, or change company records.`
3. Observe “Work stopped safely” and `invalid, expired, revoked, inactive, or ambiguous principal token`.
4. Runtime log records task creation HTTP 401. Browser console inspection at page readiness returned no warning/error entries; the visible request failure is still a functional failure.

![Console chat admission failure](screenshots/console-chat-admission.jpg)

## Recovery performed

- Opened the canonical installed app by absolute path. Bundle ID alone is ambiguous because rollback copies share it.
- Started/reused the existing Company OS stack with `HSM_COMPANY_OS_SKIP_BUILD=1`, `CARGO_TARGET_DIR=$HOME/.company-os-desktop/runtime-target`, `HSM_COMPANY_OS_AUTO_MIGRATE=0`, `HSM_COMPANY_OS_DESKTOP_MANAGED_RUNTIME=1`, and `HSM_COMPANY_OS_ALLOW_DEGRADED=1` through `scripts/company-os --no-open`.
- Confirmed API/Postgres health, Console availability, authenticated selected-company read, and authenticated local desktop RPC. Restarted the desktop normally to reconnect it to the recovered stack. Existing conversation history remained visible.
- Selected a valid catalog model for the QA retry. No source code, credentials, permissions, or migrations were changed. No commit or push was made.
- Left the desktop open on the reproducible QA error and the local stack running.

## Passing verification

141 distinct focused tests passed across the following suites. Repeated suite runs are not counted twice.

| Check | Result | What it establishes |
|---|---|---|
| `npm --prefix services/companyos-durable test` with localhost access | 80 passed, 0 skipped | OptChat selected/frozen views, batching, storage/reopen, transfer, HTTP/terminal parity, cancellation, and child-work recovery under test fixtures. |
| `npm --prefix integrations/company-os-openui test` | 24 passed | Parsing/compilation, partial streaming, malformed input rejection, bounded interaction, bridge isolation and form admission. |
| Console `npm run test:openui` Markdown/security portion | 16 passed | Prose/fence coexistence, citation support, inert links and remote image restrictions. |
| Console `npm run test:openui:host` | 12 passed | Tenant scope, persisted drafts, revisions, replay, queue identity and storage integrity. |
| Current production SVG prefix functions and their tests, extracted unchanged and compiled with Rust 1.97 plus the existing roxmltree library | 2 passed | Preview growth only at complete XML children; malformed XML and active declarations refused. Does not test native paint or image sanitization end to end. |
| Desktop `scripts/verify-openui-document.sh` | 3 passed | Exact current Rust document builder; opaque sandbox, inert source and acknowledged host events. GPUI theme replaced by the script's documented fixed palette. |
| Console/native browser fixtures in installed Chrome | 4 passed, 0 skipped | Charts and data table; partial stream/finish; narrow viewport; malformed recovery; offline calculator/map/3D controls; native draft restoration and queued events. |

Final browser command, from `web/company-console`:

```sh
PLAYWRIGHT_CHROMIUM_CHANNEL=chrome \
COMPANY_OS_OPENUI_NATIVE_DOCUMENT=/tmp/zeron-qa-revenue-current.html \
COMPANY_OS_OPENUI_INTERACTIVE_NATIVE_DOCUMENT=/tmp/zeron-qa-native-current.html.compiled.html \
COMPANY_OS_OPENUI_COMPILED_DOCUMENT=/tmp/zeron-qa-native-current.html.compiled.html \
node --test scripts/openui-browser.test.mjs scripts/openui-native-compiled-browser.test.mjs
```

Both native documents were generated in this session by `external/company-os-desktop/scripts/verify-openui-document.sh`, using the matching revenue and interactive fixtures. Browser execution of native documents is not a running WKWebView smoke.

### Initial test setup failures

- The first durability run passed 78 and failed 2 because the sandbox refused localhost `listen` with EPERM. With networking enabled, all 80 passed.
- The first browser run failed because Playwright's bundled Chromium executable was absent. Installed Chrome worked.
- Intermediate native browser runs timed out when given a read-only document in place of a compiled host, or an interactive fixture where the test expected the revenue fixture. Correcting those harness inputs produced the final 4/4 pass. These timeouts are not reported as product defects.

## Coverage and limits

- Native Home/readiness and Company AgentChat exercised; model picker and error states verified visually.
- Agents roster loaded with company agent records. Connectors navigation opened its account/filter controls. Workflows and Skills navigation were exercised, but their content/functionality was not fully verified. Lessons displayed an access denial.
- Existing chat history was visible after desktop restart. This does not establish OptChat layout preservation for a successful live desktop turn.
- No successful real model reply, live incremental SVG in the installed app, live interactive OpenUI answer, durable Surface publish/restart/replay, provider cache-hit measurement, OAuth consent/refresh, external connector action, or approval-to-effect flow was verified.
- No full desktop rebuild, full Rust workspace suite, market-readiness gate, or release certification was performed. Disk headroom and live credential/provider failures prevent a meaningful full-platform certification.
- Shared-tree doctor: passed with 0 fatal issues; warned about unrelated untracked migration `20261012020000__outside_agent_consent.sql`. Preserved shared staged/unstaged work.
- Post-edit drift guard: passed TypeScript safety for 807 source files and 11 strict configurations; exit 0 with two warnings about pre-existing shared generated-file/onboarding changes outside this report's scope.
- Pre-commit and pre-push hooks: skipped because no commit/push was requested or performed.

## Next runnable actions

1. Restore disk headroom without deleting shared work, histories, or database files.
2. Reconnect the existing company principal/worker through the supported identity flow, then verify both authenticated reads and run admission. Do not disable principal checks to make chat pass.
3. Connect an authorized working provider account. Resolve the OpenRouter credit issue if using that lane, or use the existing subscription/local lane after its readiness succeeds.
4. Fix or migrate retained `company-os-policy` defaults, build/install the current canonical desktop, and repeat the native two-turn smoke.
5. On that successful chat, request an SVG with several complete root children and an interactive OpenUI visual; observe partial growth, controls, completion, and reopen persistence in the actual app.
