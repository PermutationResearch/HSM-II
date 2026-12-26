import assert from "node:assert/strict";
import { once } from "node:events";
import { spawn, spawnSync } from "node:child_process";
import { chmodSync, copyFileSync, mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const client = fileURLToPath(new URL("./abhost", import.meta.url));
function fixture(t) {
  const dir = mkdtempSync(join(tmpdir(), "abhost fixture "));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const host = join(dir, "host.mjs");
  copyFileSync(new URL("./fixtures/host.mjs", import.meta.url), host);
  chmodSync(host, 0o700);
  return host;
}

function run(t, args, { mode, input, host = fixture(t) } = {}) {
  return spawnSync(client, ["--host", host, ...args], {
    input,
    encoding: "utf8",
    timeout: 35000,
    env: {
      PATH: process.env.PATH,
      HOME: process.env.HOME,
      TMPDIR: process.env.TMPDIR,
      HOST_CASE: mode ?? "",
    },
  });
}
function messages(result) {
  assert.equal(result.status, 0, result.stderr || result.error?.message);
  return result.stdout
    .trimEnd()
    .split("\n")
    .map((line) => JSON.parse(line));
}

test("a single host receives hello then sequential requests with UTF-8 payloads", (t) => {
  const open = { op: "open", url: "data:text/plain,été" };
  const blocks = { op: "blocks" };
  const result = run(t, ["--request", JSON.stringify(open), "--request", JSON.stringify(blocks)]);
  assert.deepEqual(messages(result), [
    { welcome: { revision: 2, ops: ["browser", "dom"] } },
    { id: 1, browser: { ok: open } },
    { id: 2, browser: { ok: blocks } },
  ]);
});

test("stdio reads a stream of operations including a final line without a newline", (t) => {
  const input = '\n{"op":"blocks"}\r\n{"op":"state","block":5}';
  const [, first, second] = messages(run(t, ["--stdio"], { input }));
  assert.deepEqual(first, { id: 1, browser: { ok: { op: "blocks" } } });
  assert.deepEqual(second, { id: 2, browser: { ok: { op: "state", block: 5 } } });
});

test("an idle stdin cannot strand the host beyond the session deadline", async (t) => {
  const child = spawn(client, ["--host", fixture(t), "--stdio", "--timeout-ms", "1200"], {
    timeout: 5000,
    env: { PATH: process.env.PATH },
  });
  let output = "";
  let errors = "";
  child.stdout.on("data", (part) => (output += part));
  child.stderr.on("data", (part) => (errors += part));
  const [status] = await once(child, "close");
  assert.equal(status, 1, errors);
  assert.ok(JSON.parse(output).welcome);
  assert.match(errors, /time/i);
});

for (const [mode, expected] of [
  ["short", /truncated frame/],
  ["oversized", /invalid response length/],
  ["bad-json", /invalid JSON/],
  ["no-browser", /browser support/],
  ["wrong-id", /unexpected reply ID/],
  ["refuse", /not_found.*no block/],
  ["timeout", /time/i],
]) {
  test(`fails closed on ${mode}`, (t) => {
    const result = run(
      t,
      ["--timeout-ms", mode === "timeout" ? "300" : "3000", "--request", '{"op":"blocks"}'],
      { mode },
    );
    assert.equal(result.status, 1, result.stderr);
    assert.match(result.stderr, expected);
    assert.doesNotMatch(result.stdout, /"ok"/);
  });
}

test("a valid reply does not hide a later host failure", (t) => {
  const result = run(t, ["--request", '{"op":"blocks"}'], { mode: "crash" });
  assert.equal(result.status, 1);
  assert.match(result.stderr, /exited unsuccessfully/);
  assert.deepEqual(JSON.parse(result.stdout.trimEnd().split("\n")[1]), {
    id: 1,
    browser: { ok: { op: "blocks" } },
  });
});

test("minimum revision and malformed operations fail before a browser call", (t) => {
  const old = run(t, ["--min-revision", "3"]);
  assert.equal(old.status, 1);
  assert.match(old.stderr, /below requested 3/);
  assert.equal(old.stdout, "");
  const invalid = run(t, ["--request", "{}"]);
  assert.equal(invalid.status, 1);
  assert.match(invalid.stderr, /needs an op/);
});

if (process.env.ABHOST_BIN) {
  test("real ABHost opens and lists a local blank page", (t) => {
    const result = run(
      t,
      ["--request", '{"op":"open","url":"about:blank"}', "--request", '{"op":"blocks"}'],
      { host: process.env.ABHOST_BIN },
    );
    const [welcome, opened, listed] = messages(result);
    assert.ok(welcome.welcome.ops.includes("browser"));
    const { block } = opened.browser.ok;
    assert.ok(Number.isSafeInteger(block) && block > 0);
    assert.ok(listed.browser.ok.blocks.some((entry) => entry.block === block));
  });
}
