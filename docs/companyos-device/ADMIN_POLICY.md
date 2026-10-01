# Company OS administrator policy

Policies are YAML documents using schema `companyos.device-policy.v1`. Validate
them before distribution:

```sh
companyos policy validate policy.yaml
```

```yaml
schema: companyos.device-policy.v1
allowed_harnesses: [claude-code, codex, cursor, hermes]
denied_harnesses: [devin]
allowed_model_providers: [anthropic, openai, company-gateway]
require_company_gateway: true
company_gateway_url: https://gateway.example.invalid/v1
telemetry:
  level: standard
  sink: https://telemetry.example.invalid/v1/events
update:
  channel: org-pinned
  required_version_min: 0.1.0
sync: required
workspace:
  root_allowlist: [/Users/employee/work]
data_residency: ca-central-1
crash_reports: true
remote_diagnostics: prompt
```

`allowed_harnesses` defaults to every built-in adapter and all 18
`session-migrate` formats when omitted. `denied_harnesses` overrides it, so a
policy that only lists `denied_harnesses: [devin]` permits everything except
Devin. Existing explicit allowlists must add any migration formats they intend
to permit; upstream names such as `claude` and `omp` are checked against their
Company OS aliases (`claude-code` and `pi`) as well.

## What this build enforces

| Field | Enforced by |
|---|---|
| `allowed_harnesses`, `denied_harnesses` | `harness launch` refuses a harness the policy does not allow; deny wins. `companyos migrate convert` and `import` require explicit `--format`/`--to`, and `transfer` requires explicit `--from`/`--to`; each selected format must pass the same allow/deny policy. Read-only `inspect` and `catalog` operations can still scan local metadata. |
| `workspace.root_allowlist` | `harness launch` refuses a workspace outside the listed roots. |
| `allowed_model_providers` | `harness launch` refuses an adapter whose vendor (`anthropic` for Claude Code, `openai` for Codex) is not listed, unless the gateway is required and `company-gateway` is listed. |
| `require_company_gateway`, `company_gateway_url` | A policy that requires the gateway must name it, or it does not validate. `harness launch` sets the harness's base URL (`ANTHROPIC_BASE_URL` / `OPENAI_BASE_URL`) to `company_gateway_url` and removes vendor keys from the child's environment; the keychain and the daemon's own environment cannot route around it. |
| `update.channel`, `update.required_version_min` | `companyos doctor` reports a channel mismatch and a build below the required minimum as errors. |
| `telemetry.level` | `off` refuses export; no exporter ships in this build, so no level sends anything. |

`sync`, `data_residency`, `crash_reports`, `remote_diagnostics`, and
`telemetry.sink` are validated and stored but not acted on; `companyos policy
validate` prints that list so it cannot drift from the runtime.

`telemetry.level` may be `off`, `minimal`, `standard`, or `diagnostics`. Any
non-off level must name a visible sink. Policy deliberately cannot request
source files, prompts, completions, diffs, secrets, cookies, keystrokes,
screenshots, microphones, or webcams. Devices retain the last valid policy
when the control plane is unreachable.

`companyos migrate` runs the pinned local `session-migrate` engine directly.
Session bodies stay out of daemon IPC, logs, and telemetry. Linux is upstream
supported for all 18 formats. On macOS Company OS limits best-effort transfers
to Claude Code and Codex; upstream does not certify its macOS runtime. Windows
migration is disabled.

Jamf and Intune deployment wrappers live in
[`packaging/companyos/mdm`](../../packaging/companyos/mdm). Supply a signed
air-gap bundle and short-lived enrollment token through the MDM’s protected
parameter facilities; never put tokens into a script, profile, or command log.
