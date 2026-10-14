# Zeron native shared actions and task views

Goal: Bring shared cockpit/start operations, dimensional readiness, task attention and presentation bookmarks into the native Company OS desktop.

Implementation:
- Engine-local RPC calls the trusted source-checkout action CLI with fixed identifiers, bounded completion, semantic receipt validation and no renderer-supplied host paths. Synced workspaces cannot control local services.
- Native Home exposes six readiness dimensions, process/recovery evidence and awaited operation identities, including during first-run failures.
- Palette refresh/start resolves to the same Home action method as buttons. Attention navigation opens existing records and supplies no approval authority.
- Home board counts and attention links derive the existing task projection.
- An absent company task projection renders an unavailable state instead of invented zero counts.
- Device-local presentation bookmarks persist company/task/run references, selected reader tab and parked status. Storage must succeed before visible parking changes. Parking never pauses/resumes execution.
- The shared CLI startup adapter explicitly uses a one-shot launcher and parses its labelled status URL. The live native smoke exposed resident monitoring under `--no-open` and a `company-os:` status prefix; both prevented semantic completion.

Verification:
- Full native build passed after correcting two GPUI integration errors (error element ID and first-run context borrow). Final display-correction build passed in 11m05s; existing engine/UI/app warnings remain.
- 26 RPC tests passed. Exact-source isolated harnesses passed seven bridge tests, four readiness tests and four task bookmark/storage tests. Temp-copy red/green checks established runtime-proof and storage regressions without changing production files.
- MCP service build passed; all 16 action-system tests passed, including one-shot startup and refusal of unready status. Temp-copy removal of each startup correction failed the focused test; the production harness passed.
- Live native authenticated RPC refresh succeeded with six checks: service health verified, five account/company/provider/model/worker dimensions unknown. Startup succeeded with `runtime_ready` evidence and `chatReplyVerified: false` (operation `a2e06fa7-0ded-4e10-9c92-fe26487f14c3`).
- Installed native palette visibly exposes refresh, startup and attention navigation. Home refresh rendered the live readiness, recovery paths and completion identity.
- Drift guard passed (793 TypeScript sources, 11 strict configs), with three existing shared-checkout warnings. Shared-tree doctor: zero fatal, seven pre-existing migration warnings. Scoped diff checks passed. No commit/push was requested; those hooks were not run.

Installation:
- Initial signed update installed at `/Users/cno/Applications/Company OS.app`; code-sign verification passed.
- Original app retained at `/Users/cno/.company-os-desktop/app-rollbacks/native-20261009-153203/Company OS.app`.
- Final display-correction update installed and code-sign verification passed; previous intermediate bundle retained at `/Users/cno/.company-os-desktop/app-rollbacks/native-20261009-154800/Company OS.app`. Final installed executable SHA256: `e0525f33ca02f5ce38ff8bf9cb5e1e73cbfd6c1f465022bb3bcca6836e63f162` (signing changes the executable hash).
- Final running native view visibly renders the unavailable-task state instead of zero counts. Original history/sidebar records remain present.
- Final installed native palette startup completed with operation `fccb0028-481a-473d-a64b-2f4777306d17`; its refreshed view shows service health verified, five account dimensions unknown, recovery evidence, and an unavailable task board. The app remains open on this view.

Limitations: Company protected records and account/model readiness remain unverified in the current Development context. The live runtime log independently reports `permission denied for table company_device_authorizations` during human access exchange; this is not repaired by the desktop update. No live task parking smoke was performed against protected records; storage behavior was tested with real filesystem fixtures.

Unrelated shared-tree edits are preserved. No credential changes, database migrations or force restarts are introduced.
