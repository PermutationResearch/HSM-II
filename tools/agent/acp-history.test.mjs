import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { existsSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import test from "node:test";
import { BIN, lab } from "./chat-bench.mjs";

test("ACP reload preserves user and assistant roles across turns", async (t) => {
  const l = await lab(t, [{ say: "First reply" }, { say: "Second reply" }]);
  const chat = await l.pipe("First request\nSecond request\n", "--engine", "local");
  assert.equal(chat.code, 0, chat.err);
  const sessionId = l.state()[0];
  const request = {
    jsonrpc: "2.0",
    id: 1,
    method: "session/load",
    params: { cwd: l.src, sessionId, mcpServers: [] },
  };
  // Loading by exact ID should not wait for a repository scan.
  const marker = join(l.root, "listed-worktrees");
  writeFileSync(
    join(l.root, "git"),
    `#!/bin/sh
case "$*" in
  *"worktree list"*) touch "$WORKTREE_MARKER"; exit 1 ;;
esac
PATH="$ORIGINAL_PATH" exec git "$@"
`,
    { mode: 0o700 },
  );
  Object.assign(l.env, {
    PATH: l.root + ":" + l.env.PATH,
    ORIGINAL_PATH: l.env.PATH,
    WORKTREE_MARKER: marker,
  });
  const load = spawnSync(
    BIN,
    ["chat", l.src, "--acp", "--engine", "local", "--model", "m", "--url", l.url],
    { input: JSON.stringify(request) + "\n", env: l.env, encoding: "utf8", timeout: 15000 },
  );
  assert.equal(load.status, 0, load.stderr);
  assert.equal(existsSync(marker), false);
  const rows = load.stdout
    .trim()
    .split("\n")
    .map((line) => JSON.parse(line));
  assert.equal(rows.at(-1).result.sessionId, sessionId);
  assert.deepEqual(
    rows
      .filter((r) => r.method === "session/update")
      .map(({ params }) => {
        assert.equal(params.sessionId, sessionId);
        return [params.update.sessionUpdate, params.update.content.text];
      }),
    [
      ["user_message_chunk", "First request"],
      ["agent_message_chunk", "First reply"],
      ["user_message_chunk", "Second request"],
      ["agent_message_chunk", "Second reply"],
    ],
  );
});

test("ACP lists sessions by project and replays completed tool pairs", async (t) => {
  const l = await lab(t, [{ calls: [["read", { path: "greet.txt" }]] }, { say: "Found it." }]);
  const chat = await l.pipe("Read the greeting\n", "--engine", "local");
  assert.equal(chat.code, 0, chat.err);
  const sessionId = l.state()[0];
  const requests = [
    ["initialize", { protocolVersion: 1 }],
    ["session/list", { cwd: l.src }],
    ["session/list", { cwd: join(l.src, "elsewhere") }],
    ["session/load", { cwd: l.src, sessionId, mcpServers: [] }],
  ].map(([method, params], i) => JSON.stringify({ jsonrpc: "2.0", id: i + 1, method, params }));
  const load = spawnSync(
    BIN,
    ["chat", l.src, "--acp", "--engine", "local", "--model", "m", "--url", l.url],
    { input: requests.join("\n") + "\n", env: l.env, encoding: "utf8", timeout: 20000 },
  );
  assert.equal(load.status, 0, load.stderr);
  const rows = load.stdout
    .trim()
    .split("\n")
    .map((line) => JSON.parse(line));
  assert.ok(rows[0].result.agentCapabilities.sessionCapabilities.list);
  assert.equal(rows[1].result.sessions[0].sessionId, sessionId);
  assert.deepEqual(rows[2].result.sessions, []);
  const updates = rows.filter((r) => r.method === "session/update").map((r) => r.params.update);
  assert.deepEqual(
    updates.map((u) => u.sessionUpdate),
    ["user_message_chunk", "tool_call", "tool_call_update", "agent_message_chunk"],
  );
  assert.equal(updates[1].toolCallId, updates[2].toolCallId);
  assert.equal(updates[1].title, "read");
  assert.match(updates[2].content[0].content.text, /hello/);
  assert.equal(l.asked.length, 2);
});
