import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, existsSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import papercutExtension from "../extensions/papercut.ts";

const executable = new URL("../bin/papercut", import.meta.url).pathname;

function fixture(t) {
  const directory = mkdtempSync(join(tmpdir(), "papercut-test-"));
  t.after(() => rmSync(directory, { recursive: true, force: true }));
  return { directory, legacy: join(directory, "papercuts.md"), selected: join(directory, "repo", "cuts.md") };
}

function cli(directory, args, extra = {}) {
  return spawnSync("bash", [executable, ...args], {
    encoding: "utf8",
    env: { ...process.env, HSM_PAPERCUT_FILE: "", PI_CODING_AGENT_DIR: directory, ...extra },
  });
}

test("CLI help prints usage without creating a log", (t) => {
  const { directory, legacy } = fixture(t);
  const result = cli(directory, ["--help"]);
  assert.equal(result.status, 0, result.stderr);
  assert.match(result.stdout, /usage:/i);
  assert.equal(existsSync(legacy), false, "help must not become a papercut");
});

test("CLI accepts an explicit writable file without replacing legacy history", (t) => {
  const { directory, legacy, selected } = fixture(t);
  writeFileSync(legacy, "existing history\n");
  const result = cli(directory, ["--file", selected, "sandbox capture failed"]);
  assert.equal(result.status, 0, result.stderr);
  assert.equal(readFileSync(legacy, "utf8"), "existing history\n");
  assert.match(readFileSync(selected, "utf8"), /\[manual\] sandbox capture failed/);
});

test("CLI rejects blank summaries without creating a log", (t) => {
  const { directory, legacy } = fixture(t);
  const result = cli(directory, [" \n\t "]);
  assert.equal(result.status, 64);
  assert.equal(existsSync(legacy), false);
});

test("CLI rejects an unknown option without recording it", (t) => {
  const { directory, legacy } = fixture(t);
  assert.equal(cli(directory, ["--hep"]).status, 64);
  assert.equal(existsSync(legacy), false);
});

test("CLI supports literal option-like summaries after --", (t) => {
  const { directory, legacy } = fixture(t);
  assert.equal(cli(directory, ["--", "--help broke"]).status, 0);
  assert.match(readFileSync(legacy, "utf8"), /\[manual\] --help broke/);
});

test("CLI environment file override appends to the selected log", (t) => {
  const { directory, legacy, selected } = fixture(t);
  const result = cli(directory, ["tool failed"], { HSM_PAPERCUT_FILE: selected });
  assert.equal(result.status, 0, result.stderr);
  assert.equal(existsSync(legacy), false);
  assert.match(readFileSync(selected, "utf8"), /tool failed/);
});

test("extension honors the same explicit file override", async (t) => {
  const { directory, legacy, selected } = fixture(t);
  const oldFile = process.env.HSM_PAPERCUT_FILE;
  const oldDirectory = process.env.PI_CODING_AGENT_DIR;
  process.env.HSM_PAPERCUT_FILE = selected;
  process.env.PI_CODING_AGENT_DIR = directory;
  t.after(() => {
    if (oldFile === undefined) delete process.env.HSM_PAPERCUT_FILE;
    else process.env.HSM_PAPERCUT_FILE = oldFile;
    if (oldDirectory === undefined) delete process.env.PI_CODING_AGENT_DIR;
    else process.env.PI_CODING_AGENT_DIR = oldDirectory;
  });
  let registered;
  papercutExtension({ registerTool: (tool) => { registered = tool; }, registerCommand: () => {} });
  const result = await registered.execute("capture-1", { summary: "extension failed", context: "safe evidence" }, undefined, undefined, { cwd: directory });
  assert.match(result.content[0].text, /Recorded papercut/);
  assert.equal(existsSync(legacy), false);
  assert.match(readFileSync(selected, "utf8"), /Context: safe evidence/);
});
