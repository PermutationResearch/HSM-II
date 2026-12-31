// Native turn boundaries. The provider only answers over chat-bench's loopback
// socket. All tools below are in-memory callbacks owned by this test process.
import assert from "node:assert/strict";
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { BIN, lab } from "./chat-bench.mjs";
import { Agent } from "./client/agent_client.ts";

async function nativeChat(t, chat, steps, tools) {
  const l = await lab(t, steps);
  mkdirSync(l.env.AGENT_CONFIG, { recursive: true });
  writeFileSync(join(l.env.AGENT_CONFIG, "config.json"), JSON.stringify({ chat }));
  const a = await Agent.start({
    program: BIN,
    dir: l.src,
    env: l.env,
    args: ["--engine", "local", "--model", "m", "--url", l.url, "--network", "none"],
    tools,
  });
  t.after(() => a.close());
  return { a, l };
}

const users = (messages) => messages.filter((m) => m.role === "user").map((m) => m.content);

for (const steering_mode of ["one-at-a-time", "all"]) {
  test(`a text-only turn drains explicit steering (${steering_mode}) before yielding`, async (t) => {
    const first = () => {
      a.steer("correct the name");
      a.steer("also the file");
    };
    const { a, l } = await nativeChat(t, { steering_mode }, [
      { say: "initial", meanwhile: first },
      { say: "revised" },
      { say: "final" },
    ]);
    const done = await a.prompt("start");
    const single = steering_mode === "one-at-a-time";
    assert.equal(done.ok, true, done.why);
    assert.equal(done.text, single ? "final" : "revised");
    assert.equal(l.asked.length, single ? 3 : 2);
    const expected = ["start", "correct the name", "also the file"];
    assert.deepEqual(users(l.asked[1].body.messages), single ? expected.slice(0, 2) : expected);
    assert.deepEqual(users(l.asked.at(-1).body.messages), expected);
    assert.deepEqual(users(l.talk()), expected);
  });
}

for (const interrupt_mode of ["immediate", "wait"]) {
  test(`steering before the first tool preserves a complete batch (${interrupt_mode})`, async (t) => {
    const ran = [];
    const tools = {
      count: {
        description: "Record a number in the test process",
        input: { type: "object", properties: { n: { type: "integer" } } },
        run: ({ n }) => {
          ran.push(n);
          return { n };
        },
      },
    };
    const { a, l } = await nativeChat(
      t,
      { interrupt_mode },
      [
        {
          meanwhile: () => a.steer("change course"),
          calls: [
            ["count", { n: 1 }],
            ["count", { n: 2 }],
          ],
        },
        { say: "done" },
      ],
      tools,
    );
    const done = await a.prompt("start");
    assert.equal(done.ok, true, done.why);
    assert.equal(done.text, "done");
    assert.deepEqual(ran, interrupt_mode === "wait" ? [1, 2] : []);
    assert.equal(l.asked.length, 2);
    for (const messages of [l.asked[1].body.messages, l.talk()]) {
      const at = messages.findIndex((m) => m.tool_calls?.length);
      assert.ok(at >= 0);
      const results = messages.slice(at + 1, at + 3);
      assert.deepEqual(
        results.map((m) => m.role),
        ["tool", "tool"],
      );
      assert.deepEqual(
        results.map((m) => m.tool_call_id),
        messages[at].tool_calls.map((c) => c.id),
      );
      if (interrupt_mode === "immediate")
        for (const result of results) assert.match(result.content, /sent a message meanwhile/);
      assert.deepEqual(users(messages), ["start", "change course"]);
    }
  });
}
