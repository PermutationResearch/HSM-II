# RTK output projection

Company OS includes [RTK](https://github.com/rtk-ai/rtk) 0.49.0 as an optional
model-facing output projector for the governed `bash` tool. It reduces noisy
development-command output without becoming a second execution or policy path.

## Runtime contract

1. `ToolRegistry` classifies, admits, and receipts the caller's original `bash`
   command.
2. Only a simple command that passes the strict quote-aware shell check is
   offered to `rtk rewrite`. Compound commands, pipelines, redirections,
   substitutions, and multiline commands stay on the existing raw path.
3. A rewrite is accepted only when RTK returns its documented exit code `0` or
   `3`, produces a different command, begins with the `rtk` executable token,
   and the resulting command also passes the strict shell check.
4. Company OS binds that token to `HSM_RTK_BIN`, executes it with the existing
   timeout, process-group cancellation, sandbox, output bound, checkpoint, and
   result-spill behavior, and records `company_os.rtk_output_projection.v1`
   metadata on the tool result.
5. Each applied projection receives an isolated private RTK history database.
   After that one command exits, Company OS copies only RTK's estimated input,
   output, and saved token counts, savings percentage, and execution time into
   result metadata, then deletes the temporary database. It never reruns the
   original command to measure savings and does not persist RTK's duplicate
   command text.
6. RTK telemetry is disabled. Hidden output can be recovered through RTK's
   content-addressed recall hint, stored at `HSM_RTK_RECALL_DB`; Company OS's
   normal result spill and run evidence remain authoritative for what the tool
   returned to the runtime.

An applied result carries measurement evidence shaped like:

```json
{
  "rtk": {
    "status": "rewritten",
    "applied": true,
    "measurement": {
      "status": "measured",
      "source": "rtk_private_history",
      "estimated_input_tokens": 672870,
      "estimated_output_tokens": 3463,
      "estimated_saved_tokens": 669407,
      "estimated_savings_percent": 99.48533892133696,
      "rtk_execution_time_ms": 193
    }
  }
}
```

The counts are RTK estimates, not provider-billed token counts. A killed command
or missing/malformed private record reports `measurement.status=unavailable`
instead of inventing a saving.

## Configuration

| Variable | Default in Company OS | Meaning |
|---|---|---|
| `HSM_RTK_MODE` | `auto` | `disabled` bypasses RTK; `auto` falls back to the original command; `required` refuses commands that are ineligible or do not receive a distinct valid rewrite. |
| `HSM_RTK_BIN` | `rtk` locally, `/usr/local/bin/rtk` in the image | Executable used for both rewrite planning and projected execution. |
| `HSM_RTK_RECALL_DB` | `<Company OS data home>/rtk/recall.db` | Private local recovery store used by `rtk recall`. |

The published Linux image pins both supported RTK archives by SHA-256 and
installs the verified Apache-2.0 license. Local source development uses an RTK
binary already on `PATH`; if none is installed, `auto` mode reports raw-output
fallback and runs normally.

## Non-goals

- RTK does not authorize, approve, or classify commands.
- Company OS does not rerun an original command to establish a counterfactual.
- RTK is not applied to nested Docker-managed `bash` execution in this initial
  slice because the nested image owns its toolchain.
- Company OS does not install RTK hooks into a user's global Codex, Claude,
  Hermes, or OMP configuration.
