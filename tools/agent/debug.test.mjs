// The debugger tool with real debuggers. Each test needs one of them, and says
// so if it is not installed:
//   apt install gdb lldb delve golang-go python3-debugpy ruby
//   js-debug-adapter: js-debug-dap of github.com/microsoft/vscode-js-debug
import assert from "node:assert/strict";
import { execFileSync, spawn, spawnSync } from "node:child_process";
import { existsSync, mkdirSync, readdirSync, writeFileSync } from "node:fs";
import { createServer } from "node:net";
import { once } from "node:events";
import { join } from "node:path";
import test from "node:test";
import { shop } from "./shop-bench.mjs";

const has = (name) => spawnSync("which", [name]).status === 0;
const needs = (...names) => {
  const off = names.filter((n) => !has(n));
  return off.length ? { skip: `not installed: ${off}` } : {};
};
const PY =
  spawnSync("python3", ["-c", "import debugpy"]).status === 0 ? {} : { skip: "no debugpy" };

function bench(t, more = []) {
  const s = shop(t, more);
  const debug = async (action, args = {}) => {
    const r = await s.call("debug", { action, seconds: 30, ...args });
    return r.bad ? `BAD ${r.text}` : r.text;
  };
  return { ...s, debug };
}

const C = `#include <stdio.h>
#include <unistd.h>
int total = 0;
int add(int n) {
  total += n;
  return total;
}
int main(int argc, char **argv) {
  char word[] = "abcdefgh";
  for (int k = 1; k <= 5; k++)
    add(k);
  printf("%s %d %d\\n", word, total, argc);
  return 3;
}
`;
const LOOP = `#include <unistd.h>
volatile int turns = 0;
int main(void) {
  for (;;) {
    turns++;
    usleep(20000);
  }
}
`;
const compiled = (s, name, text) => {
  s.put(`${name}.c`, text);
  execFileSync("cc", ["-g", "-O0", "-o", name, `${name}.c`], { cwd: s.src });
};

for (const adapter of ["gdb", "lldb-dap"])
  test(
    `${adapter}: a compiled program`,
    needs("cc", adapter === "gdb" ? "gdb" : "lldb"),
    async (t) => {
      const s = bench(t);
      compiled(s, "p", C);
      const at = { adapter, program: "p", args: ["one", "two words"] };
      let r = await s.debug("start", { ...at, stops: [{ path: "p.c", line: 5, when: "n == 3" }] });
      assert.match(r, /stopped[^]*0 add.* p\.c:5 {2}total \+= n;\n1 main/);
      assert.match(await s.debug("vars"), /n = 3/);
      assert.match(await s.debug("value", { text: "total" }), /^3/);
      assert.match(await s.debug("status"), new RegExp(`^p, started here, in ${adapter}: stopped`));
      assert.match(await s.debug("threads"), /^\*/m);
      assert.match(await s.debug("modules"), /libc/);
      assert.match(await s.debug("code", { count: 5 }), /0x[0-9a-f]+ /);
      // Another stop takes the place of the first, by name and by count.
      assert.equal(
        (await s.debug("stops", { stops: [{ function: "add", when: "n == 5" }] })).startsWith(
          "BAD",
        ),
        false,
      );
      assert.match(await s.debug("go"), /stopped[^]*0 add/);
      assert.match(await s.debug("value", { text: "n" }), /^5/);
      assert.match(await s.debug("out"), /stopped[^]*main/);
      const word = await s.debug("value", { text: "&word" });
      const address = (/@(0x[0-9a-f]+)/.exec(word) ?? /(0x[0-9a-f]+)/.exec(word))[1];
      // lldb-dap reads memory from version 20 on, and writes it later still.
      const held = await s.debug("memory", { address, count: 4 });
      const reads = !/^BAD this debugger cannot read memory/.test(held);
      if (adapter === "gdb") assert.ok(reads);
      if (reads) assert.match(held, /61626364 {2}abcd/);
      const put = await s.debug("memory", { address, data: "58 59" });
      const writes = !/^BAD this debugger cannot write memory/.test(put);
      if (adapter === "gdb") assert.ok(writes);
      if (writes) assert.match(put, /wrote 2 bytes/);
      await s.debug("stops");
      r = await s.debug("go");
      assert.match(r, /ended with 3/);
      assert.match(r, writes ? /XYcdefgh 15 3/ : /abcdefgh 15 3/);
      assert.match(await s.debug("vars"), /^BAD nothing is being debugged/);
    },
  );

test("lldb-dap: stops when data changes", needs("cc", "lldb"), async (t) => {
  const s = bench(t);
  compiled(s, "p", C);
  await s.debug("start", { adapter: "lldb-dap", program: "p", stops: [{ function: "main" }] });
  const set = await s.debug("stops", { stops: [{ data: "total" }] });
  assert.doesNotMatch(set, /BAD/);
  assert.match(await s.debug("go"), /stopped[^]*add/);
  assert.match(await s.debug("value", { text: "total" }), /^1/);
  assert.equal(await s.debug("end"), "ended");
});

