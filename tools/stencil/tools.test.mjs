import test from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

function run(name, args, input = "", status = 0) {
  const result = spawnSync(join(import.meta.dirname, "run"), [name, ...args], {
    input,
    encoding: "utf8",
    timeout: 15000,
  });
  assert.equal(result.status, status, name + " " + (result.error ?? result.stderr));
  return result.stdout.trim();
}

test("native utilities handle local fixtures", (t) => {
  const dir = mkdtempSync(join(tmpdir(), "stencil-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const file = join(dir, "example.js");
  const csv = join(dir, "rows.csv");
  writeFileSync(file, "let example = 1;\n");
  writeFileSync(csv, 'id,count\r\n"a,b",3\r\nx,4\r\n"a,b",1\r\n');
  assert.deepEqual(JSON.parse(run("stencil", ["duplicates", "id", csv])), [
    { label: "a,b", count: 2 },
  ]);
  assert.equal(JSON.parse(run("stencil", ["group", "id", csv]))[1].label, "x");
  run("stencil", ["image", csv], "", 2);
  run("stencil", ["group", "unknown", csv], "", 2);
  assert.match(run("bcsv", ["count", csv]), /^3\s+2$/);
  assert.match(run("bfd", ["example", dir]), /example.js/);
  assert.match(run("bgrep", ["example", file]), /example/);
  assert.match(run("bbat", [file]), /example/);
  assert.match(run("blood-loc", [dir]), /JavaScript/i);
  assert.match(run("bdu", [dir]), /stencil/);
  assert.match(run("bhash", [file]), /[0-9a-f]{32}/);
  run("bdiff", [file, file]);
  assert.equal(run("bfzf", ["ex"], "example\nword\n"), "example");
  assert.equal(run("bjq", [".n"], '{"n":2}'), "2");
  assert.deepEqual(JSON.parse(run("btoml", [], "n=2\n")), { n: 2 });
  assert.match(run("bmd", [], "# Example\n"), /Example/);
  assert.equal(run("bsed", ["s/a/b/"], "a\n"), "b");
  assert.equal(run("blood-sd", ["a", "b"], "a\n"), "b");
  assert.equal(run("bsort", [], "z\na\n"), "a\nz");
  assert.equal(run("bawk2", ["{print $2}"], "a b\n"), "b");
  assert.equal(run("bwc", ["-l"], "a\nb\n"), "2");
  assert.match(run("bsqlite", [":memory:", "select 42;"]), /42/);
  run("bbench", ["-w", "0", "-r", "1", "/usr/bin/true"]);
  run("../bbench", [], "", 64);
});

test(
  "macOS blocks IP binds even for benchmark children",
  { skip: process.platform !== "darwin" },
  () => {
    const command = `python3 -I -c 'import socket, sys
try:
    socket.socket().bind(("127.0.0.1", 0))
except PermissionError:
    sys.exit(0)
sys.exit(1)'`;
    run("bbench", ["-w", "0", "-r", "1", command]);
  },
);
