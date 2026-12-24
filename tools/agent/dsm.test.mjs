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

test("a database holds names, comments, types and functions; the program stays as it was", async (t) => {
  const s = server(t, ["--answering"], { settings: { disassembler: { backend: "binutils" } } });
  built(s);
  const before = readFileSync(join(s.src, "prog"));
  const d = async (args) => {
    const r = await s.call("dsm", args);
    assert.equal(r.bad, false, `${JSON.stringify(args)}: ${r.text}`);
    return r.text;
  };
  const id = (await d({ action: "open", path: "prog" })).match(/database (\S+)/)[1];
  assert.match(await d({ action: "list" }), new RegExp(id));
  await d({ action: "rename", id, target: "secret_check", name: "password_ok" });
  await d({ action: "comment", id, target: "gate", text: "the way in" });
  await d({ action: "set_type", id, target: "gate", decl: "int gate(const char *given)" });
  const gate = await d({ action: "disasm", path: "prog", target: "gate" });
  assert.match(gate, /^\/\/ int gate\(const char \*given\)\n; the way in\n/);
  assert.match(gate, /<password_ok>/);
  assert.match(await d({ action: "functions", path: "prog" }), /password_ok/);
  assert.match(
    await d({ action: "disasm", path: "prog", target: "password_ok" }),
    /<password_ok>:/,
  );
  const at = gate.match(/\n\s*([0-9a-f]+):\s+call/)[1];
  await d({ action: "comment", id, target: `0x${at}`, text: "asks the guard" });
  assert.match(
    await d({ action: "disasm", path: "prog", target: "gate" }),
    /call.*; asks the guard/,
  );
  await d({ action: "make_function", id, target: `0x${at}` });
  assert.match(await d({ action: "functions", path: "prog" }), new RegExp(`0x${at} {2}sub_${at}`));
  assert.match(await d({ action: "disasm", path: "prog", target: `sub_${at}` }), /call/);
  assert.equal(
    (await d({ action: "disasm", path: "prog", target: "gate", lines: "1-2" })).split("\n").length,
    2,
  );
  const read = async (path) => (await s.call("read", { path })).text;
  assert.match(await read("prog:strings:2-4"), /^2\t[^\n]*\n3\t[^\n]*\n4\t/);
  assert.match(await read("prog:gate:asm"), /password_ok/);
  assert.match(await d({ action: "get", id }), /"renames":\[\{/);

  // A script asks, as a shell command would, and cannot write the program.
  writeFileSync(join(s.root, "desk/leaves.json"), '{"ask":["python3*"]}');
  const asked = s.answer("y");
  const out = await d({
    action: "exec",
    id,
    code: "rename('main', 'entry')\nprint(callers('password_ok'))\nprint(len(read_bytes('gate', 8)))\nlen(strings('sesame'))",
  });
  assert.match(await asked, /python3/);
  assert.equal(out, "['gate']\n8\n1\n");
  assert.match(await d({ action: "functions", path: "prog" }), /entry/);
  s.answer("y");
  const wrote = await s.call("dsm", {
    action: "exec",
    id,
    code: `open(${JSON.stringify(join(s.src, "prog"))}, 'ab').write(b'x')`,
  });
  assert.equal(wrote.bad, true, wrote.text);
  s.answer("n");
  assert.match((await s.call("dsm", { action: "exec", id, code: "1" })).text, /did not allow/);
  assert.deepEqual(readFileSync(join(s.src, "prog")), before);

  // Saved and closed, it comes back; closed without saving, it does not.
  await d({ action: "save", id });
  await d({ action: "close", id });
  assert.equal(await d({ action: "list" }), "no database is open");
  await d({ action: "open", path: "prog" });
  await d({ action: "rename", id, target: "gate", name: "door" });
  await d({ action: "close", id, save: false });
  await d({ action: "open", path: "prog" });
  const functions = await d({ action: "functions", path: "prog" });
  assert.match(functions, /password_ok/);
  assert.doesNotMatch(functions, /door/);
});

test("read gives the headers of a Windows program", async (t) => {
  const s = server(t);
  built(s);
  execFileSync("objcopy", ["-O", "pei-x86-64", "-j", ".text", "-j", ".data", "prog", "win.exe"], {
    cwd: s.src,
  });
  const head = (await s.call("read", { path: "win.exe" })).text;
  assert.match(head, /PE32\+ .* for x86-64[^]*sections:\n[^]*\.text/);
  assert.match(
    (await s.call("read", { path: "win.exe:1-2" })).text,
    /^1\tPE32\+[^\n]*\n2\tsubsystem/,
  );
});

test("IDA and Binary Ninja are driven through their scripting, on a copy", async (t) => {
  // Stand-ins: neither product is here.
  const ida = server(t, [], { settings: { ida: { installDir: "ida" } } });
  built(ida);
  standIn(
    join(ida.src, "ida"),
    "idat64",
    'echo "IDA $2 on $(basename "$PWD" | cut -c1-4)" > out.txt',
  );
  const i = await ida.call("dsm", { action: "decompile", path: "prog", target: "gate" });
  assert.equal(i.bad, false, i.text);
  assert.match(i.text, /IDA -Sview\.py decompile gate out\.txt on \.ida/);

  const binja = server(t, [], {
    settings: { disassembler: { backend: "binja" }, binja: { python: "./fake/python" } },
  });
  built(binja);
  standIn(join(binja.src, "fake"), "python", 'PYTHONPATH=fake exec python3 "$@"');
  writeFileSync(
    join(binja.src, "fake/binaryninja.py"),
    `class F:
    def __init__(self, start, name): self.start, self.name = start, name
class V:
    functions = [F(0x10, "main"), F(0x20, "gate")]
    def get_functions_by_name(self, n): return [f for f in self.functions if f.name == n]
    def get_code_refs(self, a):
        class R: function, address = F(0x10, "main"), 0x14
        return [R]
def load(path): return V()
`,
  );
  const f = await binja.call("dsm", { action: "functions", path: "prog" });
  assert.equal(f.text.trim(), "0x10  main\n0x20  gate");
  const x = await binja.call("dsm", { action: "xrefs", path: "prog", target: "gate" });
  assert.equal(x.text.trim(), "called by main at 0x14");
});
