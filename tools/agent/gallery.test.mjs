// omp's `gallery`: the card of a tool call in each of its states, without a model.
import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { chmodSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { promisify } from "node:util";
import { BIN } from "./chat-bench.mjs";

const run = promisify(execFile);

test("gallery draws each tool in each state, narrowed, plain or pictured", async (t) => {
  const root = mkdtempSync(join(tmpdir(), "agent-gallery-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const env = {
    PATH: `${root}:${process.env.PATH}`,
    HOME: root,
    AGENT_CONFIG: join(root, "config"),
    AGENT_STATE: join(root, "state"),
  };
  const agent = (...words) => run(BIN, words, { env, cwd: root });
  const all = (await agent("gallery")).stdout;
  for (const tool of ["bash", "read", "write", "edit", "code_grep", "glob", "task"]) {
    for (const state of ["streaming", "progress", "success", "error"]) {
      assert.ok(all.includes(`── ${tool} · ${state}\n`), `${tool} ${state}`);
    }
  }
  assert.ok(all.includes("\x1b["), "in colour");
  const one = (await agent("gallery", "-t", "edit", "--state=done", "--plain")).stdout;
  assert.match(one, /^── edit · success\n● edit src\/main\.rs\n {2}- {5}run\(\);\n {2}\+ /);
  assert.ok(!one.includes("\x1b"));
  const narrow = (await agent("gallery", "-w", "12", "--plain", "-t", "bash")).stdout;
  assert.ok(
    narrow.split("\n").every((line) => [...line].length <= 12),
    narrow,
  );
  await assert.rejects(agent("gallery", "-t", "nothing"), /there is no tool nothing/);
  // Every tool a chat is offered has a card, and the other surfaces are drawn.
  for (const tool of ["lsp", "todo", "eval", "job"]) {
    assert.ok(all.includes(`── ${tool} · success\n`), tool);
  }
  for (const shape of ["box", "band", "claude", "pi", "borderless", "rule", "field", "rail"]) {
    assert.ok(all.includes(`── composer · ${shape}\n`), shape);
  }
  assert.ok(all.includes("── segment · context_pct\n"));
  const box = async () =>
    (await agent("gallery", "--composer", "box", "--plain", "-w", "100")).stdout;
  const compact = await box();
  assert.match(
    compact,
    /^── composer · box\n╭─ [^\n]*gallery-model ◕[^\n]*─╮\n╰─ Ask anything[^\n]*─╯/,
  );
  assert.ok(!compact.includes("── segment") && !compact.includes("· success"));
  mkdirSync(env.AGENT_CONFIG, { recursive: true });
  writeFileSync(
    join(env.AGENT_CONFIG, "config.json"),
    JSON.stringify({ statusLine: { compactThinkingLevel: false } }),
  );
  assert.match(
    await box(),
    /^── composer · box\n╭─ [^\n]*gallery-model \(high\)[^\n]*─╮\n╰─ Ask anything[^\n]*─╯/,
  );
  const segment = (await agent("gallery", "--segment", "token_total", "--plain")).stdout;
  assert.equal(segment, "── segment · token_total\n15.5k\n");
  const some = (await agent("gallery", "--surface", "segment", "--plain")).stdout;
  assert.match(some, /── segment · pr\nPR #128\n/);
  assert.match(some, /── segment · cache_hit\n64% cached\n/);
  await assert.rejects(agent("gallery", "--surface", "sidebar"), /Invalid --surface/);
  await assert.rejects(agent("gallery", "--segment", "nothing"), /no status-line segment nothing/);
  await assert.rejects(agent("gallery", "-s", "later"), /Invalid --state/);
  await assert.rejects(agent("gallery", "--screenshot"), /needs vhs/);
  // A stand-in for VHS, which keeps the script it is given.
  writeFileSync(
    join(root, "vhs"),
    '#!/bin/sh\n[ "$1" = --version ] && exit 0\ncp "$1" kept.tape\n',
  );
  chmodSync(join(root, "vhs"), 0o755);
  const shot = await agent("gallery", "--screenshot", "-o", "cards.png", "-t", "read");
  assert.equal(shot.stdout, "cards.png\n");
  const tape = readFileSync(join(root, "kept.tape"), "utf8");
  assert.match(tape, /Set FontSize 18\n/);
  assert.match(tape, /gallery '--surface=tool' '--tool=read'/);
  assert.match(tape, /Screenshot "cards\.png"/);
});
