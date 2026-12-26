// A stand-in HTTPS transport. No network service, login or real token is used.
import assert from "node:assert/strict";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import test from "node:test";
import { at, lab, REAL_AGENT, sorted } from "./lab.mjs";

const host = "forge.example.test";
const base = `https://${host}/o/r`;
function forge(t, { write = true } = {}) {
  const l = lab(t, { forgejo: host, quiet_hours: 0 });
  const header = join(l.root, "home", `forgejo-${host}.header`);
  writeFileSync(header, "Authorization: token fixture-only\n", { mode: 0o600 });
  const item = {
    number: 7,
    title: "How to add?",
    body: "Help",
    html_url: base + "/issues/7",
    user: { login: "pat" },
    state: "open",
    created_at: at(),
  };
  const routes = {
    "GET ": { default_branch: "main", permissions: { push: write } },
    "GET /issues": [item],
    "GET /issues/comments": [],
    "GET /issues/7": item,
    "GET /issues/7/comments": [],
    "GET /labels": [{ name: "question", id: 52 }],
    "GET /pulls/8": { number: 8, head: { sha: "abc" } },
    "POST /issues/7/comments": { html_url: base + "/issues/7#issuecomment-9" },
    "POST /issues/7/labels": [],
    "POST /pulls/8/reviews": { html_url: base + "/pulls/8#review" },
    "PATCH /issues/7": {},
  };
  const log = join(l.fake, "forge.jsonl");
  writeFileSync(log, "");
  writeFileSync(
    join(l.bin, "curl"),
    `#!${process.execPath}
const assert = require("node:assert/strict");
const fs = require("node:fs");
const a = process.argv.slice(2);
assert.equal(a[0], "-q");
assert.ok(!a.includes("-L") && !a.includes("--location"));
assert.ok(!a.some(x => x.includes("fixture-only")));
assert.ok(a.includes(${JSON.stringify("@" + header)}));
const url = new URL(a.at(-1));
assert.equal(url.origin, "https://forge.example.test");
assert.ok(url.pathname.startsWith("/api/v1/repos/o/r"));
const path = url.pathname.slice("/api/v1/repos/o/r".length);
const method = a.includes("--request") ? a[a.indexOf("--request")+1] : "POST";
const body = a.includes("--data-binary") ? JSON.parse(fs.readFileSync(a[a.indexOf("--data-binary")+1].slice(1))) : null;
fs.appendFileSync(${JSON.stringify(log)}, JSON.stringify({ method, path, body })+"\\n");
const response = ${JSON.stringify(routes)}[method+" "+path];
process.stdout.write(response === undefined ? "{}\\n404" : JSON.stringify(response)+(a.includes("--write-out") ? "\\n200" : ""));
`,
    { mode: 0o755 },
  );
  l.calls = () => readFileSync(log, "utf8").split("\n").filter(Boolean).map(JSON.parse);
  l.writes = () => l.calls().filter(({ method }) => method !== "GET");
  l.draft = (d) =>
    writeFileSync(
      join(l.root, "home/drafts", d.id + ".json"),
      JSON.stringify({ state: "ready", forgejo: host, repo: "o/r", ...d }),
    );
  return l;
}

test("Forgejo polls, queues, reads the thread, and publishes a confirmed answer with numeric labels", (t) => {
  const l = forge(t);
  l.answers(sorted("question", { answer: "See add.sh." }));
  l.ok("look", "--all");
  assert.equal(l.events()[0].forgejo, host);
  l.ok("run");
  const [draft] = l.drafts();
  assert.equal(draft?.forgejo, host, JSON.stringify(l.events()));
  assert.equal(l.post(draft.id, "no").status, 1);
  assert.deepEqual(l.writes(), []);
  const posted = l.post(draft.id, "yes");
  assert.equal(posted.status, 0, posted.stdout + posted.stderr);
  assert.deepEqual(l.writes(), [
    { method: "POST", path: "/issues/7/comments", body: { body: "See add.sh." } },
    { method: "POST", path: "/issues/7/labels", body: { labels: [52] } },
  ]);
  assert.deepEqual(l.gh(), []);
});

test("Forgejo review checks the head and maps a new-side line", (t) => {
  const l = forge(t);
  const draft = {
    id: "read",
    kind: "review",
    number: 8,
    body: "One note.",
    notes: [{ file: "add.sh", line: 3, body: "Use +." }],
  };
  l.draft({ ...draft, rev: "different" });
  assert.match(l.post("read", "yes").stdout, /changed since/);
  assert.deepEqual(l.writes(), []);
  l.draft({ ...draft, rev: "abc" });
  const posted = l.post("read", "yes");
  assert.equal(posted.status, 0, posted.stdout + posted.stderr);
  assert.deepEqual(l.writes(), [
    {
      method: "POST",
      path: "/pulls/8/reviews",
      body: {
        commit_id: "abc",
        event: "COMMENT",
        body: "One note.",
        comments: [{ path: "add.sh", new_position: 3, body: "Use +." }],
      },
    },
  ]);
  assert.deepEqual(l.gh(), []);
});

test("Forgejo rejects a read-only operator and a changed destination", (t) => {
  const l = forge(t, { write: false });
  l.draft({ id: "answer", kind: "comment", number: 7, body: "A reply." });
  assert.match(l.post("answer", "yes").stdout, /no Forgejo write permission/);
  assert.deepEqual(l.writes(), []);
  l.config((_, r) => {
    delete r.forgejo;
  });
  assert.match(l.post("answer", "yes").stdout, /forge of this draft has changed/);
  assert.deepEqual(l.gh(), []);
});

test("a Code Agent draft for Forgejo still requires the operator's confirmation", (t) => {
  const l = forge(t);
  l.env.AGENT_BIN = REAL_AGENT;
  const run = "issue-7-forge";
  const root = join(l.env.AGENT_STATE, run);
  mkdirSync(root, { recursive: true });
  writeFileSync(
    join(root, "draft.json"),
    JSON.stringify({
      forgejo: host,
      repo: "o/r",
      number: 7,
      source: l.src,
      root,
      into: "main",
      body: "Please clarify.",
    }),
  );
  l.draft({ id: "repair", kind: "run", number: 7, run });
  assert.equal(l.post("repair", "no").status, 1);
  assert.deepEqual(l.writes(), []);
  const result = l.post("repair", "yes");
  assert.equal(result.status, 0, result.stdout + result.stderr);
  assert.deepEqual(l.writes(), [
    { method: "POST", path: "/issues/7/comments", body: { body: "Please clarify." } },
  ]);
  assert.deepEqual(l.gh(), []);
});
