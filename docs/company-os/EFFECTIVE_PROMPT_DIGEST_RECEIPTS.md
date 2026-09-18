# Effective prompt-digest run receipts

This is the coverage contract for the instruction bytes that Company OS actually
sends into production agent/run surfaces. It corrects an earlier premise:
`list_agent_markdown_instructions` is an inventory endpoint. It returns file
path/name/size/modified-time metadata; it does not read those files and does not
feed a worker prompt. Inventory metadata is therefore never labeled as prompt
evidence.

## Production coverage matrix

| Surface | Exact effective input / assembly point | Start persistence | Digest and version | resume / replay | read projection |
|---|---|---|---|---|---|
| Native Hermes worker | `prompt_raw` assembled in `http_worker.rs` from context, lane policy, typed skill instruction block, execution identity, and task | `NativeWorkerExecutionEnvelope` and its digest are inserted on `agent_runs.meta` in the same tenant transaction as the run start and `execution_start` receipt | Exact UTF-8 bytes, SHA-256; `company_os.native_worker_execution_envelope.v1` | Recovery loads the persisted envelope and fails closed unless context, prompt, envelope, backend, lease, budget-agent, and approval bindings still validate | `agent_runs::public_projection` removes the raw envelope and exposes only redacted digest/policy evidence |
| RLM REPL | The shared native dispatch assembles and persists `prompt_raw` before the RLM backend receives it | Same native-worker start transaction | Same envelope v1 and SHA-256 prompt digest | Same envelope and lease validation; RLM cannot replace prompt bytes on recovery | Same redacted native-worker projection |
| Coding worker | The shared native dispatch input is passed as `prompt_for_actor` into the isolated coding-worker runtime | Same native-worker start transaction | Same envelope v1 and SHA-256 prompt digest | Same envelope and lease validation | Same redacted native-worker projection |
| Vendor CLI | The shared native dispatch input is passed as `prompt_for_actor`; the provider lane changes containment and credentials, not the admitted prompt | Same native-worker start transaction, before the provider CLI runs | Same envelope v1 and SHA-256 prompt digest | Same envelope and lease validation; the CoW workspace is not instruction evidence | Same redacted native-worker projection |
| Agent Chat | The typed-controller output message plus the exact ordered user/assistant history assigned to `EnhancedPersonalAgent` in `post_agent_chat` | `start_agent_chat_run` inserts the running `operator-chat` row and `effective_prompt_receipt` atomically before `handle_message`; both success and error settle that row | Domain-separated, length-delimited message/history envelope; SHA-256; `company_os.effective_prompt_receipt.v1` and `agent-chat-message-history-length-delimited/v1` | Agent Chat has no resume claim. A future resume path must persist the encoded input or otherwise reproduce and validate the binding digest before claiming byte identity | The ordinary run read projection exposes the receipt fields, which contain digests/counts/versions only and no message or history bytes |
| Remote daemon | No prompt is ever sent. The daemon lane is presence-only (register plus heartbeat for the Runtime Dashboard); the former checkout/poll execution lane is retired and the controller refuses `remote_daemon` dispatch with `410 remote_daemon_execution_retired` plus a durable `dispatch_refused` receipt | Excluded — a daemon never receives executable prompt bytes | None, because no execution occurs on this lane | No remote prompt resume exists | The refusal receipt, not a run, is the lane's evidence |
| Eval and meta-harness | Standalone eval binaries assemble model inputs into eval artifacts, not Company OS `agent_runs`, and make no Company OS start/resume identity claim | Intentionally excluded from the Company OS run ledger | Eval artifact/config provenance remains the evidence authority | Their replay is dataset/config replay, not `agent_runs` byte-identity resume | Eval manifests/results are their read surface |
| External adapters | Adapter and run-import endpoints ingest observational external run state; they do not send prompt bytes to an agent | Intentionally excluded; imported rows are observational/nonterminal | None | No prompt resume claim | Existing imported-run projection |

Two additional non-sending paths are intentionally excluded. The legacy
Claude/Ax harness code is compiled only for compatibility tests and stale-run
reconciliation; its module admits no new production Company task execution.
The generic agent-run create API records external/observational runs and does
not execute an agent.

## Canonical filesystem components

No current Company OS start surface injects the output of the markdown inventory
endpoint. Native worker skill instructions and company context are already
materialized content inside `prompt_raw`; Agent Chat's `/agent` path receives
database-built context and has an empty filesystem-component set.

For any surface that later injects filesystem instruction content, the receipt
contract is ready but must be used only for files whose content really enters
the effective input:

1. Convert `\` to `/`, remove empty and `.` segments, and reject absolute,
   parent-traversal, empty, Windows-drive, or duplicate normalized paths.
2. Sort by normalized path.
3. Hash the domain tag, entry count, and each path/content as unsigned 64-bit
   big-endian length followed by exact bytes.
4. Store that component digest beside the exact effective-prompt digest and bind
   both, plus the surface and component count, in a second domain-separated
   SHA-256 digest.

Plain concatenation is forbidden. Tests cover ambiguous boundaries, path
normalization, canonical ordering, path/content edits, duplicates, unsafe
paths, the empty set, and prompt/component mismatch.

## Authority boundary

A digest proves which bytes a named surface was admitted with. It does not prove
that the model obeyed them, that inventory files were read, or that an external
provider executed successfully. It grants no pinning, admission, promotion, or
instruction authority. Surfaces that do not send prompt bytes say so explicitly
instead of manufacturing a digest from nearby metadata.
