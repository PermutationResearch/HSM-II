# OptChat memory and prompt-cache preservation

Pi Durable remains the runtime. OptChat supplies recoverable history and the
context shown to the model; Company OS supplies authority. Zeron is the desktop
surface. Closing a desktop window should not erase durable history, and granting
world-write permission does not change the memory algorithm. The inspected
Zeron desktop source does not establish a working Pi Durable/OptChat lane;
these persistence guarantees describe the Pi Durable service, pending desktop
integration verification.
world-write permission does not change the memory algorithm. The integration routes a Zeron bot chat through a one-agent Company OS room;
teams use the same task-run lane for each member. Agents configured for the
Pi Durable external adapter reach the Worker through the backend. Native
engine/UI compilation and all 24 scoped public PostgreSQL HTTP integration tests
passed. Live desktop-to-Worker verification remains pending. No deployment or
live provider cache measurements are claimed.

Two different kinds of preservation matter. SQLite preserves the original
messages, summary nodes, and chosen view across restarts. A model provider's
prompt cache temporarily reuses an identical input prefix. SQLite survival does
not guarantee a provider cache hit: the request must still use the same prefix,
model and account, within that provider's retention window.

## Design reference

The current [Taelin gist, titled UniiChat](https://gist.github.com/VictorTaelin/91837951a5ce5b38f341ec1ba1df6449)
specifies saving the chosen view, measuring a merge pair's age from its last
message, and batching reductions from 128,000 to 64,000 UTF-8 bytes. Between
batches, new lines append at the end. Turns and compactions share stable tools
and system text. Compactions maintain a smaller 16,000–32,000-byte view. For
Anthropic, four-line blocks carry cache marks, and concurrent calls sharing a
new prefix wait until its first response starts. Its reported cache percentages
come from a simulation, not this Company's runtime measurements.

## What the inspected implementation preserves

The Pi Durable object stores append-only `optchat_messages` and
`optchat_nodes`, plus the selected layout in `optchat_view`. `loadView()` reads
that layout; it does not reconstruct it from the entire log. `agent.ts` waits
for summaries, saves the rendered view as `turn_view`, and resets the Pi
conversation before submitting new input. Its context hook reuses that saved
view throughout the turn. These are durable memory and within-turn prefix
stability mechanisms.

The Worker maps `/agents/{name}` through `PI_AGENT.idFromName(name)`. A desktop
reconnect must reuse that deployment, namespace and stable agent name to recover
the same storage. Changing the name selects another object. Zeron therefore
needs a durable company/agent-to-object mapping rather than a new identity for
each window or run; that desktop wiring remains unverified.

The terminal sketch stores messages and nodes in SQLite and freezes each run's
node list in `turns.parts`. Resuming that run can render the same selected
nodes. `memory-core.mjs` also saves the selected cross-turn view (and any active
batch target) in `meta`; reopening restores that layout and appends only an
uncovered suffix, and a looser budget after transfer does not expand it.
The company bot lane maps each bot through
`PI_AGENT.idFromName("bot:<company UUID>:<agent UUID>")`. Reconnects and task
runs reuse the same deployment, namespace and immutable bot IDs. Renaming a
bot or adding it to a team leaves its durable memory in the same object.
Different bots retain separate memories; a shared room provides task context,
not a shared SQLite history. The old name-addressed operator lane is disabled
by default and uses a separate address space. Existing name-addressed histories
remain in their original objects; the new bot mapping does not automatically
import them into bot objects.
nodes. However, `memory.mjs` reconstructs the current cross-turn view from the
log at startup. It therefore does not yet preserve the live view layout across
new runs after restart as the object does.

The installed Pi AI Anthropic adapter adds ordinary cache controls to system
text, the last tool definition, and the last eligible conversation content.
Its retention default is `short`. That adapter behavior enables some prefix
reuse; it does not implement OptChat's four-line view marks. The application
passes compactor requests through `completeSimple`, so provider behavior still
applies even though compaction has a separate prompt.

## Remaining conformity gaps

The terminal sketch (`services/companyos-durable/memory-core.mjs`) now follows
the spec's view rules, each pinned by a test that fails without it:
merge ranking uses the pair's last message, `(T - last) / 2^level`, with ties to
the oldest pair (the published `0+4, 4+4, 8+1, 9+1` near-tie merges 8–9); once
the view passes 128,000 bytes a batch merges down to 64,000 and stays active
while it waits for parents, after which lines only append; and the budget counts
the rendered `<chat>` block, labels, newlines and wrapper included. An
unfinished batch target persists and resumes after reopen; a batch starts only
once every line is built, so placeholders never trigger it; and a batch with no
sibling pair left ends instead of coarsening new lines. The compactor view
uses the same reducer at 32,000/16,000 bytes and is re-derived from the chat's
view, merged further, whenever the chat's view merges.

The Pi Durable object (`services/companyos-pi-durable`, not in this checkout)
was last inspected with a single 128,000-byte ceiling, first-message ranking
`(T - first) / 2^(level + 2)`, and a budget of summary sizes only. Those gaps
remain open there until that package is changed and re-inspected.
Both memory implementations currently reduce to a single 128,000-byte ceiling
as messages or summaries arrive. They do not retain an active batch target that
shrinks to 64,000 bytes and then allows append-only growth. Their merge ranking
uses the first message of a pair, `(T - first) / 2^(level + 2)`, rather than its
last message. That can select an earlier pair and invalidate more of an old
prefix than intended. The object also counts summary sizes rather than the
complete rendered view, so line labels, separators and wrapper bytes are not
included in its reported view budget.

The object and terminal compactor use their own system text, omit the agent's
tools, and build node-specific context from the current view. Neither maintains
a separately persisted 16,000–32,000-byte compaction view. Thus compactions cannot
be assumed to share the turns' tool/system cache or a stable smaller prefix.
There is also no application-level four-line blocking, cache-write response-start
coordination, or measured cache-read/write report establishing design-level
hit rates.

Before claiming full cache conformity, verify serialized requests, not just
summary content: restart must preserve the selected layout; between batches
old lines must remain byte-identical; merge ordering must cover the published
near-tie case; parallel compactions must demonstrate prefix-write coordination.
Then measure provider usage on real turns and compactions, including pauses,
batches, model changes and account changes. Cache misses affect cost and
latency; retained logs and zoomable nodes remain the recovery mechanism.

Inspected sources: `services/companyos-pi-durable/src/optchat/{memory,compactor}.ts`,
`src/{agent,models}.ts` in that package; terminal `memory.mjs`,
`memory-extension.mjs` and `README.md`; installed
`@earendil-works/pi-ai/dist/api/anthropic-messages.js`. This includes source review and the focused memory tests below,
not a live provider cache measurement.

## Verification performed

The focused Pi Durable memory and agent tests passed: 11 passed, 3 skipped.
They cover append-only messages, immutable nodes, compacted-view coverage and
zoom, long-message summaries, new-turn context, and a real Durable Object
eviction that restores prior short messages into the next request. The eviction
case uses free level-zero nodes; merged-summary/layout restart preservation and
byte-identical serialized prefixes still require focused evidence. No live
provider cache-hit measurements were taken.
