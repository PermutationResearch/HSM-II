// `tools.commands`: rarely used tools as commands of bash.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { once } from "node:events";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { join } from "node:path";
import { test } from "node:test";
import { BIN, lab } from "./chat-bench.mjs";

const agent = (l, ...words) => spawnSync(BIN, words, { env: l.env, encoding: "utf8", cwd: l.src });

const config = (l, value) => {
  mkdirSync(join(l.root, "config"), { recursive: true });
  writeFileSync(join(l.root, "config", "config.json"), JSON.stringify(value));
};
const answers = (l) =>
  l.asked
    .at(-1)
    .body.messages.filter((m) => m.role === "tool")
    .map((m) => m.content);
const offered = (l) => l.asked[0].body.tools.map((t) => t.function);
const bash = (command) => ({ calls: [["bash", { command }]] });

/** An MCP server with one tool, which adds one to `a`. */
async function sums(t) {
  const server = createServer(async (req, res) => {
    const ask = JSON.parse((await req.setEncoding("utf8").toArray()).join("") || "{}");
    if (ask.id === undefined) return res.writeHead(202).end();
    const result = {
      initialize: { protocolVersion: "2025-06-18", capabilities: {} },
      "tools/list": {
        tools: [
          {
            name: "add",
            description: "Adds one. To a number.",
            inputSchema: {
              type: "object",
              required: ["a"],
              properties: { a: { type: "integer", description: "The number" } },
            },
          },
        ],
      },
      "tools/call": { content: [{ type: "text", text: `sum ${ask.params?.arguments?.a + 1}` }] },
    }[ask.method];
    res
      .writeHead(200, { "content-type": "application/json" })
      .end(JSON.stringify({ jsonrpc: "2.0", id: ask.id, result }));
  }).listen(0, "127.0.0.1");
  await once(server, "listening");
  t.after(() => server.close());
  return `http://127.0.0.1:${server.address().port}/mcp`;
}

test("tools.commands: a rarely used tool is a command of bash", async (t) => {
  const url = await sums(t);
  const l = await lab(t, [
    bash("papercut --help"),
    bash("papercut --summary 'slow thing' --category friction && echo after"),
    bash('printf \'{"summary":"piped"}\' | papercut; echo "status $?"'),
    bash("papercut stray words || echo refused"),
    bash("for n in 4 9; do sums__add --a $n; done; sums__add '{\"a\":1}'"),
    bash("sums__add 6 | tr a-z A-Z"),
    { say: "done" },
  ]);
  config(l, { tools: { commands: true, commandNotices: true } });
  assert.equal(agent(l, "mcp", "add", "sums", url).status, 0);
  const out = await l.pipe("go\n");
  const names = offered(l).map((f) => f.name);
  assert.ok(!names.includes("papercut") && !names.includes("sums__add"), names.join(" "));
  assert.ok(names.includes("bash") && names.includes("read") && names.includes("edit"));
  const { description } = offered(l).find((f) => f.name === "bash");
  assert.match(description, /- papercut: Note a dead end/);
  assert.match(description, /- sums__add: Adds one\./);
  assert.match(out.out + out.err, /now commands of bash: sums__add/);
  const said = answers(l);
  assert.match(said[0], /--summary <string> \(required\)/);
  assert.match(said[1], /after/);
  assert.match(said[2], /status 0/);
  assert.match(said[3], /say which argument[\s\S]*refused/);
  assert.match(said[4], /sum 5[\s\S]*sum 10[\s\S]*sum 2/);
  assert.match(said[5], /SUM 7/);
});

test("tools.commandDocs inline puts the help in the prompt; off, all stay tools", async (t) => {
  const inline = await lab(t, [{ say: "done" }]);
  config(inline, { tools: { commands: true, commandDocs: "inline" } });
  await inline.pipe("go\n");
  assert.match(
    offered(inline).find((f) => f.name === "bash").description,
    /papercut '\{JSON\}'[\s\S]*--summary <string> \(required\)/,
  );
  const off = await lab(t, [{ say: "done" }]);
  await off.pipe("go\n");
  assert.ok(offered(off).some((f) => f.name === "papercut"));
});

test("tools.commands is off unless set, and on with omp's choices", async (t) => {
  for (const [value, mounted] of [
    [{}, false],
    [{ defaults: { set: "omp" } }, true],
    [{ defaults: { set: "omp" }, tools: { commands: false } }, false],
  ]) {
    const l = await lab(t, [{ say: "done" }]);
    config(l, value);
    await l.pipe("go\n");
    const names = offered(l).map((f) => f.name);
    assert.equal(!names.includes("papercut"), mounted, names.join(" "));
  }
});
