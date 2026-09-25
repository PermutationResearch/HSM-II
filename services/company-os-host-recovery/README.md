# Company OS host recovery

This is a small, independently supervised control boundary for the local Mac
that hosts Company OS. It exists for the specific failure where the Console
proxy on port 3050 is unavailable, so the remote agent cannot use the normal
Company OS API to restart it.

It is deliberately not a shell endpoint. The only effectful operation is:

```text
POST /recover
```

with an empty JSON object and a separate recovery bearer. The service runs the
fixed canonical launcher:

```text
HSM_AGENTCHAT_STAY_RESIDENT=0 bash scripts/company-os-agentchat.sh --no-open
```

It never accepts a command, shell fragment, executable, or argv from the
caller. After starting the launcher it verifies both the Console health route
and the AgentChat runtime route. It also checks the known Tailscale Serve
handlers for ports 3050, 3847, and 3070 and can re-apply those fixed mappings
when they are missing.

## Install on the Mac

From the repository root:

```bash
HSM_COMPANY_OS_ALLOW_UNPUBLISHED_MIGRATIONS=<exact-authorized-versions> \\
  node services/company-os-host-recovery/install.mjs --configure-serve
```

Only set that variable for a private development database after explicitly
authorizing the exact versions printed by the launcher. The installer persists
the value in the LaunchAgent so a later `/recover` request uses the same
bounded startup policy; it must be removed once the database no longer needs
the private allowlist.

The installer creates a mode-0600 token at
`~/.hsmii/company-os-recovery.bearer`, installs a user LaunchAgent, and adds
the recovery listener to Tailscale Serve on port 3070. It does not print the
token. Add the token to Muse's dedicated recovery credential store once; never
paste it into a chat or task.

If Tailscale prints a tailnet-admin consent URL instead, open that URL once and
rerun the Serve command printed by the installer. Existing 3050 and 3847
handlers must remain present.

Verify the host-side setup:

```bash
tailscale serve status
curl -fsS http://127.0.0.1:3070/capabilities
curl -fsS http://127.0.0.1:3070/status
```

The tailnet capability URL is:

```text
https://arnauds-macbook-air.tailef449a.ts.net:3070/capabilities
```

Muse should discover that document once and use the fixed action when its
normal Company OS target returns 502:

```http
POST https://arnauds-macbook-air.tailef449a.ts.net:3070/recover
Authorization: Bearer <dedicated-recovery-token>
Content-Type: application/json

{}
```

Then it should poll `/status` or retry the normal Company OS target. It should
not guess REST routes, call the API bearer on port 3847, or request arbitrary
shell execution.

The Mac must be awake and connected to Tailscale for this helper to answer.
LaunchAgent supervision handles process crashes; it cannot wake a sleeping
Mac.