/** Answers the questions of the tools as the person would. */
function person(t, s, word) {
  const asked = [];
  const desk = join(s.root, "desk");
  const timer = setInterval(() => {
    for (const f of readdirSync(desk).filter((n) => /^ask-.*\.json$/.test(n))) {
      const base = join(desk, f.slice(0, -5));
      if (existsSync(`${base}.answer`)) continue;
      asked.push(f);
      writeFileSync(`${base}.answer`, word);
    }
  }, 30);
  t.after(() => clearInterval(timer));
  return asked;
}

test(
  "attaching asks the person first, and leaves the program running",
  needs("cc", "gdb"),
  async (t) => {
    const alone = bench(t);
    compiled(alone, "loop", LOOP);
    const loop = spawn(join(alone.src, "loop"));
    t.after(() => loop.kill());
    assert.match(await alone.debug("attach", { pid: loop.pid }), /^BAD Not done: .*nobody/);
    const no = bench(t, ["--answering"]);
    person(t, no, "n");
    assert.match(await no.debug("attach", { pid: loop.pid }), /^BAD The person did not allow/);
    const s = bench(t, ["--answering"]);
    const asked = person(t, s, "y");
    const r = await s.debug("attach", { pid: loop.pid, seconds: 3 });
    assert.doesNotMatch(r, /BAD/);
    assert.equal(asked.length, 1);
    if (/still running/.test(r)) await s.debug("pause");
    const before = Number.parseInt(await s.debug("value", { text: "turns" }), 10);
    assert.ok(before > 0);
    assert.match(await s.debug("status"), /which ran before/);
    assert.equal(await s.debug("end"), "ended");
    await new Promise((done) => setTimeout(done, 300));
    assert.equal(loop.exitCode, null);
    assert.match(
      execFileSync("ps", ["-o", "stat=", "-p", String(loop.pid)], { encoding: "utf8" }),
      /^S/,
    );
  },
);

test("debugpy: Python, also one that waits at a port", PY, async (t) => {
  const s = bench(t, ["--answering"]);
  s.put(
    "p.py",
    "def total(all):\n    s = 0\n    for x in all:\n        s += x\n    return s\n\n\nprint(total([1, 2, 3]))\n",
  );
  assert.match(
    await s.debug("start", { program: "p.py", stops: [{ path: "p.py", line: 4, hits: "2" }] }),
    /stopped: breakpoint[^]*0 total p\.py:4 {2}s \+= x/,
  );
  assert.match(await s.debug("vars"), /x = 2/);
  assert.match(await s.debug("next"), /p\.py:3/);
  assert.match(await s.debug("modules"), /__main__/);
  assert.match(await s.debug("request", { text: "threads" }), /MainThread/);
  await s.debug("stops");
  assert.match(await s.debug("go"), /^6[^]*ended with 0/);
  const free = createServer().listen(0, "127.0.0.1");
  await once(free, "listening");
  const { port } = free.address();
  free.close();
  const child = spawn(
    "python3",
    ["-m", "debugpy", "--listen", String(port), "--wait-for-client", "p.py"],
    { cwd: s.src, stdio: "ignore" },
  );
  t.after(() => child.kill());
  await new Promise((done) => setTimeout(done, 2500));
  person(t, s, "y");
  const r = await s.debug("attach", { port, stops: [{ path: join(s.src, "p.py"), line: 5 }] });
  assert.match(r, /stopped[^]*p\.py:5/);
  assert.match(await s.debug("value", { text: "s" }), /^6/);
});

test("dlv: Go, a file, a package and a program", needs("dlv", "go"), async (t) => {
  const s = bench(t);
  s.put("go.mod", "module x\n\ngo 1.21\n");
  s.put(
    "main.go",
    'package main\n\nimport "fmt"\n\nfunc twice(n int) int {\n\treturn n * 2\n}\n\nfunc main() {\n\tfmt.Println(twice(21))\n}\n',
  );
  for (const program of ["main.go", "."]) {
    const r = await s.debug("start", {
      program,
      stops: [{ path: "main.go", line: 6 }],
      seconds: 120,
    });
    assert.match(r, /stopped[^]*twice main\.go:6/, program);
    assert.match(await s.debug("vars"), /n = 21/);
    assert.match(await s.debug("go"), /ended/);
  }
});

test(
  "js-debug-adapter: JavaScript and TypeScript, with a session of its own",
  needs("js-debug-adapter"),
  async (t) => {
    const s = bench(t);
    s.put(
      "p.js",
      "function twice(n) {\n  return n * 2;\n}\nconsole.log(`is ${twice(21)}`);\nprocess.exitCode = 2;\n",
    );
    assert.match(
      await s.debug("start", { program: "p.js", stops: [{ path: "p.js", line: 2 }] }),
      /stopped: breakpoint[^]*0 .*twice p\.js:2 {2}return n \* 2;/,
    );
    assert.match(await s.debug("vars"), /n = 21/);
    assert.match(await s.debug("value", { text: "n + 1" }), /^22/);
    assert.match(await s.debug("status"), /in js-debug-adapter: stopped .*connections/);
    assert.match(await s.debug("sources"), /p\.js/);
    assert.match(await s.debug("go"), /is 42[^]*ended/);
    s.put("q.ts", "const all: number[] = [1, 2];\nfor (const x of all)\n  console.log(x);\n");
    assert.match(
      await s.debug("start", {
        program: "q.ts",
        stops: [{ path: "q.ts", line: 3, when: "x == 2" }],
      }),
      /q\.ts:3/,
    );
    assert.match(await s.debug("value", { text: "x" }), /^2/);
  },
);

