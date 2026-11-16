# Research session journal

The ordinary Node workspace server owns the inbox pump. SQLite records controller checkpoints; no JavaScript
stack is restored and no specialized runtime is required.

## Implemented

- sessions.sqlite runs in WAL mode with FULL synchronization and owner-only file permissions.
- A message key identifies one inbox row and one turn. Reusing a key with a different request fails.
- Inbox consumption, the absorbing final turn status and an immutable typed write-back receipt commit together.
  The final completion envelope names the receipt. No-output turns state why; missing evidence blocks certification.
  The session points to its last log entry. Pre-contract historical turns remain explicitly legacy.
- Model requests and completed replies are checkpointed. Replaying a completed call does not contact the provider.
  Its original usage receipt is retained; replay does not charge usage again.
- Each tool batch records intent before I/O, records results by evidence handle, and preserves completion order.
  Evidence commits before its reference. A crash between those commits can leave an orphan, not a dangling reference.
- A pending intent is unknown after restart and is never automatically retried. Changed runtime/policy or changed
  request bytes block replay. These are explicit terminal outcomes, not successful answers.
- Snapshot metadata commits with the retained tool result, including child calls and run_code source receipts.
  Failed requests do not pin an id supplied only in arguments; failed calculations still retain their successful
  source reads. Replays reuse those pins. Historical records are not backfilled from model summaries.
- Initial rendered context, recall decisions, memory-log handles, pending notes, generated visual ids and handoff
  context are checkpointed. Rehydration does not ask a model to summarize the unfinished turn.
- Chat projection uses durable message keys, so controller replay does not append duplicate questions or results.
- Browser disconnects leave accepted work running. Explicit cancellation still aborts the turn.
- The page reconnects to an accepted turn with its last event cursor. If the acceptance header was lost, it retries
  the exact original request and message key. Reopening an unfinished conversation attaches to its saved turn,
  including in a clean browser with no local history. Repeated byte-identical rendered events keep their cursor;
  the source-call log still records each actual call. Completed replies retain their write-back pointer in the page.
  Transport retries back off and stop after eight failures without progress; cancellation stops that retry loop
  immediately and targets the accepted turn, or its original message key when the header was lost.
- Gathering uses checkpointed active time and budget decisions. Completed source/model time carries over on replay,
  downtime is excluded, and an already-spent gathering budget stays spent. The configured limit is unchanged.
- Completed tasks can enqueue one report-back message while the browser is closed. Failure/lost notices are
  deterministic and never ask the model to repeat the source call. Tasks started by report-back turns cannot
  recursively wake the chat.
- A child definition is persisted before waiting for a task slot. Each child has its own inbox turn, parent/task
  identity, pinned policy and tool-definition hashes. Startup
  rebinds its task to the child journal. Completed calls replay; unknown calls stop; cancellation is preserved.
  The child returns a typed answer with retained evidence handles, and its current tool permissions are checked.
- A child cannot spawn another child. Task deduplication stays within the originating chat.
- Model comparisons use the same session inbox and journal provider replies, repairs, synthesis and optional
  inspection/reputation reads. An interrupted call remains unknown rather than becoming an ordinary partial result.
- The private session-usage endpoint aggregates parent/child calls, recorded retries, reflection and handoff calls.
  Known subtotals are separate from unknown totals. Totals remain unknown while any related turn is unfinished.
  Provider-unreported usage is never replaced with zero. Pending post-answer model calls keep cost settlement open;
  explicit step/repair roles are retained. Historical inferred roles do not certify repair counts.
- Product eval cost reporting reads that same journal, waits a bounded interval for children to settle, and counts
  every attempt, including void failures, in tokens per correct answer. A missing cost prevents a complete cost
  comparison; it never falls back to the parent-only trace. Worker step models join the observed fixed-model check.
  Correctness grading and owner cases are unchanged. The report records `accounting: research-session-cost/v1`.
- Backups include the journal automatically and verify its tool-result references and nested code-run receipts.
  They also check child receipts, write-back hashes and task ownership, copying task/evidence stores after their dependants.
  Historical chat files and evidence are preserved.

## Verification

The scripted-provider crash drill kills the real server at inbox, question, model-result, tool-intent,
source-dispatch, source-return, evidence, chat-result, answer and final commits. It checks exact source-call counts,
one original question, final status and restored evidence. The closed-chat task test goes through the real server.
These are harness checks with a fixed scripted model, not product answer-quality scores.

Browser checks: `node web/market-desk/tests/research-reconnect-browser.test.mjs` covers dropped streams, lost
acceptance headers, reopening with no local history and cancellation. `node web/market-desk/tests/research-restart-browser.test.mjs`
kills the actual temporary server at retained-result and ambiguous-source boundaries, restarts the same URL and
checks the browser's final receipt and exact source-call count. `research-session-projection.test.mjs` checks that
saved metadata follows durable keys rather than question text, and that an unknown turn cannot appear finished.

`node --test web/research/tests/session-snapshot-pins.test.mjs` checks child and nested pins, the result-commit
boundary, failed requests, and receipt mismatches without repeating a source call.

`node --test web/market-desk/tests/product-session-cost.test.mjs web/research/tests/session-usage.test.mjs`
checks the journal join, pending children, failed/void costs, missing usage, worker-model drift and settlement budget.
The product CLI accepts `--settle-ms N` (default 60,000); a timeout retains known subtotals and reports unknown totals.
This budget waits for telemetry; it does not extend or restart the research turn. Owner adoption is still required
before any product cases can run. These fixtures do not establish product answer quality or strategy performance.

## Remaining boundaries

- A task without a child-session record still uses explicit lost recovery. Persisting child definitions before
  they wait in the task queue is supported for newly created child tasks; old missing definitions are not fabricated.
- A provider-routing change that changes replayed request bytes blocks the turn; it is not silently reinterpreted.
- Memory compression is still the existing independent background mechanism; this journal checkpoints the
  resulting turn context rather than migrating that subsystem.
- Automatic reconnection reuses the same private URL. A moved service needs operator attention; the page does not
  invent a new request or reconstruct a missing attachment after reload.
- Local activation requires the existing 3 GiB research storage reserve and a restore-verified history backup.
  Check the registered launcher, actual process and served client bytes after switching; keep the previous
  configuration available for rollback. A readiness timeout is not evidence that the process crashed.

## Sources of truth

The proposed decision is `web/research/adr/0001-source-of-truth-and-write-back.md`; its executable contracts and
authority map are in `web/research/schemas/source-truth.mjs`. Engineering checkpoints register committed artifacts
through `web/research/memory/writeback-cli.mjs`. They remain proposals, never owner adoption or critic acknowledgment.
Workspace architecture has one convention, `docs/workspace/tads/`. Agent sessions and indexes point to those sources.
