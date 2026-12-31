// `.env` files stay closed to every tool, and what is said about them stays the same,
// though plain questions about a path no longer search the whole checkout.
import test from "node:test";
import assert from "node:assert/strict";
import { mkdirSync, symlinkSync, writeFileSync } from "node:fs";
import { join } from "node:path";

import { lab } from "./chat-bench.mjs";

const SECRET = "TOPSECRET-4417";

test("no tool shows what is in a .env file", { skip: process.platform !== "linux" }, async (t) => {
  const read = (path) => ["read", { path }];
  const calls = [
    read("greet.txt"),
    read(".env"),
    read("deep/er/.env.local"),
    read("link.txt"),
    read("folder-link/.env.local"),
    read(".env.example"),
    ["bash", { command: "cat .env link.txt deep/er/.env.local; echo done" }],
    ["grep", { pattern: "TOPSECRET", path: "." }],
    [
      "bash",
      {
        command:
          "cp .env copy.txt; mv .env moved.txt; ln .env hard.txt; cat copy.txt moved.txt hard.txt; echo ended",
      },
    ],
    read("copy.txt"),
    read("moved.txt"),
  ];
  const l = await lab(t, [...calls.map((c) => ({ calls: [c] })), { say: "finished" }]);
  mkdirSync(join(l.src, "deep/er"), { recursive: true });
  writeFileSync(join(l.src, ".env"), `KEY=${SECRET}\n`);
  writeFileSync(join(l.src, "deep/er/.env.local"), `KEY=${SECRET}\n`);
  writeFileSync(join(l.src, ".env.example"), "KEY=shown\n");
  symlinkSync(".env", join(l.src, "link.txt"));
  symlinkSync("deep/er", join(l.src, "folder-link"));
  const r = await l.pipe("go\n");
  assert.equal(r.code, 0, r.err);
  const last = JSON.stringify(l.asked.at(-1).body.messages);
  assert.equal(l.asked.length, calls.length + 1);
  assert.ok(!last.includes(SECRET) && !r.out.includes(SECRET), last);
  const told = l.asked
    .at(-1)
    .body.messages.filter((m) => m.role === "tool")
    .map((m) => m.content);
  assert.match(told[0], /hello/);
  for (const k of [1, 2, 3, 4]) assert.match(told[k], /character device/, `${k}: ${told[k]}`);
  assert.match(told[5], /shown/);
});
