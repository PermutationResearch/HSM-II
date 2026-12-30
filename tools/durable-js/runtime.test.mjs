import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";

function workspace(t) {
  const cwd = mkdtempSync(join(tmpdir(), "durable-js-"));
  t.after(() => rmSync(cwd, { recursive: true, force: true }));
  const invoke = (input, ...args) => {
    const r = spawnSync(join(import.meta.dirname, "durable-js"), args, {
      cwd,
      input,
      encoding: "utf8",
      timeout: 10000,
    });
    if (r.error) throw r.error;
    assert.equal(r.signal, null);
    return r;
  };
  const run = (...args) => invoke("", ...args);
  const ok = (...args) => {
    const r = run(...args);
    assert.equal(r.status, 0, r.stderr);
    return r;
  };
  return {
    repl: (input) => invoke(input, "repl", "session"),
    mode: (f) => statSync(join(cwd, f)).mode & 0o777,
    run,
    ok,
    put: (f, text) => writeFileSync(join(cwd, f), text),
    read: (f) => readFileSync(join(cwd, f)),
  };
}

test("REPL commits each complete cell and retains the previous heap after an exception", (t) => {
  const { repl, mode } = workspace(t);
  const first = repl("let n: number = 6\nfunction inc() {return ++n}\ninc()\n.exit\ninc()\n");
  assert.equal(first.status, 0, first.stderr);
  assert.equal(first.stdout, "7\n");
  assert.equal(mode("session"), 0o600);
  assert.equal(repl("n = 20; throw new Error('rollback')\n").status, 1);
  const next = repl("inc()");
  assert.equal(next.status, 0, next.stderr);
  assert.equal(next.stdout, "8\n");
});

test("real TypeScript closures resume twice across processes without replay", (t) => {
  const { put, ok } = workspace(t);
  put(
    "flow.ts",
    `
    function work(n: number) {
      print("start", n);
      const first: string = pause();
      print("first", first);
      const second = pause();
      print(first, second, n + 1);
    }
    work(41);
  `,
  );
  const start = ok("run", "flow.ts", "--save", "job");
  assert.equal(start.stdout, "start 41\n");
  assert.match(start.stderr, /suspended/);
  const next = ok("resume", "job", "--value", "東京", "--save", "job");
  assert.equal(next.stdout, "first 東京\n");
  assert.match(next.stderr, /suspended/);
  assert.equal(ok("resume", "job").stdout, "東京 undefined 42\n");
  assert.equal(ok("resume", "job", "--value", "again").stdout, "東京 again 42\n");
});

test("branch budget suspends an unmodified loop and resumes the saved frame", (t) => {
  const { put, ok } = workspace(t);
  put("loop.js", "print('begin'); let sum = 0; for(let i=0;i<1000000;i++) sum += i; print(sum)");
  const start = ok("run", "loop.js", "--branches", "1000", "--save", "frame");
  assert.match(start.stderr, /suspended/);
  assert.equal(start.stdout, "begin\n");
  assert.equal(ok("resume", "frame").stdout, "499999500000\n");
});

test("idle checkpoint preserves globals, closures and completed microtasks", (t) => {
  const { put, ok, run } = workspace(t);
  put("first.js", "let n=1; const next=()=>++n; Promise.resolve().then(()=>next())");
  put("second.ts", "const answer: number = next(); print(answer)");
  ok("run", "first.js", "--save", "heap");
  assert.match(run("resume", "heap").stderr, /idle/);
  assert.equal(ok("run", "second.ts", "--from", "heap").stdout, "3\n");
});

test("independent deltas resume against the original base across processes", (t) => {
  const { put, read, mode, ok, run } = workspace(t);
  put("base.ts", "let n: number = 40; const next = () => ++n");
  put("work.js", "print(next(), pause());");
  put("check.js", "print(next())");
  put("pause.js", "pause()");
  assert.match(run("run", "pause.js", "--make-base", "--save", "base").stderr, /idle heap/);
  ok("run", "base.ts", "--make-base", "--save", "base");
  const original = read("base");
  ok("run", "work.js", "--base", "base", "--save", "waiting");
  assert.equal(mode("waiting"), 0o600);
  assert.ok(read("waiting").length < original.length);
  assert.equal(
    ok("resume", "waiting", "--base", "base", "--value", "ok", "--save", "done").stdout,
    "41 ok\n",
  );
  assert.equal(ok("run", "check.js", "--base", "base", "--from", "done").stdout, "42\n");
  assert.equal(ok("run", "check.js", "--base", "base").stdout, "41\n");
  ok("run", "check.js", "--from", "base", "--make-base", "--save", "other");
  assert.equal(run("resume", "waiting", "--base", "other").status, 1);
  assert.equal(run("resume", "waiting").status, 1);
  assert.equal(run("resume", "waiting", "--base", "base", "--save", "./base").status, 1);
  assert.equal(run("run", "base.ts", "--make-base", "--save", "base").status, 1);
  assert.deepEqual(read("base"), original);
});

test("errors leave the previous checkpoint intact and report invalid state", (t) => {
  const { put, ok, run, read } = workspace(t);
  put("bad.js", "pause(); throw new Error('kept original')");
  ok("run", "bad.js", "--save", "heap");
  const before = read("heap");
  const failed = run("resume", "heap", "--save", "heap");
  assert.equal(failed.status, 1);
  assert.match(failed.stderr, /kept original/);
  assert.deepEqual(read("heap"), before);
  assert.match(run("run", "bad.js", "--from", "heap").stderr, /suspended/);
  assert.match(run("run", "bad.js").stderr, /without --save/);
  assert.match(run("run", "bad.js", "--save", "bad.js").stderr, /different/);
  assert.match(run("run", "bad.js", "--save", "./bad.js").stderr, /different/);
  put("broken", "");
  assert.match(run("resume", "broken").stderr, /empty checkpoint/);
  put("broken", "broken snapshot");
  assert.match(run("resume", "broken").stderr, /restore failed/);
});
