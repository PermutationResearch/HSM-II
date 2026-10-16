# Papercut across Company OS and Zeron

Papercut records dead ends, broken tools, flaky commands, and recurring
operational friction while agents continue their current work. Company OS uses
its existing company-scoped ledger; Zeron agents receive the same MCP tools
through the admitted provider broker. Existing Company OS features and the
local Papercut extension, slash command, CLI, and logs remain intact.

| Capability | Shared MCP tool |
| --- | --- |
| Capture summary, safe context/workaround, category, severity, and optional run/task/step/tool-call links | `company_os_papercut` |
| Inspect recurrence, severity, source links, and filtered inbox pages | `company_os_list_papercuts` |
| Read append-only occurrence history with pagination | `company_os_list_papercut_occurrences` |
| Resolve after verifying a fix, retaining evidence | `company_os_resolve_papercut` |
| Promote into one governed remediation task | `company_os_promote_papercut` |

These tools call the existing Papercut HTTP routes. The server authenticates
the actor, isolates companies, redacts evidence, deduplicates open observations,
preserves occurrences, and retains the existing resolution and task-promotion
behavior. Papercuts do not silently become curated company memory or automatic
repairs. A successful capture is evidence of recording, not proof of a fix.

Default signed provider grants include inbox/history reads and capture.
Read-only child roles receive only the reads. Capture remains a governed
mutation within the ordinary run risk ceiling; strict clients require operator
confirmation and bound clients require an existing human-decided workflow
approval. Resolution and task promotion require separately admitted mutation
authority and are outside the default provider grant. Explicit tool scopes must
include a tool before an agent can call it. Remote MCP defaults remain read-only;
expose these tools deliberately through host configuration.

Operators can inspect the existing Console inbox at `/workspace/papercuts`.
The native Zeron UI does not yet provide a dedicated Papercut inbox. This change
adds shared agent access, not a new native screen. Local fallback records stay
in their authorized Markdown log; they are not silently imported into Company OS.

## Verification

```bash
npm --prefix services/company-os-mcp-server run build
node --test services/company-os-mcp-server/dist/papercut-tools.test.js
bash scripts/cargo-reliable.sh test -p company-os-run-capability --lib
bash scripts/company-os-provider-broker.test.sh
node --test tools/omp-extensions/tests/papercut.test.mjs
```
