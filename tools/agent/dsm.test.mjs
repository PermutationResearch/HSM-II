// Binary analysis: a small C program, looked into with binutils, and stand-ins
// for rizin and Ghidra that record what they are asked.
//   blood build -o agent && node --test dsm.test.mjs
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { chmodSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import test from "node:test";
import { server } from "./hands-bench.mjs";

const PROGRAM = `#include <stdio.h>
#include <string.h>
__attribute__((noinline)) int secret_check(const char *s) { return strcmp(s, "open sesame") == 0; }
__attribute__((noinline)) int gate(const char *s) { return secret_check(s) + 1; }
int main(int argc, char **argv) { printf("%d\\n", gate(argc > 1 ? argv[1] : "")); return 0; }
`;

function built(s) {
  writeFileSync(join(s.src, "p.c"), PROGRAM);
  execFileSync("cc", ["-O1", "-rdynamic", "-o", "prog", "p.c"], { cwd: s.src });
}

test("binutils gives functions, code, strings, symbols and who calls whom", async (t) => {
  const s = server(t, [], { settings: { disassembler: { backend: "binutils" } } });
  built(s);
  assert.ok((await s.raw("tools/list", {})).tools.some((x) => x.name === "dsm"));
  const d = async (args) => {
    const r = await s.call("dsm", { path: "prog", ...args });
    assert.equal(r.bad, false, `${JSON.stringify(args)}: ${r.text}`);
    return r.text;
  };
  assert.match(await d({ action: "headers" }), /file format elf/);
  const functions = await d({ action: "functions" });
  assert.match(functions, /0x[0-9a-f]+ {2}secret_check/);
  assert.match(await d({ action: "overview" }), /\.text[^]*gate/);
  assert.match(await d({ action: "symbols" }), / T main/);
  assert.match(await d({ action: "imports" }), /strcmp/);
  assert.match(await d({ action: "exports" }), /secret_check/);
  assert.match(await d({ action: "strings", filter: "sesame" }), /open sesame/);
  const asm = await d({ action: "disasm", target: "gate" });
  assert.match(asm, /<gate>:[^]*call.*<secret_check>/);
  assert.doesNotMatch(asm, /<main>:/);
  const at = functions.match(/(0x[0-9a-f]+) {2}gate/)[1];
  assert.match(await d({ action: "disasm", target: at }), /<gate>:/);
  const calls = await d({ action: "xrefs", target: "secret_check" });
  assert.match(calls, /called by gate at 0x/);
  assert.match(calls, /calls strcmp/);
  assert.match(await d({ action: "hexdump", target: at, size: 16 }), /Contents of section/);

  const read = async (path) => (await s.call("read", { path })).text;
  assert.match(await read("prog"), /file format elf[^]*Views: prog:overview/);
  assert.match(await read("prog:strings"), /open sesame/);
  assert.match(await read("prog:gate:asm"), /<gate>:/);
  assert.match(await read("prog:gate"), /<gate>:/);
  assert.match(await read("prog:xrefs:gate"), /called by main/);

  const bad = async (args) => {
    const r = await s.call("dsm", { path: "prog", ...args });
    assert.equal(r.bad, true, r.text);
    return r.text;
  };
  assert.match(await bad({ action: "disasm", target: "nothing_here" }), /no function/);
  assert.match(await bad({ action: "disasm", target: "a;!id" }), /not a plain name/);
  assert.match(await bad({ action: "decompile", target: "gate" }), /no decompiler/);
  assert.match(await bad({ action: "headers", path: "gone" }), /no file/);
  // Looking changes nothing.
  assert.equal(
    execFileSync("git", ["status", "--porcelain"], { cwd: s.src }).toString(),
    "?? p.c\n?? prog\n",
  );
});

/** A program that writes down its words and answers. */
function standIn(dir, name, body) {
  mkdirSync(dir, { recursive: true });
  writeFileSync(join(dir, name), `#!/bin/sh\n${body}\n`);
  chmodSync(join(dir, name), 0o755);
}

test("rizin and Ghidra are asked when they are there, with plain words only", async (t) => {
  // Stand-ins in the project, which confined commands can read.
  const PATH = `${process.env.PATH}`;
  const here = server(t, [], { env: { PATH: `./bin:${PATH}` } });
  built(here);
  standIn(join(here.src, "bin"), "rizin", 'printf "rizin:"; printf " [%s]" "$@"; echo');
  const r = await here.call("dsm", { action: "disasm", path: "prog", target: "gate" });
  assert.equal(r.bad, false, r.text);
  assert.match(r.text, /^rizin: \[-q\] \[-N\] .*\[aaa;pdf @ gate\] \[--\] \[prog\]/);
  const x = await here.call("dsm", { action: "xrefs", path: "prog", target: "gate" });
  assert.match(x.text, /aaa;axt @ gate;axff @ gate/);
  const no = await here.call("dsm", { action: "disasm", path: "prog", target: "gate;!id" });
  assert.match(no.text, /not a plain name/);

  const ghidra = server(t, [], { env: { GHIDRA_INSTALL_DIR: "ghidra" } });
  built(ghidra);
  standIn(
    join(ghidra.src, "ghidra/support"),
    "analyzeHeadless",
    'echo "int gate(void) { /* $9 */ }" > "${10}"',
  );
  const c = await ghidra.call("dsm", { action: "decompile", path: "prog", target: "gate" });
  assert.equal(c.bad, false, c.text);
  assert.match(c.text, /int gate\(void\) \{ \/\* gate \*\/ \}/);
});
