import assert from "node:assert/strict";
import test from "node:test";

import { main, parseCliArgs } from "./cli.js";
import { detectCodingAgent, rootHelp } from "./cli-parse.js";

async function run(argv: string[], env: Record<string, string | undefined> = {}): Promise<{ code: number; out: string; err: string }> {
  let out = "";
  let err = "";
  const code = await main(argv, {
    env,
    stdout: (text) => { out += text; },
    stderr: (text) => { err += text; },
    terminal: { stdoutIsTTY: false, stdinIsTTY: false, stderrIsTTY: false },
  });
  return { code, out, err };
}

test("whoami is sign-in state, the same command as auth status", () => {
  assert.deepEqual(parseCliArgs(["whoami"]), { kind: "auth_status" });
  assert.deepEqual(parseCliArgs(["whoami"]), parseCliArgs(["auth", "status"]));
});

test("--version and -V print the version without a host", async () => {
  for (const flag of ["--version", "-V", "version"]) {
    const result = await run([flag]);
    assert.equal(result.code, 0, `${flag} exits 0`);
    assert.match(result.out, /^\d+\.\d+\.\d+/, `${flag} prints a version`);
  }
});

test("schema --help is help for schema, not a topic called --help", async () => {
  const result = await run(["schema", "--help"]);
  assert.equal(result.code, 0, result.err);
  assert.match(result.out, /company-os schema/);
});

test("--map lists every visible command as a tree, as paths, or as JSON", async () => {
  const tree = await run(["--map"]);
  assert.equal(tree.code, 0);
  assert.match(tree.out, /^company-os\n/);
  assert.match(tree.out, /\n {2}task\n(?: {4}.*\n)* {4}run {2}— /, "groups list their subcommands");

  const paths = await run(["--map=paths"]);
  assert.match(paths.out, /task run\s+\S/);

  const json = await run(["--map=json"]);
  const rows = JSON.parse(json.out) as Array<{ path: string; summary: string; effect: string; aliases?: string[] }>;
  const status = rows.find((row) => row.path === "auth status");
  assert.ok(status, "auth status is listed");
  assert.ok(status.aliases?.includes("whoami"), "aliases are listed");
  assert.ok(!rows.some((row) => row.path === "__complete"), "hidden commands are omitted");

  const bad = await run(["--map=xml"]);
  assert.equal(bad.code, 2, "an unknown map format is a usage error");
});

test("root help adds agent guidance only when a coding agent is detected", async () => {
  assert.equal(detectCodingAgent({}), undefined);
  assert.equal(detectCodingAgent({ CLAUDECODE: "1" }), "CLAUDECODE");
  assert.equal(detectCodingAgent({ AGENT: "1" }), undefined, "a bare AGENT variable is too generic");
  assert.doesNotMatch(rootHelp({}), /\[Agent guidance\]/);
  assert.match(rootHelp({ CLAUDECODE: "1" }), /\[Agent guidance\]/);

  const human = await run(["--help"], {});
  assert.doesNotMatch(human.out, /\[Agent guidance\]/);
  const agent = await run(["--help"], { CODEX_SANDBOX: "seatbelt" });
  assert.match(agent.out, /\[Agent guidance\][\s\S]*--dry-run/);
});
