import assert from "node:assert/strict";
import test from "node:test";

import {
  createAgentChatClientStreamState,
  reduceAgentChatNdjsonChunk,
} from "../app/lib/agent-chat-client-stream.ts";

test("client stream reducer preserves split NDJSON lines and terminal state", () => {
  let state = createAgentChatClientStreamState();
  let reduced = reduceAgentChatNdjsonChunk(state, '{"type":"stream_event","event":{"type":"content_block_delta","delta":');
  state = reduced.state;
  assert.equal(reduced.effects.length, 0);

  reduced = reduceAgentChatNdjsonChunk(
    state,
    '{"type":"text_delta","text":"Ready"}}}\n{"type":"done","ok":true,"reply":"Ready","run_id":"run-1"}\n',
  );

  assert.equal(reduced.state.hadStreamedText, true);
  assert.equal(reduced.state.reply.ok, true);
  assert.equal(reduced.state.reply.run_id, "run-1");
  assert.deepEqual(reduced.effects, [{
    kind: "stream_event",
    event: { type: "content_block_delta", delta: { type: "text_delta", text: "Ready" } },
    textEffect: { append: "Ready" },
  }]);
});

test("client stream reducer maps UI effects without coupling them to React", () => {
  const lines = [
    { type: "runtime", label: "Company runtime", small_model_demo: true },
    { type: "phase", phase: "execution_lane", lane: "worker", profile_label: "Deep", blocked: null },
    { type: "phase", phase: "context_compaction", notes_compacted: 4, notes_kept: 8 },
    {
      type: "phase",
      phase: "skill_selection",
      mode: "recommend",
      status: "recommended",
      abstained: false,
      advisory_only: true,
      selected_skill: { id: "skill-1", slug: "release-audit", name: "Release audit", version: "1.0.0" },
    },
    { type: "notebook_sources", sources: [{ id: "s1", index: 1, title: "Source", excerpt: "Proof" }] },
  ].map((line) => JSON.stringify(line)).join("\n") + "\n";

  const reduced = reduceAgentChatNdjsonChunk(createAgentChatClientStreamState(), lines);

  assert.deepEqual(reduced.effects.map((effect) => effect.kind), [
    "runtime_badge",
    "execution_lane",
    "compaction",
    "skill_selection",
    "notebook_sources",
  ]);
  assert.deepEqual(reduced.effects[3], {
    kind: "skill_selection",
    selection: {
      mode: "recommend",
      status: "recommended",
      abstained: false,
      advisoryOnly: true,
      selectedSkill: { id: "skill-1", slug: "release-audit", name: "Release audit", version: "1.0.0" },
    },
  });
});

test("client stream reducer ignores malformed lines and preserves typed errors", () => {
  const reduced = reduceAgentChatNdjsonChunk(
    createAgentChatClientStreamState(),
    'not json\n{"type":"error","message":"Denied","run_id":"run-2"}\n',
  );

  assert.deepEqual(reduced.state.reply, { ok: false, error: "Denied", run_id: "run-2" });
  assert.deepEqual(reduced.effects, []);
});
