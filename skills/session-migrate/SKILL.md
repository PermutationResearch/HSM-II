---
name: session-migrate
description: Use when moving a native coding-agent session between supported harnesses such as Claude Code, Codex, Pi, or OpenCode and resuming it in the target harness.
compatibility: Requires the upstream session-migrate CLI and Python 3.11+. Linux is upstream-supported for all 18 formats; Company OS limits best-effort macOS transfers to Claude Code and Codex because the upstream project does not certify macOS.
metadata:
  category: agent-platform
  upstream: https://github.com/xhluca/session-migrate
---

# Migrate a coding-agent session

Use Company OS's local `companyos migrate` bridge when available. It invokes
the upstream `session-migrate` (`smigrate`) CLI to create a resumable,
target-native session from an existing harness session. Company OS chat
transcript imports use separate tooling.

## Platform and setup

- Upstream supports Linux and documents 18 formats. Company OS limits
  best-effort macOS transfers to Claude Code and Codex; this runtime is not
  upstream-certified. Company OS blocks migration on Windows. Do not describe
  unverified macOS routes as upstream-supported.
- Python 3.11+ is required. If the CLI is absent, show the setup options and
  let the user choose before installing. The explicit `companyos migrate
  install` command uses `uv` or `pipx` when available.
- The Company OS setup command pins upstream release 0.11.0. `companyos migrate
  upgrade` restores the engine version pinned to the installed Company OS
  release. Do not pipe a remote install script into a shell.
- Use the Company OS bridge so session bodies stay outside daemon IPC and the
  hosted control plane.

## Transfer workflow

1. Establish the source harness, destination harness, exact session, and
   project working directory. Do not infer a session from conversation text.
2. Check CLI help and inspect the selected native session without printing its
   conversation into chat:

   ```sh
   companyos migrate inspect /path/to/session.jsonl
   ```

3. If the user identifies a session by title, refresh and search the catalog
   using the documented source format. Catalog refresh searches its configured
   roots; it does not crawl the whole disk. Avoid `--include-paths` unless paths
   are needed to disambiguate the session.
4. Use the requested destination harness and project directory. If either is
   ambiguous, ask before writing. A transfer creates a new native session under
   the destination harness's local session store. Run only the transfer the
   user requested; do not repeat it just because the target ID is unfamiliar.
   Company OS requires explicit `--from` and `--to` options so device policy
   can authorize both ends.

   ```sh
   companyos migrate transfer SESSION_UUID --from claude --to codex --cwd "$PWD"
   ```

5. Review the command's content-free migration manifest and report the new
   target session ID and any omissions. Resume it with the target harness's
   documented native command, such as `codex resume NEW_SESSION_UUID`.

## Data and compatibility limits

- The source session is left unchanged. The destination receives a new
  independent session with its own identity. This is a one-time transfer;
  later source changes do not sync to the target.
- Ordered user and assistant messages are preserved. Tool calls/results,
  images, and compaction summaries are format-dependent and can be partial.
  Branches, forks, and subagents are not flattened into the target session.
- Authentication, hooks, policies, MCP configuration, runtime configuration,
  and private or signed reasoning traces do not migrate. Never promise they do.
- Cursor support is unofficial and pinned to a specific Linux build; prefer a
  documented stable adapter when possible.
- Treat local session files as private. Do not print or transmit transcript
  contents; use the manifest to explain transformations and omissions.

See the upstream README and compatibility documentation for the current adapter
matrix and exact CLI behavior: https://github.com/xhluca/session-migrate
