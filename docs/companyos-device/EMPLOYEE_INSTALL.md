# Install Company OS

For a public release:

```sh
curl -fsSL https://get.companyos.app/install.sh | sh
```

For an organization-managed device:

```sh
curl -fsSL https://get.companyos.app/install.sh | sh -s -- --org acme --token "$TOKEN"
```

The installer verifies a signed bundle, creates private local directories,
installs the user service, and prints a six-line success card. It fails closed
when its pinned signing key, manifest signature, or payload checksums do not
match. It does not overwrite a Git checkout or an existing workspace.

For air-gapped installations, use the release bundle:

```sh
sh install.sh --bundle companyos-bundle-<version>-<os>-<arch>.tar.gz
```

Run `companyos status`, then `companyos doctor`. `companyos doctor --fix`
creates missing private directories and the default local policy; it never
installs an unapproved harness. `companyos adapters list` shows adapters, and
the native connection gallery will use the same registry when that Phase 1
surface ships.

In personal mode telemetry is off. `companyos telemetry explain` states the
visible policy and the categories that are rejected from telemetry.

## Migrate a coding-agent session

Company OS can run the local `session-migrate` engine to inspect, convert,
import, catalog, or transfer native coding-agent sessions. Install the pinned
0.11.0 engine explicitly with `companyos migrate install`; restore the version
pinned to the installed Company OS release with `companyos migrate upgrade`.
The engine requires Python 3.11+ and either `uv` or `pipx` for setup.

Pass any documented engine command after `companyos migrate`, for example:

```sh
companyos migrate inspect ~/.claude/projects/-work/SESSION.jsonl
companyos migrate catalog refresh
companyos migrate transfer SESSION_UUID --from claude --to codex --cwd "$PWD"
```

For policy checks, `convert` and `import` need both `--format` and `--to`, and
`transfer` needs both `--from` and `--to`. Managed policies must allow each
selected format.

The command runs locally with the caller's permissions and streams directly to
the terminal. Session bodies do not pass through the Company OS daemon, hosted
API, daemon logs, or telemetry. The source is left intact; the engine creates
an independent target session when the selected route supports it.

The upstream project currently supports Linux and documents 18 harness
formats. Company OS exposes all 18 there. On macOS, Company OS limits
best-effort transfers to Claude Code and Codex, which are its native endpoint
adapters; the upstream project does not certify the macOS runtime. Company OS
blocks migration on Windows. `companyos doctor` verifies the pinned engine
version and reports platform support.

Source and target formats are checked against `allowed_harnesses` and
`denied_harnesses`; deny entries win. New default policies allow all 18 upstream
formats. Existing managed policies must explicitly allow any additional formats
they intend to migrate.
