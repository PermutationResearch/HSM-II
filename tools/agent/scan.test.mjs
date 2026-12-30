// The security scan, with stand-in models that play the reviewer and the checker.
//   blood build -o agent && node --test scan.test.mjs
import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import {
  chmodSync,
  existsSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { once } from "node:events";
import { createServer } from "node:http";
import { join } from "node:path";
import test from "node:test";
import { server } from "./hands-bench.mjs";
import { BIN, lab } from "./chat-bench.mjs";

const APP = `import os, sys\n\ndef run(name):\n    os.system("ping " + name)\n\nrun(sys.argv[1])\n`;

const flaw = (more) => ({
  rule: "command-injection",
  title: "Name reaches a shell",
  severity: "high",
  confidence: "high",
  category: "injection",
  cwe: "CWE-78",
  summary: "Whoever gives the name runs commands",
  file: "app.py",
  line: 4,
  evidence: "os.system with a joined string",
  remediation: "Use subprocess.run with a list",
  ...more,
});

const REVIEW = {
  say: `Found it. ${JSON.stringify({
    findings: [
      flaw({ severity: "low", title: "Weak thing", rule: "other", line: 6 }),
      flaw(),
      flaw(),
      flaw({ file: "gone.py", title: "Made up" }),
      flaw({ line: 400, rule: "far", title: "Past the end" }),
    ],
    reviewed: ["app.py"],
    questions: ["Who may call it?"],
  })}`,
};
const CHECK = {
  say: JSON.stringify({
    verdicts: [
      { id: "F1", status: "validated", summary: "argv reaches os.system unchanged" },
      { id: "F2", status: "rejected", summary: "nothing comes of it" },
    ],
  }),
};

async function repo(t, steps) {
  const l = await lab(t, steps);
  const git = (...w) => execFileSync("git", w, { cwd: l.src, stdio: "pipe" }).toString();
  writeFileSync(join(l.src, "app.py"), APP);
  mkdirSync(join(l.src, "vendor"));
  writeFileSync(join(l.src, "vendor/lib.py"), "x = 1\n");
  writeFileSync(join(l.src, "NOTES.md"), "Only admins call run.\n");
  git("add", "-A");
  git("commit", "-qm", "first");
  return { ...l, git };
}

async function scan(l, ...more) {
  const words = ["scan", l.src, "--engine", "local", "--model", "m", "--url", l.url, ...more];
  const child = spawn(BIN, words, { env: l.env });
  let out = "",
    err = "";
  child.stdout.on("data", (x) => (out += x));
  child.stderr.on("data", (x) => (err += x));
  const [code] = await once(child, "close");
  return { code, out, err };
}

test("agent scan reviews, keeps what points somewhere, checks it again and writes it", async (t) => {
  const l = await repo(t, [REVIEW, CHECK]);
  const out = join(l.root, "results");
  const r = await scan(l, "--exclude", "vendor", "--knowledge", "NOTES.md", "--out", out);
  assert.equal(r.code, 1, r.err + r.out);
  assert.match(r.out, /F1 \[high\] Name reaches a shell/);
  assert.match(r.out, /app\.py:4 · confidence high · injection CWE-78 · validated/);
  assert.match(r.out, /F2 \[low\] Weak thing[^]*rejected/);
  assert.match(r.out, /Made up at gone\.py:4: no such line/);
  assert.match(r.out, /Past the end at app\.py:400/);
  const found = JSON.parse(readFileSync(join(out, "findings.json"), "utf8"));
  assert.deepEqual(
    found.map((f) => [f.id, f.validation]),
    [
      ["F1", "validated"],
      ["F2", "rejected"],
    ],
  );
  const sarif = JSON.parse(readFileSync(join(out, "results.sarif"), "utf8"));
  assert.equal(sarif.runs[0].results.length, 1);
  assert.equal(sarif.runs[0].results[0].level, "error");
  assert.equal(JSON.parse(readFileSync(join(out, "scan.json"), "utf8")).phase, "completed");
  assert.match(readFileSync(join(out, "report.md"), "utf8"), /Who may call it\?/);
  // The reviewer gets the files in scope and the owner's notes; the checker, the findings.
  const [first, second] = l.asked.map((a) => JSON.stringify(a.body.messages));
  assert.match(first, /app\.py/);
  assert.doesNotMatch(first, /vendor\/lib/);
  assert.match(first, /Only admins call run/);
  assert.match(second, /Name reaches a shell/);
  assert.doesNotMatch(second, /Made up/);
  // A folder with results is not written over.
  assert.match((await scan(l, "--out", out)).err, /not empty/);
});

test("a change is scanned at its head, and a scan without a result is no pass", async (t) => {
  const l = await repo(t, [{ say: '{"findings": []}' }, { say: "no idea" }, { say: "none" }]);
  writeFileSync(join(l.src, "app.py"), `${APP}print("new")\n`);
  l.git("commit", "-qam", "second");
  writeFileSync(join(l.src, "app.py"), "not committed\n");
  const r = await scan(l, "--base", "HEAD~1", "--json");
  assert.equal(r.code, 0, r.err + r.out);
  assert.equal(JSON.parse(r.out).plan.target_kind, "ref_diff");
  const asked = JSON.stringify(l.asked[0].body.messages);
  assert.match(asked, /\+print\(\\\\?"new/);
  assert.doesNotMatch(asked, /not committed/);
  const failed = await scan(l, "--working");
  assert.equal(failed.code, 2, failed.out);
});

test("the tool plans, starts in the background, reads and records a verdict", async (t) => {
  const l = await repo(t, [REVIEW, CHECK]);
  const env = { AGENT_API_KEY: "k-1" };
  const words = ["--engine", "local", "--model", "m", "--url", l.url];
  const off = server(t, words);
  assert.ok(!(await off.raw("tools/list", {})).tools.some((x) => x.name === "security_scan"));
  const s = server(t, words, { settings: { security: { enabled: true } }, env });
  const git = (...w) => execFileSync("git", w, { cwd: s.src, stdio: "pipe" });
  writeFileSync(join(s.src, "app.py"), APP);
  git("add", "-A");
  git("commit", "-qm", "first");
  const scanned = async (args) => (await s.call("security_scan", args)).text;
  const plan = (await scanned({ action: "preflight" })).match(/secplan_\d+/)[0];
  writeFileSync(join(s.src, "app.py"), `${APP}# changed\n`);
  assert.match(await scanned({ action: "start", plan_id: plan }), /stale/);
  writeFileSync(join(s.src, "app.py"), APP);
  const id = (await scanned({ action: "start", plan_id: plan })).match(/secscan_[\w-]+/)[0];
  let status = "";
  for (let k = 0; k < 200 && !status.includes("completed"); k++) {
    await new Promise((r) => setTimeout(r, 100));
    status = await scanned({ action: "status", operation_id: id });
  }
  assert.match(status, /completed; 2 finding/);
  const read = async (path) => (await s.call("read", { path })).text;
  assert.match(await read("security://scans"), new RegExp(id));
  assert.match(await read(`security://scans/${id}/findings`), /F1 \[high\] app\.py:4/);
  assert.match(await read(`security://scans/${id}/findings/F1`), /CWE-78/);
  assert.match(await read(`security://scans/${id}/report`), /# Security scan/);
  assert.match(await read(`security://scans/${id}/coverage`), /"complete":true/);
  assert.match(
    await scanned({
      action: "validate",
      scan_id: id,
      finding_id: "F1",
      validation_status: "rejected",
      validation_summary: "only admins",
    }),
    /now rejected/,
  );
  assert.match(await read(`security://scans/${id}/sarif`), /"results":\[\]/);
  assert.match(await scanned({ action: "cancel", operation_id: id }), /No running operation/);
  assert.ok(!existsSync(join(s.src, "scan.json")));
});

test("a running scan can be cancelled", async (t) => {
  // A model that never answers.
  let asked = 0;
  const silent = createServer(() => asked++).listen(0, "127.0.0.1");
  await once(silent, "listening");
  t.after(() => {
    silent.closeAllConnections();
    silent.close();
  });
  const url = `http://127.0.0.1:${silent.address().port}/v1`;
  const s = server(t, ["--engine", "local", "--model", "m", "--url", url], {
    settings: { security: { enabled: true } },
    env: { AGENT_API_KEY: "k-1" },
  });
  const git = (...w) => execFileSync("git", w, { cwd: s.src, stdio: "pipe" });
  writeFileSync(join(s.src, "app.py"), APP);
  git("add", "-A");
  git("commit", "-qm", "first");
  const scanned = async (args) => (await s.call("security_scan", args)).text;
  const plan = (await scanned({ action: "preflight" })).match(/secplan_\d+/)[0];
  const id = (await scanned({ action: "start", plan_id: plan })).match(/secscan_[\w-]+/)[0];
  for (let k = 0; k < 100 && !asked; k++) await new Promise((r) => setTimeout(r, 100));
  assert.match(
    await scanned({ action: "status", operation_id: id }),
    /Now reviewing group 1 of 1: app\.py; 0 finding\(s\) so far, \$0\.000 spent\.[^]*"now":"reviewing group 1/,
  );
  assert.match(await scanned({ action: "cancel", operation_id: id }), /Cancellation requested/);
  let status = "";
  for (let k = 0; k < 100 && !status.includes("cancelled"); k++) {
    await new Promise((r) => setTimeout(r, 100));
    status = await scanned({ action: "status", operation_id: id });
  }
  assert.match(status, /cancelled/);
});

test("the plan pins the commit, modes, links and settings", async (t) => {
  const l = await repo(t, []);
  const s = server(t, ["--engine", "local", "--model", "m", "--url", l.url], {
    settings: { security: { enabled: true } },
  });
  const git = (...w) => execFileSync("git", w, { cwd: s.src, stdio: "pipe" });
  writeFileSync(join(s.src, "app.py"), APP);
  symlinkSync("app.py", join(s.src, "link"));
  git("add", "-A");
  git("commit", "-qm", "first");
  const scanned = async (args) => (await s.call("security_scan", args)).text;
  const stale = async (change, args = {}) => {
    const planned = await scanned({ action: "preflight", ...args });
    assert.match(planned, /"fingerprint":"[\w-]+"/);
    change();
    assert.match(
      await scanned({ action: "start", plan_id: planned.match(/secplan_\d+/)[0] }),
      /stale/,
    );
  };
  await stale(() => chmodSync(join(s.src, "app.py"), 0o755));
  await stale(() => {
    rmSync(join(s.src, "link"));
    symlinkSync("elsewhere", join(s.src, "link"));
  });
  await stale(() => git("commit", "-q", "--allow-empty", "-m", "again"));
  await stale(() =>
    writeFileSync(
      join(s.root, "config/config.json"),
      '{"security":{"enabled":true},"x":1,"scan":1,"closed":["secret"]}',
    ),
  );
  assert.match(await scanned({ action: "preflight", account: "b" }), /fingerprint/);
});

test("a scoped path, the working tree and an emptied output folder, through the tool", async (t) => {
  const none = { say: '{"findings": []}' };
  const l = await repo(t, [none, none, none]);
  const s = server(t, ["--engine", "local", "--model", "m", "--url", l.url], {
    settings: { security: { enabled: true } },
    env: { AGENT_API_KEY: "k-1" },
  });
  const git = (...w) => execFileSync("git", w, { cwd: s.src, stdio: "pipe" });
  writeFileSync(join(s.src, "app.py"), APP);
  writeFileSync(join(s.src, "other.py"), "y = 1\n");
  git("add", "-A");
  git("commit", "-qm", "first");
  const scanned = async (args) => (await s.call("security_scan", args)).text;
  const run = async (args) => {
    const plan = (await scanned({ action: "preflight", ...args })).match(/secplan_\d+/)[0];
    const id = (await scanned({ action: "start", plan_id: plan })).match(/secscan_[\w-]+/)[0];
    let status = "";
    for (let k = 0; k < 200 && !status.includes(": completed"); k++) {
      await new Promise((r) => setTimeout(r, 100));
      status = await scanned({ action: "status", operation_id: id });
    }
    assert.match(status, /"progress":\{"done":1,"of":1\}/);
    return JSON.stringify(l.asked.at(-1).body.messages);
  };
  const scoped = await run({ target_kind: "scoped_path", include_paths: ["other.py"] });
  assert.match(scoped, /other\.py/);
  assert.doesNotMatch(scoped, /app\.py/);
  writeFileSync(join(s.src, "app.py"), `${APP}print("edited")\n`);
  const tree = await run({ target_kind: "working_tree" });
  assert.match(tree, /\+print\(\\?"edited/);
  assert.doesNotMatch(tree, /other\.py/);
  const out = join(s.root, "out");
  mkdirSync(out);
  writeFileSync(join(out, "old.txt"), "old");
  assert.match(await scanned({ action: "preflight", output_root: out }), /there already/);
  await run({ output_root: out, archive_existing: true });
  assert.ok(existsSync(join(out, "report.md")) && !existsSync(join(out, "old.txt")));
  assert.equal(readdirSync(s.root).filter((n) => n.startsWith("out.archive-")).length, 1);
});

test("big files are cut and many groups all reviewed", async (t) => {
  const steps = Array.from({ length: 12 }, () => ({ say: '{"findings": []}' }));
  const l = await repo(t, steps);
  writeFileSync(join(l.src, "big.py"), "x = 1  # padding padding padding\n".repeat(40_000));
  l.git("add", "-A");
  l.git("commit", "-qm", "big");
  const r = await scan(l, "--json", "--budget", "50");
  assert.equal(r.code, 0, r.err + r.out);
  const done = JSON.parse(r.out);
  assert.ok(done.groups >= 4 && done.done === done.groups, r.out);
  assert.ok(done.coverage.complete);
  const asked = l.asked.map((a) => JSON.stringify(a.body.messages)).join();
  assert.match(asked, /big\.py \(lines 1 to \d+ of it only\)/);
  assert.match(asked, /to 40001 of it only/);
});

test("a stored account's key is the one used", async (t) => {
  const l = await repo(t, [{ say: '{"findings": []}' }, { say: '{"findings": []}' }]);
  const keychain = join(l.root, "keychain");
  writeFileSync(
    keychain,
    `#!/bin/sh\ncase "$5" in *'#work') echo key-of-work ;; *) exit 44 ;; esac\n`,
  );
  chmodSync(keychain, 0o755);
  const env = { ...l.env, AGENT_KEYCHAIN: keychain };
  const r = await scan({ ...l, env }, "--account", "work");
  assert.equal(r.code, 0, r.err + r.out);
  assert.equal(l.asked[0].auth, "Bearer key-of-work");
  const none = await scan({ ...l, env }, "--account", "home");
  assert.equal(none.code, 2, none.out);
  assert.match(none.out + none.err, /no stored key/);
  // A broker's credential is chosen by its id, as omp's credential_id does.
  const at = new URL(l.url).host;
  const broker = createServer((req, res) => {
    res.setHeader("content-type", "application/json");
    res.end(
      JSON.stringify({
        generation: 1,
        credentials: [6, 7].map((id) => ({
          id,
          type: "api_key",
          at,
          identityKey: `n${id}`,
          credential: { type: "api_key", key: `key-of-${id}` },
        })),
      }),
    );
  }).listen(0, "127.0.0.1");
  await once(broker, "listening");
  t.after(() => {
    broker.closeAllConnections();
    broker.close();
  });
  const lent = {
    ...env,
    AGENT_BROKER_URL: `http://127.0.0.1:${broker.address().port}`,
    AGENT_BROKER_TOKEN: "t",
    AGENT_BROKER_SNAPSHOT_TTL_MS: "0",
  };
  const asked = l.asked.length;
  const seven = await scan({ ...l, env: lent }, "--account", "#7");
  assert.equal(seven.code, 0, seven.err + seven.out);
  assert.equal(l.asked[asked].auth, "Bearer key-of-7");
  const nine = await scan({ ...l, env: lent }, "--account", "#9");
  assert.equal(nine.code, 2, nine.out);
  assert.match(nine.out + nine.err, /no key with the id 9/);
});
