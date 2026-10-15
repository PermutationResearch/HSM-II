# OptChat memory and prompt-cache preservation

Pi Durable remains the runtime. OptChat supplies recoverable history and the
context shown to the model; Company OS supplies authority. Zeron is the desktop
surface. Closing a desktop window should not erase durable history, and granting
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

The company bot lane maps each bot through
`PI_AGENT.idFromName("bot:<company UUID>:<agent UUID>")`. Reconnects and task
runs reuse the same deployment, namespace and immutable bot IDs. Renaming a
bot or adding it to a team leaves its durable memory in the same object.
Different bots retain separate memories; a shared room provides task context,
not a shared SQLite history. The old name-addressed operator lane is disabled
by default and uses a separate address space. Existing name-addressed histories
remain in their original objects; the new bot mapping does not automatically
import them into bot objects.

The terminal sketch stores messages and nodes in SQLite and freezes each run's
node list in `turns.parts`. It also persists the selected view, its batch
target and a separate 16,000–32,000-byte compactor view in `meta`, so the
layout survives a restart (`memory-core.mjs`).

The server port (`src/company_os/chat_memory.rs`) does not persist a layout:
it re-folds the view, and its batch target, from message 0 on every load.
Nodes built since the previous turn can therefore change which pairs merged,
so its prefix is stable only while no new parent lands between turns.

The installed Pi AI Anthropic adapter adds ordinary cache controls to system
text, the last tool definition, and the last eligible conversation content.
Its retention default is `short`. That adapter behavior enables some prefix
reuse; it does not implement OptChat's four-line view marks. The application
passes compactor requests through `completeSimple`, so provider behavior still
applies even though compaction has a separate prompt.

## Remaining conformity gaps

Ranking, batching and byte counting now match in all three ports. Each merges
the pair most due by its last message, `(T - last) / 2^l`. Once the rendered
view passes 128,000 bytes with every line built, each merges a batch down to
64,000 bytes, and between batches lines only append. Each counts the rendered
view (labels, newlines and the `<chat>` wrapper). The shared fixture
[`optchat.v1.conformance.json`](optchat.v1.conformance.json) pins this.
It is generated from the reference `memory-core.mjs`, includes the published
near-tie, and every port replays it in its tests.

Still open:
- The object and the server port keep no separate 16,000–32,000-byte
  compaction view (the terminal sketch does), and their compactors use their
  own system text without the agent's tools. So compactions cannot be assumed
  to share the turns' tool/system cache or a stable smaller prefix.
- The server port re-folds its layout every load (above).
- There is no application-level four-line blocking, no cache-write
  response-start coordination, and no measured cache-read/write report.

Before claiming full cache conformity, verify serialized requests, not just
summary content: restart must preserve the selected layout; parallel
compactions must demonstrate prefix-write coordination. Then measure provider
usage on real turns and compactions, including pauses, batches, model changes
and account changes. Cache misses affect cost and latency; retained logs and
zoomable nodes remain the recovery mechanism.

Inspected sources: `services/companyos-pi-durable/src/optchat/{memory,compactor}.ts`,
`src/{agent,models}.ts` in that package; terminal `memory-core.mjs`,
`memory-extension.mjs` and `README.md`; `src/company_os/chat_memory.rs`;
installed `@earendil-works/pi-ai/dist/api/anthropic-messages.js`. This is source
review plus the conformance tests, not a live provider cache measurement.

## Verification performed

The focused Pi Durable memory and agent tests passed: 11 passed, 3 skipped.
They cover append-only messages, immutable nodes, compacted-view coverage and
zoom, long-message summaries, new-turn context, and a real Durable Object
eviction that restores prior short messages into the next request. The eviction
case uses free level-zero nodes; merged-summary/layout restart preservation and
byte-identical serialized prefixes still require focused evidence. No live
provider cache-hit measurements were taken.
