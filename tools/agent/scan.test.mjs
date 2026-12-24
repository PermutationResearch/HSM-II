// The security scan, with stand-in models that play the reviewer and the checker.
//   blood build -o agent && node --test scan.test.mjs
import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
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
  assert.match(await scanned({ action: "cancel", operation_id: id }), /Cancellation requested/);
  let status = "";
  for (let k = 0; k < 100 && !status.includes("cancelled"); k++) {
    await new Promise((r) => setTimeout(r, 100));
    status = await scanned({ action: "status", operation_id: id });
  }
  assert.match(status, /cancelled/);
});
