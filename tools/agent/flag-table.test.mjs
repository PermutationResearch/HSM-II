// The table of the flags read before the parser: each is in the help of its
// command and in the shell completions, and reading goes by it.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { BIN, lab } from "./chat-bench.mjs";

const source = readFileSync(join(import.meta.dirname, "start_table.blood"), "utf8");
const rows = [
  ...source.matchAll(/StartFlag \{ on: "([^"]+)", flag: "([^"]+)", short: "([^"]*)"/gu),
];

test("every flag of the table is in the help of its commands", async (t) => {
  assert.ok(rows.length > 90, `${rows.length} rows`);
  const l = await lab(t, []);
  const helps = new Map();
  const help = (command) => {
    if (!helps.has(command)) {
      const r = spawnSync(BIN, [command, "--help"], { env: l.env, encoding: "utf8" });
      assert.equal(r.status, 0, `${command} --help: ${r.stderr}`);
      helps.set(command, r.stdout);
    }
    return helps.get(command);
  };
  const missing = [];
  for (const [, commands, flag] of rows)
    for (const command of commands.split(" "))
      if (!new RegExp(`${flag}(?![a-z-])`, "u").test(help(command)))
        missing.push(`${command} ${flag}`);
  assert.deepEqual(missing, []);
  const all = spawnSync(BIN, ["--help"], { env: l.env, encoding: "utf8" });
  assert.equal(all.status, 0, all.stderr);
  assert.match(all.stdout, /\bgit\b/u);
  const completions = spawnSync(BIN, ["completions", "bash"], { env: l.env, encoding: "utf8" });
  assert.equal(completions.status, 0, completions.stderr);
  for (const flag of ["--plan-yolo", "--concurrency", "--api-key"])
    assert.ok(completions.stdout.includes(flag), flag);
});

test("a flag of the table is read with its value, both spellings", async (t) => {
  const l = await lab(t, []);
  const file = join(l.root, "over.json");
  writeFileSync(file, JSON.stringify({ providers: { here: { url: l.url } } }));
  for (const words of [["--config", file], [`--config=${file}`]]) {
    const r = spawnSync(BIN, ["models", "here", ...words], { env: l.env, encoding: "utf8" });
    assert.doesNotMatch(r.stderr, /unexpected|unknown/iu, r.stderr);
  }
  const short = spawnSync(BIN, ["models", "-e"], { env: l.env, encoding: "utf8" });
  assert.equal(short.status, 2);
  assert.match(short.stderr, /--extension takes a value/u);
  const ssh = spawnSync(BIN, ["ssh", "add", "box", "--port"], { env: l.env, encoding: "utf8" });
  assert.match(ssh.stderr, /--port takes a value/u);
});
