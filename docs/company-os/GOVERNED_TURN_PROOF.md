# Governed turn proof

One governed `companyos chat` turn, proven from host records. Tern panels and TSP
frames are not the bar; the receipt is.

**Pass means:** Company OS admitted the run, OMP ran one model turn on the admitted
model, at least one tool call was authorized and settled by the host (or explicitly
denied by it), and the host settled the run with a finish receipt that names the
harness (`omp`) and the model.

A no-prompt session, a panel that rendered, or a run that exited nonzero does not
count.

## Run it

Prerequisites, on the operator machine (not a cloud container):

- The Company OS host is up and ready: `bash scripts/company-os-up.sh`, then
  `companyos status`.
- The CLI is signed in with `company_os:tasks`: `companyos login`.
- OMP is installed (`omp --version`), and the CLI client is built:
  `npm --prefix services/company-os-mcp-server run build`.
- Run it from the directory the run should be granted. The default prompt reads
  `README.md` there, so the repository root works.

Noninteractive (preferred, gives an unambiguous exit code):

```bash
node scripts/company-os-governed-turn-proof.mjs [--model MODEL] [--company ID] [--json]
```

This runs `scripts/company-os-chat.mjs --prompt …` (the same path as
`companyos chat --prompt`). The default prompt asks OMP to read `README.md` with
its read tool and changes nothing. Pass `--prompt` to use a different governed
tool call. OMP's `todo` tool is local-only and never produces a host receipt, so
it does not count.

Interactive, for example a turn typed in a Tern pane. Finish the session, then copy
the two ids the launcher printed on stderr
(`governed OMP run <RUN_ID>` and `Company OS run receipt <RECEIPT_ID>`):

```bash
node scripts/company-os-governed-turn-proof.mjs --run-id RUN_ID --receipt RECEIPT_ID [--model MODEL]
```

Exit 0 only when every check passes.

## Checks

The script reads the run's execution events
(`GET …/agent-runs/:run_id/execution-events`) and the governance receipts
(`GET …/receipts/governance:<id>`). It changes nothing on the host. The verdict is
the pure `evaluateGovernedTurn` function, tested in
`scripts/company-os-governed-turn-proof.test.mjs`.

| Check | Passes when | Written by |
|---|---|---|
| `chat_exit` | the launcher exited 0 (noninteractive mode only) | `scripts/company-os-chat.mjs` |
| `run_finished` | exactly one `terminal_run_finished` event, phase `success` | `finish_run`, `src/company_os/run_capability_evidence.rs` |
| `harness` | finish event `backend`, receipt `provider` and binding `provider` are all `omp` | same |
| `model` | finish `model` = receipt `requested_model` = `effective_model` (= `--model` if given), no `fallback_reason` | same, from the admitted `host_model_binding` |
| `model_turn` | at least one `terminal_model_completed` event, all on that model | `tools/omp-extensions/extensions/company-os-run-evidence.ts` |
| `governed_tool` | a `terminal_tool_completed` event carrying action, authorization and settlement receipt ids, or a `terminal_tool_denied` event carrying action and authorization ids | `company-os-governance.ts` → `append_event` |
| `tool_receipts` | the host serves those receipts: `run_capability_action_allowed` + `run_capability_action_settled` (or `run_capability_action_denied`), each with the event's action id as subject and this run's id | `src/company_os/run_capability_actions.rs` |
| `finish_receipt` | `governance:<RECEIPT_ID>` is `terminal_run_finished` for this run, status `success`, pointing at the finish event | `finish_run` |

A `terminal_tool_failed` event is settled but is not a host effect, so it does not
satisfy `governed_tool`.

## When it fails

| Symptom | Look at |
|---|---|
| `FAIL admission` with `error sending request for url (…/agent-runs)` | The host is not listening yet, or the desktop's 8 s client timeout expired. A handler panic now returns HTTP 500 `handler_panicked` (`CatchPanicLayer` in `compose_console`, test `console::handler_panic_tests`), not a dropped connection. Check `companyos status` and the console log. |
| `governed_tool` fails, `model_turn` passes | The model answered without calling a tool, or only called `todo`. Rerun with a `--prompt` that requires a file read. If the tool ran but no event exists, check that the broker set `HSM_COMPANY_OS_TUI_EVIDENCE=1` (`scripts/provider-broker-implementation`). |
| `model_turn` fails | The run-evidence extension did not load or could not post. Check the broker's `--extension` arguments and OMP's stderr. |
| `run_finished` or `finish_receipt` fails, chat printed no receipt | Settlement failed. Chat stderr names the reason (`terminal_run_inactive`, `terminal_model_binding_mismatch`, an expired grant). |
| `model` fails | Fallback or a different model than requested; read the receipt's `host_model_binding`. |

## Recording a result

Record each live attempt, pass or fail, in
`docs/plans/2026-10-04-omp-tern-surface-protocol.md`: the date, the OMP and Tern
versions, the `--json` output and the ids. Do not record a pass without the
script's `proof: PASS` line from that run.