test(
  "js-debug-adapter: a Node program that runs and listens",
  needs("js-debug-adapter"),
  async (t) => {
    const s = bench(t, ["--answering"]);
    person(t, s, "y");
    s.put("w.js", "let turns = 0;\nsetInterval(() => {\n  turns += 1;\n}, 50);\n");
    const free = createServer().listen(0, "127.0.0.1");
    await once(free, "listening");
    const { port } = free.address();
    free.close();
    const child = spawn(process.execPath, [`--inspect=127.0.0.1:${port}`, "w.js"], {
      cwd: s.src,
      stdio: "ignore",
    });
    t.after(() => child.kill());
    await new Promise((done) => setTimeout(done, 1000));
    assert.match(
      await s.debug("attach", { port, stops: [{ path: "w.js", line: 3 }] }),
      /stopped[^]*w\.js:3/,
    );
    assert.match(await s.debug("value", { text: "turns" }), /^\d+/);
    await s.debug("end");
    await new Promise((done) => setTimeout(done, 300));
    assert.equal(child.exitCode, null);
  },
);

test("rdbg: Ruby", needs("rdbg"), async (t) => {
  const s = bench(t);
  s.put("p.rb", "def twice(n)\n  n * 2\nend\nputs twice(21)\n");
  let r = await s.debug("start", { program: "p.rb", stops: [{ path: "p.rb", line: 2 }] });
  // Preserve launch errors. Some Ruby versions initially stop at entry.
  assert.doesNotMatch(r, /^BAD /);
  if (!/p\.rb:2/.test(r)) r = await s.debug("go");
  assert.match(r, /p\.rb:2 {2}n \* 2/);
  assert.match(await s.debug("value", { text: "n" }), /^21/);
});

test(
  "a debugger of the project or the settings, and what is not there",
  needs("gdb", "cc"),
  async (t) => {
    const s = bench(t);
    s.put("a.zzz", "");
    compiled(s, "p", C);
    s.put(
      "dap.json",
      JSON.stringify({
        adapters: { mine: { command: "gdb", args: ["-q", "-i", "dap"], fileTypes: [".zzz"] } },
      }),
    );
    assert.match(
      await s.debug("start", { adapter: "mine", program: "p", stops: [{ function: "main" }] }),
      /0 main/,
    );
    assert.match(await s.debug("status"), /in mine/);
    assert.match(
      await s.debug("start", { adapter: "netcoredbg", program: "p" }),
      /^BAD .*(no debugger for this is installed: netcoredbg)/,
    );
    assert.match(
      await s.debug("start", { adapter: "x; id", program: "p" }),
      /^BAD there is no debugger/,
    );
    assert.match(await s.debug("attach", {}), /^BAD say which/);
  },
);

test("a debugger nobody uses is ended with its program, one it came to is not", PY, async (t) => {
  const s = bench(t);
  mkdirSync(join(s.root, "config"), { recursive: true });
  writeFileSync(join(s.root, "config", "config.json"), '{"debug":{"idleTimeout":1}}');
  s.put("forever.py", "import time\nn = 0\nwhile True:\n    n += 1\n    time.sleep(0.05)\n");
  const running = () => spawnSync("pgrep", ["-f", "forever[.]py"]).status === 0;
  await s.debug("start", { program: "forever.py" });
  assert.match(await s.debug("go", { seconds: 1 }), /running/);
  assert.ok(running());
  await new Promise((r) => setTimeout(r, 1500));
  assert.match(await s.debug("status"), /was not used/);
  for (let k = 0; k < 100 && running(); k += 1) await new Promise((r) => setTimeout(r, 50));
  assert.ok(!running());
});

test("debugpy: omp's names for actions and arguments", PY, async (t) => {
  const s = bench(t);
  s.put("add.py", "def add(a, b):\n    c = a + b\n    return c\n\nprint(add(2, 3))\n");
  assert.match(await s.debug("launch", { program: "add.py" }), /add\.py/);
  assert.match(await s.debug("set_breakpoint", { file: "add.py", line: 3 }), /set/);
  assert.match(await s.debug("continue", { timeout: 20 }), /add\.py:3/);
  assert.match(await s.debug("stack_trace", { levels: 5 }), /add/);
  assert.match(await s.debug("variables"), /c.*5/);
  assert.match(await s.debug("evaluate", { expression: "c * 10", context: "repl" }), /50/);
  assert.match(await s.debug("remove_breakpoint", { file: "add.py", line: 3 }), /set/);
  assert.match(await s.debug("sessions"), /0 stops/);
  await s.debug("terminate");
});
