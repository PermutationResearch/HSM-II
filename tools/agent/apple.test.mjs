// `apple/on-device`. The Swift program is compiled and run on a Mac only; here a
// script stands in for it, to check what it is given and what is made of it.

import test from "node:test";
import assert from "node:assert/strict";
import { chmodSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";

import { lab } from "./chat-bench.mjs";

function standIn(l, script) {
  const dir = join(l.root, "mac");
  mkdirSync(dir);
  writeFileSync(join(dir, "apple"), script);
  chmodSync(join(dir, "apple"), 0o755);
  l.env.AGENT_MAC_STAND_IN = dir;
}

const event = (delta, finish) =>
  `data: ${JSON.stringify({ choices: [{ index: 0, delta, finish_reason: finish }] })}`;

test("apple/on-device is answered by the program, with its tool calls run", async (t) => {
  const l = await lab(t, []);
  const seen = join(l.root, "request.json");
  const read = { name: "read", arguments: JSON.stringify({ path: "greet.txt" }) };
  const call = { index: 0, id: "apple-1", type: "function", function: read };
  standIn(
    l,
    `#!/bin/sh
cp "$1" ${seen}
if grep -q '"role":"tool"' "$1"; then
  echo '${event({ content: "the file says " })}'
  echo '${event({ content: "hello" }, "stop")}'
else
  echo '${event({ role: "assistant", tool_calls: [call] }, "tool_calls")}'
fi
echo 'data: [DONE]'
`,
  );
  const r = await l.pipe("what does greet.txt say?\n", "--model", "apple/on-device");
  assert.match(r.out, /the file says hello/, r.err);
  const body = JSON.parse(readFileSync(seen, "utf8"));
  assert.equal(body.stream, true);
  assert.match(body.messages.at(-1).content, /hello/);
  assert.ok(body.tools.some((x) => x.function.name === "read"));
});

test("what the program says is wrong is said", async (t) => {
  const l = await lab(t, []);
  standIn(
    l,
    "#!/bin/sh\necho 'Apple Intelligence is off: turn it on in System Settings'\nexit 1\n",
  );
  const r = await l.pipe("hi\n", "--model", "apple/on-device");
  assert.match(r.out + r.err, /Apple Intelligence is off/);
});

test("without a Mac it says where the model is", async (t) => {
  const l = await lab(t, []);
  const r = await l.pipe("hi\n", "--model", "apple/on-device");
  if (process.platform === "linux") assert.match(r.out + r.err, /only on a Mac/);
});
