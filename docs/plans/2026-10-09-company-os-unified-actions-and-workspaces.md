# Unified actions and resumable workspace delivery

Scope: extend existing command authority and thread-session storage; no new execution ledger or migration.

1. Shared semantic catalog and awaitable process-local action handles. CLI, MCP and cockpit use the same catalog; Tern palette invokes the CLI. Registered commands retain host admission and durable execution receipts.
2. Evidence-based readiness snapshot: service health, company login, selected company, provider account, model access, worker credentials. Unknown means unobserved; historical evidence and launcher exit do not establish successful model replies.
3. Deterministic scenarios exercise readiness admission and visible projection, plus view parking/CAS persistence. Browser verification checks the authored routes.
4. One cockpit attention projection combines existing operator inbox, pending workflow approvals and completed task records. Navigation is inspect-only; approval remains in existing governed surfaces. Personal review acknowledgements persist in existing thread sessions with revision CAS, keyed to the recorded run when available; they do not mutate task execution.
5. Task workspaces persist presentation state in shared thread sessions with revision CAS. Parking retains references and does not issue pause/resume commands.
6. Read-only recovery shows launcher-lock process ownership, renderer availability and historical migration/log evidence; it never kills processes or reclaims locks.
7. Boards, counts, notebooks and attachment-reference comparisons derive from current task records. Reference equality is not content equality.

Boundaries: process-local handles do not survive caller restart; durable command receipts do. Local workspace start is available only through the trusted CLI, not a remote MCP mutation. Current provider identity, quota, selected-model access and worker credentials remain unknown until live evidence exists. Native desktop command palette and existing Tern cockpit block rendering are separate integrations; the Tern palette actions use the shared CLI, while console cockpit uses its protected diagnostic route. No new database migrations or automatic provider retries.

## Verification evidence

- Service build passed; 63 action/client tests and 46 CLI tests passed. Receipt regressions failed with validation removed and passed after restoration.
- Console typecheck and scoped lint passed. Readiness/account, workspace-revision and blocked-inbox regressions proved red with their fixes removed.
- New model/scenario suites: 22 tests passed covering readiness, parking, CAS, personal review acknowledgement and new-run review identity.
- Real console browser with deterministic external fixtures: readiness harness 7/7 passed at `/workspace/operate`; workspace browser 1/1 passed park, reload and restore, two presentation PUTs only and unchanged running execution. Both checked mobile width 390px with no page errors or overflow.
- Elevated live action refresh: API/database/console verified; runtimeReady true, ready false; login/company/provider/model/worker unobserved. Lock live PID 53517; a live PID does not establish run ownership.
- Tern plugin list reports companyos window ready. Start was not rerun because existing services were healthy.
- Shared-tree doctor: zero fatal, seven existing migration warnings. Drift guard: TypeScript passed with three existing shared warnings. Commit hooks unavailable: pre-commit framework not installed. No commit/push.

Browser proof: `/private/tmp/company-os-task-workspace-verified.png`. Artifact comparisons compare recorded references, not contents. Related record views are linked; durable detached action jobs and native desktop palette integration remain outside this implementation.
