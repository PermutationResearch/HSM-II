// Binary analysis: a small C program, looked into with binutils, stand-ins for
// rizin and Ghidra that record what they are asked, and radare2 where it is.
//   blood build -o agent && node --test dsm.test.mjs
import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { chmodSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { server } from "./hands-bench.mjs";

const PROGRAM = `#include <stdio.h>
#include <string.h>
const char *words[] = {"one word", "two words", "three words", "four words", "five words", "six words", "seven words", "eight words"};
__attribute__((noinline)) int secret_check(const char *s) { return strcmp(s, "open sesame") == 0; }
__attribute__((noinline)) int gate(const char *s) { return secret_check(s) + 1; }
int main(int argc, char **argv) { printf("%d\\n", gate(argc > 1 ? argv[1] : "")); return 0; }
`;

/** A Mac puts `_` before the names of C and calls with `bl`; read here as Linux has it. */
const plain = (text) =>
  process.platform === "darwin"
    ? text.replace(/(?<!\w)_(?=[a-z])/gu, "").replaceAll("\tbl\t", "\tcall\t")
    : text;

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
    return plain(r.text);
  };
  assert.match(await d({ action: "headers" }), /file format elf|Mach header/);
  const functions = await d({ action: "functions" });
  assert.match(functions, /0x[0-9a-f]+ {2}secret_check/);
  assert.match(await d({ action: "overview" }), /(?:\.|__)text[^]*gate/);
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

  const read = async (path) => plain((await s.call("read", { path })).text);
  assert.match(await read("prog"), /(?:file format elf|Mach header)[^]*Views: prog:overview/);
  assert.match(await read("prog:strings"), /open sesame/);
  assert.match(await read("prog:gate:asm"), /<gate>:/);
  assert.match(await read("prog:gate"), /<gate>:/);
  assert.match(await read("prog:xrefs:gate"), /called by main/);

  const bad = async (args) => {
    const r = await s.call("dsm", { path: "prog", ...args });
    assert.equal(r.bad, true, r.text);
    return plain(r.text);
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

/** rizin or radare2 as `-q0` has them: each answer ends in a zero byte. Each one is
 *  everything it was told so far, so a test sees that it stayed. */
function piped(dir, name) {
  standIn(
    dir,
    name,
    `exec python3 -I -c '
import sys
words, told = " ".join("[%s]" % w for w in sys.argv[1:]), []
def say(t): sys.stdout.write(t + "\\0"); sys.stdout.flush()
say("")
for line in sys.stdin:
    line = line.rstrip()
    if line.startswith("?v "): say("0x1000" if line in ("?v gate", "?v sym.gate") else "0x0"); continue
    told.append(line)
    if line == "aflj": say("[{\\"name\\": \\"sym.gate\\", \\"addr\\": 4096}]")
    else: say("'"${name}"': %s\\n%s\\n" % (words, " | ".join(told)))
' "$@"`,
  );
}

test("rizin and Ghidra are asked when they are there, with plain words only", async (t) => {
  // Stand-ins in the project, which confined commands can read.
  const PATH = `${process.env.PATH}`;
  const here = server(t, [], { env: { PATH: `./bin:${PATH}` } });
  built(here);
  piped(join(here.src, "bin"), "rizin");
  const r = await here.call("dsm", { action: "disasm", path: "prog", target: "gate" });
  assert.equal(r.bad, false, r.text);
  assert.match(r.text, /^rizin: \[-q0\] \[-N\] .*\[[^\]]*\/prog\]\naaa \| pdf @ gate$/m);
  // The same one answers the next view, and has not analysed again.
  const x = await here.call("dsm", { action: "xrefs", path: "prog", target: "gate" });
  assert.match(x.text, /aaa \| pdf @ gate \| axt @ gate$[^]*axt @ gate \| axff @ gate$/m);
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
    return plain(r.text);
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
  // A repeatable comment is said wherever the address is referred to.
  const checks = plain(await d({ action: "functions", path: "prog" })).match(
    /(0x[0-9a-f]+) {2}password_ok/,
  )[1];
  await d({ action: "comment", id, target: checks, text: "checks it" });
  const refers = () => d({ action: "disasm", path: "prog", target: "gate" });
  assert.doesNotMatch(await refers(), /checks it/);
  await d({ action: "comment", id, target: checks, text: "checks it", repeatable: true });
  assert.match(await refers(), /call.*<password_ok>.*; checks it/);
  await d({ action: "make_function", id, target: `0x${at}` });
  assert.match(await d({ action: "functions", path: "prog" }), new RegExp(`0x${at} {2}sub_${at}`));
  assert.match(await d({ action: "disasm", path: "prog", target: `sub_${at}` }), /call/);
  assert.equal(
    (await d({ action: "disasm", path: "prog", target: "gate", lines: "1-2" })).split("\n").length,
    2,
  );
  const read = async (path) => plain((await s.call("read", { path })).text);
  // One range comes with a line before it and three after, as omp gives it.
  assert.match(
    await read("prog:strings:2-4"),
    /^1\t[^]*\n2\t[^]*\n7\t[^\n]*\n\[\d+ more lines, from 8\]/,
  );
  assert.equal((await read("prog:strings:raw:2-4")).trim().split("\n").length, 3);
  assert.match(await read("prog:gate:asm"), /password_ok/);
  assert.match(await d({ action: "get", id }), /"renames":\[\{/);

  // A script asks, as a shell command would, and cannot write the program.
  writeFileSync(join(s.root, "desk/leaves.json"), '{"ask":["python3*"]}');
  const asked = s.answer("y");
  const out = await d({
    action: "exec",
    id,
    code: "rename('main', 'entry')\nprint(callers('password_ok'))\nprint(len(read_bytes('gate', 8)))\nlen(strings('sesame'))\ncomment('gate', 'by script', repeatable=True)\nlen(strings('sesame'))",
  });
  assert.match(await asked, /python3/);
  assert.deepEqual(JSON.parse(out), { output: "['gate']\n8\n", value: "1" });
  assert.match(await d({ action: "functions", path: "prog" }), /entry/);
  assert.match(await d({ action: "get", id }), /"to":"by script","repeatable":true/);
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

const noObjcopy = spawnSync("objcopy", ["--version"]).error && "objcopy is not installed";

test("read gives the headers of a Windows program", { skip: noObjcopy }, async (t) => {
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

test("exec keeps its variables between calls until the database is closed", async (t) => {
  const s = server(t, ["--answering"], { settings: { disassembler: { backend: "binutils" } } });
  built(s);
  const d = async (args) => {
    const r = await s.call("dsm", args);
    assert.equal(r.bad, false, `${JSON.stringify(args)}: ${r.text}`);
    return plain(r.text);
  };
  const id = (await d({ action: "open", path: "prog" })).match(/database (\S+)/)[1];
  const run = async (code, more = {}) => {
    const call = s.call("dsm", { action: "exec", id, code, ...more });
    await s.answer("y");
    return call;
  };
  writeFileSync(join(s.root, "desk/leaves.json"), '{"ask":["python3*"]}');
  assert.equal((await run("seen = callers('secret_check')\nimport os\nos.getpid()")).bad, false);
  const first = (await run("os.getpid()")).text;
  assert.deepEqual(JSON.parse((await run("print('at'); seen")).text), {
    output: "at\n",
    value: "['gate']",
  });
  assert.equal((await run("os.getpid()")).text, first);
  const late = await run("kept = 1\nimport time\ntime.sleep(30)", { timeout: 1 });
  assert.match(late.text, /ran out of time/);
  assert.equal(JSON.parse((await run("kept")).text).value, "1");
  assert.match((await run("1 / 0")).text, /ZeroDivisionError/);
  await d({ action: "close", id });
  await d({ action: "open", path: "prog" });
  await new Promise((r) => setTimeout(r, 500));
  assert.match((await run("seen")).text, /NameError/);
});

/** A universal program: a Mac fat header, then the parts as they are. */
function universal(to, parts) {
  const head = Buffer.alloc(4096);
  head.writeUInt32BE(0xcafebabe, 0);
  head.writeUInt32BE(parts.length, 4);
  let at = head.length;
  const bodies = parts.map(([cpu, file], k) => {
    const body = readFileSync(file);
    const padded = Buffer.alloc(Math.ceil(body.length / 4096) * 4096);
    body.copy(padded);
    [cpu, 0, at, body.length, 12].forEach((n, i) => head.writeUInt32BE(n, 8 + 20 * k + 4 * i));
    at += padded.length;
    return padded;
  });
  writeFileSync(to, Buffer.concat([head, ...bodies]));
}

test("each part of a universal program is looked at and has its own database", async (t) => {
  // On Linux the parts are Linux programs: the header and the cutting are what
  // is tried. A Mac builds real ones for both processors.
  const part = (arch) => (process.platform === "darwin" ? ["-arch", arch] : []);
  const s = server(t, [], { settings: { disassembler: { backend: "binutils" } } });
  writeFileSync(join(s.src, "p.c"), PROGRAM);
  execFileSync("cc", [...part("x86_64"), "-O1", "-o", "prog", "p.c"], { cwd: s.src });
  writeFileSync(
    join(s.src, "q.c"),
    "int only_arm(void) { return 7; }\nint main(void) { return only_arm(); }\n",
  );
  execFileSync("cc", [...part("arm64"), "-O0", "-o", "other", "q.c"], { cwd: s.src });
  universal(join(s.src, "fat"), [
    [0x01000007, join(s.src, "prog")],
    [0x0100000c, join(s.src, "other")],
  ]);
  const d = async (args) => {
    const r = await s.call("dsm", args);
    assert.equal(r.bad, false, `${JSON.stringify(args)}: ${r.text}`);
    return plain(r.text);
  };
  assert.match(await d({ action: "functions", path: "fat:@x86_64" }), /secret_check/);
  assert.match(await d({ action: "functions", path: "fat", arch: "arm64" }), /only_arm/);
  assert.match(
    (await s.call("dsm", { action: "functions", path: "fat:@ppc" })).text,
    /no ppc slice; available: x86_64, arm64/,
  );
  const x86 = (await d({ action: "open", path: "fat:@x86_64" })).match(/database (\S+)/)[1];
  const arm = (await d({ action: "open", path: "fat:@arm64" })).match(/database (\S+)/)[1];
  assert.match(x86, /\.x86_64$/);
  assert.match(arm, /\.arm64$/);
  await d({ action: "rename", id: arm, target: "only_arm", name: "seven" });
  assert.match(await d({ action: "functions", path: "fat:@arm64" }), /seven/);
  assert.doesNotMatch(await d({ action: "functions", path: "fat:@x86_64" }), /seven/);
});

test("rizin and Binary Ninja are told our names and comments", async (t) => {
  const s = server(t, [], { env: { PATH: `./bin:${process.env.PATH}` } });
  built(s);
  piped(join(s.src, "bin"), "rizin");
  const d = async (args) => (await s.call("dsm", { path: "prog", ...args })).text;
  await d({ action: "open" });
  await d({ action: "rename", target: "gate", name: "door" });
  await d({ action: "comment", target: "0x1004", text: "a; !id" });
  await d({ action: "set_type", target: "gate", decl: "int gate(const char *given)" });
  const asm = await d({ action: "disasm", target: "door" });
  const b64 = Buffer.from("a; !id").toString("base64");
  // Each is told once, as it is noted. A declaration names the function too, so
  // the new name is told again after it. (`gate` reads as `door` here: the
  // answer is renamed like any other view.)
  assert.ok(asm.includes(`afn door @ 0x1000 | aflj | CCu base64:${b64} @ 0x1004`), asm);
  assert.ok(
    asm.includes("afs int door(const char *given) @ 0x1000 | afn door @ 0x1000 | pdf @ 0x1000"),
    asm,
  );
  assert.doesNotMatch(asm, /!id/);
  // A declaration that could be read as a command is kept, and not passed on.
  await d({ action: "set_type", target: "gate", decl: "int door(void); !id" });
  assert.doesNotMatch(await d({ action: "disasm", target: "door" }), /afs int door/);
  // What is taken back cannot be untold, so it starts again.
  await d({ action: "comment", target: "0x1004", text: "" });
  assert.doesNotMatch(await d({ action: "disasm", target: "door" }), /CCu/);

  const binja = server(t, ["--answering"], {
    settings: { disassembler: { backend: "binja" }, binja: { python: "./fake/python" } },
  });
  built(binja);
  standIn(join(binja.src, "fake"), "python", 'PYTHONPATH=fake exec python3 "$@"');
  writeFileSync(
    join(binja.src, "fake/binaryninja.py"),
    `class F:
    def __init__(self, start, name): self.start, self.name = start, name
class V:
    functions = [F(0x20, "gate")]
    said = {}
    def get_functions_containing(self, a): return [f for f in self.functions if f.start == a]
    def get_functions_by_name(self, n): return [f for f in self.functions if f.name == n]
    def set_comment_at(self, a, t): self.said[a] = t
    @property
    def instructions(self): return []
def load(path):
    v = V()
    F.hlil = property(lambda f: type("H", (), {"instructions": ["return secret_check(x)"]}))
    F.instructions = property(lambda f: [(["ret ; " + v.said.get(f.start, "")], f.start)])
    return v
`,
  );
  const b = async (args) => (await binja.call("dsm", { path: "prog", ...args })).text;
  await b({ action: "open" });
  await b({ action: "rename", target: "gate", name: "door" });
  await b({ action: "comment", target: "0x20", text: "the way in" });
  assert.equal((await b({ action: "disasm", target: "door" })).trim(), "20: ret ; the way in");
  assert.match(await b({ action: "functions" }), /0x20 {2}door/);
  writeFileSync(join(binja.root, "desk/leaves.json"), '{"ask":["python3*"]}');
  const decompiled = binja.call("dsm", {
    action: "exec",
    path: "prog",
    code: "pseudocode('gate')",
  });
  await binja.answer("y");
  assert.match((await decompiled).text, /return secret_check\(x\)/);
});

test("by setting, omp's tiers ask less and a saved database is written into", async (t) => {
  const s = server(t, ["--answering"], {
    settings: {
      tools: { approvalMode: "write" },
      disassembler: { backend: "binja", approval: "omp", writeDatabase: true },
      binja: { python: "./fake/python" },
    },
  });
  built(s);
  writeFileSync(join(s.src, "prog.bndb"), "a database");
  standIn(join(s.src, "fake"), "python", 'PYTHONPATH=fake exec python3 "$@"');
  writeFileSync(
    join(s.src, "fake/binaryninja.py"),
    `class F:
    def __init__(self, start, name): self.start, self.name = start, name
class V:
    def __init__(self, path): self.path, self.functions = path, [F(0x20, "gate")]
    def get_functions_containing(self, a): return [f for f in self.functions if f.start == a]
    def get_functions_by_name(self, n): return [f for f in self.functions if f.name == n]
    def save_auto_snapshot(self): open(self.path, "a").write("\\n" + " ".join(f.name for f in self.functions))
def load(path): return V(path)
`,
  );
  const d = async (args) => {
    const r = await s.call("dsm", { path: "prog.bndb", ...args });
    assert.equal(r.bad, false, `${JSON.stringify(args)}: ${r.text}`);
    return r.text;
  };
  // Nobody answers here, so what is done was not asked about.
  await d({ action: "open" });
  await d({ action: "rename", target: "gate", name: "door" });
  assert.match(await d({ action: "functions" }), /door/);
  assert.equal(readFileSync(join(s.src, "prog.bndb"), "utf8"), "a database");
  assert.match(await d({ action: "save" }), /wrote into/);
  assert.equal(readFileSync(join(s.src, "prog.bndb"), "utf8"), "a database\ndoor");
  const run = s.call("dsm", { path: "prog.bndb", action: "exec", code: "1" });
  assert.match(await s.answer("n"), /dsm/);
  assert.equal((await run).bad, true);
});

const R2 = (() => {
  try {
    return execFileSync("r2", ["-v"]).toString().split("\n")[0];
  } catch {
    return "";
  }
})();

test("radare2 itself: views, notes, and one session that stays", { skip: !R2 }, async (t) => {
  const s = server(t, ["--answering"], { settings: { disassembler: { backend: "radare2" } } });
  built(s);
  const before = readFileSync(join(s.src, "prog"));
  const d = async (args) => {
    const r = await s.call("dsm", { path: "prog", ...args });
    assert.equal(r.bad, false, `${JSON.stringify(args)}: ${r.text}`);
    return plain(r.text);
  };
  assert.match(await d({ action: "headers" }), /elf[^]*\.text/i);
  const functions = await d({ action: "functions" });
  assert.match(functions, /0x[0-9a-f]+ {2}secret_check/);
  assert.match(await d({ action: "symbols" }), /gate/);
  assert.match(await d({ action: "imports" }), /strcmp/);
  assert.match(await d({ action: "exports" }), /secret_check/);
  assert.match(await d({ action: "strings", filter: "sesame" }), /open sesame/);
  assert.match(await d({ action: "disasm", target: "gate" }), /call.*secret_check/);
  assert.match(await d({ action: "decompile", target: "gate" }), /secret_check/);
  assert.match(await d({ action: "xrefs", target: "secret_check" }), /gate/);
  assert.match(await d({ action: "hexdump", target: "gate", size: 16 }), /0x[0-9a-f]+ /);
  const none = await s.call("dsm", { action: "disasm", path: "prog", target: "nothing_here" });
  assert.equal(none.bad, true, none.text);
  assert.match(none.text, /no function/);

  const id = (await d({ action: "open" })).match(/database (\S+)/)[1];
  await d({ action: "rename", target: "secret_check", name: "password_ok" });
  const at = (await d({ action: "functions" })).match(/(0x[0-9a-f]+) {2}gate/)[1];
  await d({ action: "comment", target: at, text: "the way in; !id" });
  await d({ action: "set_type", target: "gate", decl: "int gate(const char *given)" });
  const gate = await d({ action: "disasm", target: "gate" });
  assert.match(gate, /password_ok/);
  assert.match(gate, /the way in; !id/);
  assert.doesNotMatch(gate, /uid=/);
  assert.match(gate, /const char \*given/);
  // A declaration under the old name does not take the new one back.
  await d({ action: "rename", target: "gate", name: "door" });
  assert.match(await d({ action: "functions" }), /0x[0-9a-f]+ {2}door/);
  await d({ action: "rename", target: "door", name: "gate" });
  assert.match(await d({ action: "disasm", target: "password_ok" }), /strcmp/);
  assert.match(await d({ action: "xrefs", target: "password_ok" }), /gate/);

  writeFileSync(join(s.root, "desk/leaves.json"), '{"ask":["python3*"]}');
  const run = async (code) => {
    const call = s.call("dsm", { action: "exec", id, code });
    await s.answer("y");
    const r = await call;
    assert.equal(r.bad, false, r.text);
    return plain(r.text);
  };
  assert.match(await run("len(r2.cmdj('aflj')) > 2"), /True/);
  // A flag set by a script is still there: the views and scripts share it.
  await run("r2.cmd('f kept_here @ 0x40')");
  assert.match(await run("r2.cmd('?v kept_here')"), /0x40/);
  await d({ action: "disasm", target: "gate" });
  assert.match(await run("r2.cmd('?v kept_here')"), /0x40/);
  assert.deepEqual(readFileSync(join(s.src, "prog")), before);
  await d({ action: "close", id, save: false });
});

// GHIDRA_TEST is an installed Ghidra, PYGHIDRA_PYTHON a Python with pyghidra.
const { GHIDRA_TEST, PYGHIDRA_PYTHON } = process.env;

test(
  "Ghidra itself: decompiling, and its own objects in exec",
  { skip: !GHIDRA_TEST },
  async (t) => {
    const s = server(t, ["--answering"], {
      settings: {
        disassembler: { backend: "binutils" },
        ghidra: { installDir: GHIDRA_TEST, python: PYGHIDRA_PYTHON },
      },
    });
    built(s);
    const before = readFileSync(join(s.src, "prog"));
    const d = async (args) => {
      const r = await s.call("dsm", { path: "prog", ...args });
      assert.equal(r.bad, false, `${JSON.stringify(args)}: ${r.text}`);
      return r.text;
    };
    const id = (await d({ action: "open" })).match(/database (\S+)/)[1];
    writeFileSync(join(s.root, "desk/leaves.json"), '{"ask":["python3*"]}');
    const run = async (code) => {
      const call = s.call("dsm", { action: "exec", id, code, timeout: 240 });
      await s.answer("y");
      const r = await call;
      assert.equal(r.bad, false, r.text);
      return r.text;
    };
    const names = await run(
      "found = {f.getName(): f for f in currentProgram.getFunctionManager().getFunctions(True)}\nsorted(found)",
    );
    assert.match(names, /'gate'[^]*'secret_check'/);
    // The same program stays open: what was found is still good.
    assert.match(await run("str(ghidra.getFunctionAt(found['gate'].getEntryPoint()))"), /'gate'/);
    const c = await run(`from ghidra.app.decompiler import DecompInterface
ask = DecompInterface(); ask.openProgram(currentProgram)
print(ask.decompileFunction(found['gate'], 60, monitor).getDecompiledFunction().getC())`);
    assert.match(c, /secret_check\(/);
    assert.match(
      await run("[str(f.getName()) for f in project.getProjectData().getRootFolder().getFiles()]"),
      /'prog'/,
    );
    // Decompiling runs Ghidra's headless program, once for each view.
    assert.match(await d({ action: "decompile", target: "gate" }), /secret_check\(/);
    assert.deepEqual(readFileSync(join(s.src, "prog")), before);
    await d({ action: "close", id, save: false });
  },
);

// About 500 MB from GitHub, so only when asked for: GHIDRA_FETCH=1. A JDK is
// fetched from Adoptium as well unless JAVA_HOME names one.
test(
  "Ghidra fetched from its real release decompiles and answers exec",
  { skip: !process.env.GHIDRA_FETCH, timeout: 500_000 },
  async (t) => {
    const s = server(t, ["--network", "all", "--answering"], {
      settings: { ghidra: { download: true }, disassembler: { backend: "binutils" } },
    });
    built(s);
    const d = async (args, ...answers) => {
      const call = s.call("dsm", { path: "prog", ...args });
      for (const said of answers) await s.answer(said);
      const r = await call;
      assert.equal(r.bad, false, `${JSON.stringify(args)}: ${r.text}`);
      return r.text;
    };
    assert.match(await d({ action: "decompile", target: "gate" }, "y"), /secret_check\(/);
    const id = (await d({ action: "open" })).match(/database (\S+)/)[1];
    writeFileSync(join(s.root, "desk/leaves.json"), '{"ask":["python3*"]}');
    const code =
      "sorted(f.getName() for f in currentProgram.getFunctionManager().getFunctions(True))";
    assert.match(
      await d({ action: "exec", id, code, timeout: 240 }, "y"),
      /'gate'[^]*'secret_check'/,
    );
    const c = await d({ action: "exec", id, code: "pseudocode('gate')", timeout: 240 }, "y");
    assert.match(JSON.parse(c).output + JSON.parse(c).value, /secret_check\(/);
  },
);

/** `exec` on a program of the project, with the person saying yes. */
function scripts(t, disassembler, more = {}) {
  const s = server(t, ["--answering"], {
    settings: { disassembler: { backend: "binutils", ...disassembler }, ...more },
  });
  built(s);
  writeFileSync(join(s.root, "desk/leaves.json"), '{"ask":["python3*"]}');
  const open = async (path) => {
    const r = await s.call("dsm", { action: "open", path });
    assert.equal(r.bad, false, r.text);
  };
  const run = async (path, code) => {
    const call = s.call("dsm", { action: "exec", path, code });
    await s.answer("y");
    return (await call).text;
  };
  return { s, run, open };
}

test("maxOpen keeps only that many workers, and idleCloseSec ends an idle one", async (t) => {
  const one = scripts(t, { maxOpen: 1 });
  writeFileSync(
    join(one.s.src, "other"),
    Buffer.concat([readFileSync(join(one.s.src, "prog")), Buffer.from("x")]),
  );
  await one.open("prog");
  await one.open("other");
  await one.run("prog", "kept = 1");
  assert.equal(JSON.parse(await one.run("prog", "kept")).value, "1");
  await one.run("other", "kept = 2");
  assert.match(await one.run("prog", "kept"), /NameError/);

  const idle = scripts(t, { idleCloseSec: 1 });
  await idle.open("prog");
  await idle.run("prog", "kept = 1");
  await new Promise((r) => setTimeout(r, 4000));
  assert.match(await idle.run("prog", "kept"), /NameError/);
});

test("ghidra.python and binja.python run the scripts", async (t) => {
  for (const [backend, more] of [
    ["binutils", { ghidra: { installDir: "gh", python: "./fake/python" } }],
    ["binja", { binja: { python: "./fake/python", installDir: "bn" } }],
  ]) {
    const { s, run, open } = scripts(t, { backend }, more);
    standIn(join(s.src, "fake"), "python", 'MARK=theirs exec python3 "$@"');
    if (backend === "binja") {
      mkdirSync(join(s.src, "bn/python/binaryninja"), { recursive: true });
      writeFileSync(
        join(s.src, "bn/python/binaryninja/__init__.py"),
        "class V:\n    functions = []\ndef load(path): return V()\n",
      );
    }
    await open("prog");
    assert.match(await run("prog", "import os\nos.environ.get('MARK')"), /theirs/, backend);
  }
});

test("Binary Ninja is found by binja.installDir, and ida.python loads IDA as a library", async (t) => {
  const binja = server(t, [], {
    settings: { disassembler: { backend: "binja" }, binja: { installDir: "bn" } },
  });
  built(binja);
  mkdirSync(join(binja.src, "bn/python/binaryninja"), { recursive: true });
  writeFileSync(
    join(binja.src, "bn/python/binaryninja/__init__.py"),
    `class F:
    start, name = 0x30, "installed"
class V:
    functions = [F()]
def load(path): return V()
`,
  );
  const f = await binja.call("dsm", { action: "functions", path: "prog" });
  assert.equal(f.text.trim(), "0x30  installed", f.text);
  const none = server(t, [], {
    settings: { disassembler: { backend: "binja" }, binja: { installDir: "nowhere" } },
  });
  built(none);
  const n = await none.call("dsm", { action: "functions", path: "prog" });
  assert.match(n.text, /no Binary Ninja module under nowhere/);

  const ida = server(t, [], {
    settings: { ida: { python: "./fake/python" }, disassembler: { backend: "ida" } },
  });
  built(ida);
  standIn(
    join(ida.src, "fake"),
    "python",
    '[ "$1" = -I ] && shift; PYTHONPATH="$(cd "$(dirname "$0")" && pwd)/lib" exec python3 "$@"',
  );
  const lib = join(ida.src, "fake/lib");
  mkdirSync(lib);
  writeFileSync(
    join(lib, "idapro.py"),
    "def open_database(path, auto): pass\ndef close_database(save): pass\n",
  );
  writeFileSync(join(lib, "idaapi.py"), "BADADDR = -1\ndef auto_wait(): pass\n");
  writeFileSync(join(lib, "idautils.py"), "def Functions(): return [0x40]\n");
  writeFileSync(join(lib, "idc.py"), "def get_func_name(f): return 'from_library'\n");
  writeFileSync(join(lib, "ida_hexrays.py"), "");
  writeFileSync(join(lib, "ida_funcs.py"), "");
  const i = await ida.call("dsm", { action: "functions", path: "prog" });
  assert.equal(i.text.trim(), "0x40  from_library", i.text);

  // In `exec` its objects are there, opened on a copy, and a handle reaches the
  // database until it is closed.
  writeFileSync(
    join(lib, "ida_domain.py"),
    "class Database:\n    @staticmethod\n    def open(): return 'the database'\n",
  );
  const id = (await ida.call("dsm", { action: "open", path: "prog" })).text.match(
    /database (\S+)/,
  )[1];
  const code = "(list(idautils.Functions()), idc.get_func_name(64), db)";
  const e = await ida.call("dsm", { action: "exec", id, code });
  assert.match(e.text, /\[64\], 'from_library', 'the database'/, e.text);
  const handle = (await ida.call("dsm", { action: "handle", id })).text.trim();
  assert.match(handle, /^dsm:/);
  assert.match((await ida.call("dsm", { action: "get", id: handle })).text, new RegExp(id));
  await ida.call("dsm", { action: "close", id });
  assert.match((await ida.call("dsm", { action: "get", id: handle })).text, /expired/);
});

test("a saved database opens under its own program, and left edits save themselves", async (t) => {
  // A stand-in: IDA is not here.
  const s = server(t, [], { settings: { ida: { installDir: "ida" } } });
  writeFileSync(join(s.src, "prog.i64"), "IDA2");
  standIn(
    join(s.src, "ida"),
    "idat64",
    'echo "IDA on $(for a in "$@"; do last=$a; done; echo $last): 0x10  gate" > out.txt',
  );
  const d = async (args) => {
    const r = await s.call("dsm", { path: "prog.i64", ...args });
    assert.equal(r.bad, false, r.text);
    return r.text;
  };
  assert.match(await d({ action: "decompile", target: "gate" }), /IDA on program\.i64/);
  const id = (await d({ action: "open" })).match(/edits take id (\S+)/)[1];
  await d({ action: "rename", id, target: "gate", name: "door" });
  await new Promise((r) => setTimeout(r, 10_500));
  await d({ action: "close", id, save: false });
  await d({ action: "open" });
  assert.match(await d({ action: "get", id }), /door/);
});

test("Ghidra and Java are fetched after a yes, and only as their checksums say", async (t) => {
  const { createServer } = await import("node:http");
  const { createHash } = await import("node:crypto");
  const work = mkdtempSync(join(tmpdir(), "fetch-"));
  t.after(() => rmSync(work, { recursive: true, force: true }));
  standIn(
    join(work, "ghidra_9/support"),
    "analyzeHeadless",
    'for a in "$@"; do [ "${a%/out.c}" != "$a" ] && echo "int gate(void) { /* fetched, JAVA_HOME=${JAVA_HOME##*/} */ }" > "$a"; done',
  );
  standIn(join(work, "jdk-9/bin"), "java", "true");
  execFileSync("tar", ["-czf", "g.tar.gz", "ghidra_9"], { cwd: work });
  execFileSync("tar", ["-czf", "j.tar.gz", "jdk-9"], { cwd: work });
  const sum = (f) =>
    createHash("sha256")
      .update(readFileSync(join(work, f)))
      .digest("hex");
  let wrong = true;
  const web = createServer((req, res) => {
    const at = `http://127.0.0.1:${web.address().port}`;
    if (req.url.startsWith("/jdk"))
      return res.end(
        JSON.stringify([
          { binary: { package: { link: `${at}/j.tar.gz`, checksum: sum("j.tar.gz") } } },
        ]),
      );
    if (req.url === "/ghidra")
      return res.end(
        JSON.stringify({
          assets: [
            {
              name: "g.zip",
              browser_download_url: `${at}/g.tar.gz`,
              digest: `sha256:${wrong ? "0".repeat(64) : sum("g.tar.gz")}`,
            },
          ],
        }),
      );
    res.end(readFileSync(join(work, req.url.slice(1))));
  });
  await new Promise((r) => web.listen(0, "127.0.0.1", r));
  t.after(() => web.close());
  const at = `http://127.0.0.1:${web.address().port}`;
  const s = server(t, ["--network", "all", "--answering"], {
    settings: { ghidra: { download: true }, disassembler: { backend: "binutils" } },
    env: {
      AGENT_JDK_RELEASES: `${at}/jdk`,
      AGENT_GHIDRA_RELEASES: `${at}/ghidra`,
      JAVA_HOME: undefined,
    },
  });
  built(s);
  const ask = () => {
    const call = s.call("dsm", { action: "decompile", path: "prog", target: "gate" });
    return s.answer("y").then((question) => (assert.match(question, /download of Ghidra/), call));
  };
  const bad = await ask();
  assert.ok(bad.bad && /checksum differs/.test(bad.text), bad.text);
  wrong = false;
  const good = await s.call("dsm", { action: "decompile", path: "prog", target: "gate" });
  assert.match(good.text, /fetched, JAVA_HOME=jdk-9/, good.text);
  // Where the Java kit cannot be had, the answer says what to do instead.
  const none = server(t, ["--network", "all", "--answering"], {
    settings: { ghidra: { download: true }, disassembler: { backend: "binutils" } },
    env: { AGENT_JDK_RELEASES: "http://127.0.0.1:1/jdk", JAVA_HOME: undefined },
  });
  built(none);
  const call = none.call("dsm", { action: "decompile", path: "prog", target: "gate" });
  await none.answer("y");
  assert.match((await call).text, /Install JDK 25 yourself and set JAVA_HOME/);
});

// The bench itself, which the tests of this file and others stand on.
test("a question no test answers fails the call instead of hanging", async (t) => {
  const s = server(t, ["--answering"], { settings: { disassembler: { backend: "binutils" } } });
  built(s);
  const opened = await s.call("dsm", { action: "open", path: "prog" });
  const id = opened.text.match(/database (\S+)/)[1];
  writeFileSync(join(s.root, "desk/leaves.json"), '{"ask":["python3*"]}');
  const began = Date.now();
  await assert.rejects(
    s.call("dsm", { action: "exec", id, code: "1" }),
    /asked something no test answers: .*python3/s,
  );
  assert.ok(Date.now() - began < 10_000);
});
