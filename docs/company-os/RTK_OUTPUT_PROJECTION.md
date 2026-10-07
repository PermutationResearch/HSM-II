# RTK output projection

Company OS uses [RTK](https://github.com/rtk-ai/rtk) 0.49.0 as an optional
model-facing output projector for the governed `bash` tool on host-executed
lanes (`scripts/company-os-up.sh` and the desktop app). It reduces noisy
development-command output without becoming a second execution or policy path.

## Runtime contract

1. `ToolRegistry` classifies, admits, and receipts the caller's original `bash`
   command.
2. A command is offered to `rtk rewrite` when it is either a simple command
   that passes the strict quote-aware shell check, or a command list whose
   top-level `&&`, `||`, `;`, `|`, and `|&` boundaries a quote-aware scanner can
   see. Newlines, `$(...)` and backtick substitution (also inside double
   quotes), parentheses, here-documents, comments, background `&`, and `;;`
   stay on the existing raw path.
3. A rewrite is accepted only when RTK returns its documented exit code `0` or
   `3` and produces a different command, and:
   - for a simple command, the rewrite begins with the `rtk` executable token
     and also passes the strict shell check (RTK may choose an equivalent such
     as `cat FILE` → `rtk read FILE`);
   - for a command list, the rewrite has the same operators and segment count,
     and every changed segment begins with `rtk`: either exactly `rtk ` plus the
     original segment, or an RTK equivalent where both segments pass the strict
     check. A segment that changes without `rtk`, or a redirected segment that
     changes beyond the prefix, falls back to the original command.
4. Company OS binds every `rtk` token RTK introduced to `HSM_RTK_BIN`, executes the result with the existing
   timeout, process-group cancellation, sandbox, output bound, checkpoint, and
   result-spill behavior, and records `company_os.rtk_output_projection.v1`
   metadata on the tool result, including `projected_invocations`.
5. Each applied projection receives an isolated private RTK history database.
   After the command exits, Company OS sums RTK's estimated input, output, and
   saved token counts and execution time over its records (one per `rtk`
   invocation that ran; `a && b` may run fewer), derives the savings
   percentage, copies those into result metadata with `rtk_invocations`, then
   deletes the temporary database. More records than projected invocations
   report `unavailable`. It never reruns the original command to measure
   savings and does not persist RTK's duplicate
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
      "rtk_execution_time_ms": 193,
      "rtk_invocations": 1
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
| `HSM_RTK_BIN` | `rtk` on `PATH` locally; the bundled binary in the desktop app | Executable used for both rewrite planning and projected execution. |
| `HSM_RTK_RECALL_DB` | `<Company OS data home>/rtk/recall.db` | Private local recovery store used by `rtk recall`. |

Local source development uses an RTK binary already on `PATH`; if none is
installed, `auto` mode reports raw-output fallback and runs normally. The
desktop app bundles a pinned RTK (`Contents/Resources/bin/rtk` on macOS, beside
the binary in `app/<version>/` on Linux) and passes its absolute path.

The published Company OS image does not ship RTK. There, model-authored shell
runs only through the no-network Docker bash wrapper (`HSM_DOCKER_BASH=1`),
which reports `rtk.status=docker_managed` and never offers a rewrite, and the
image has no Docker CLI or socket, so the tool fails closed. A pinned binary in
the image could never run.

## Non-goals

- RTK does not authorize, approve, or classify commands.
- Company OS does not rerun an original command to establish a counterfactual.
- RTK is not applied to nested Docker-managed `bash` execution because the
  nested image owns its toolchain.
- Company OS does not install RTK hooks into a user's global Codex, Claude,
  Hermes, or OMP configuration.
