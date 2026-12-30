// What a program does with omp's SDK, done over our two protocols. The rows of
// sdk.md name these tests and those of the flags that stand for its options.
import { test } from "node:test";
import assert from "node:assert/strict";
import { lab } from "./chat-bench.mjs";
import { rpc } from "./rpc-client.mjs";

test("a chat gone on keeps its model, and the program sees what is at hand", async (t) => {
  const l = await lab(t, [{ say: "one" }, { say: "two" }]);
  const first = rpc(t, l);
  await first.wait((f) => f.type === "ready");
  await first.data("set_model", { provider: "custom", modelId: "m-large" });
  await first.prompt("hello");
  const { sessionId } = await first.data("get_state");
  const commands = await first.data("get_available_commands");
  assert.ok(commands.commands.some((c) => c.name === "compact"));
  assert.equal(await first.close(), 0, first.errors());

  const again = rpc(t, l, ["--resume", sessionId]);
  await again.wait((f) => f.type === "ready");
  await again.prompt("and");
  assert.equal(l.asked.at(-1).body.model, "m-large");
  assert.equal((await again.data("get_state")).messageCount, 4);
  assert.equal(await again.close(), 0, again.errors());

  const out = await l.pipe('{"get":"chats","id":1}\n{"get":"tools","id":2}\n', "--json");
  const replies = out.out
    .split("\n")
    .filter((line) => line.startsWith('{"type":"reply"'))
    .map((line) => JSON.parse(line));
  const data = (id) => replies.find((r) => r.id === id).data;
  assert.ok(
    data(1).some((c) => c.chat === sessionId),
    out.out,
  );
  const names = data(2).map((x) => x.name);
  for (const name of ["read", "bash", "write"]) assert.ok(names.includes(name), out.out);
});

test("a program's session can count as a helper of its own", async (t) => {
  const offered = async (...flags) => {
    const l = await lab(t, [{ say: "ok" }]);
    const chat = rpc(t, l, ["--helpers", "3", ...flags]);
    await chat.wait((f) => f.type === "ready");
    await chat.prompt("hello");
    assert.equal(await chat.close(), 0, chat.errors());
    return l.asked[0].body.tools.map((x) => x.name ?? x.function.name);
  };
  assert.ok((await offered()).includes("crew"));
  const below = await offered(
    "--task-depth=5",
    "--parent-task-prefix",
    "Host",
    "--no-bind-process-state",
  );
  assert.ok(!below.includes("crew"), below.join(" "));
});
