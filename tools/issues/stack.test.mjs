// What went wrong between the parts, and the Flywheel ledger of a clone. Build
// this, ../checkout and ../flywheel first.
import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import test from "node:test";
import { BIN, OWNER, at, commented, issue, lab, opened, serve, sorted, until } from "./lab.mjs";

const FLYWHEEL = process.env.FLYWHEEL_BIN || resolve(import.meta.dirname, "../flywheel/flywheel");
const RUN = "issue-7-20261224-101500-7";

/** An issue with a change ready to post, or with a question about the fault. */
function begun(t, end, set) {
  const l = lab(t, set);
  l.world({ issues: { 7: issue(7, "add.sh subtracts", "it does") } });
  l.answers(sorted("bug"), end);
  return l;
}
async function said(l, s, id, text, answer) {
  l.answers(...answer);
  const { said } = await s.hook("issue_comment", commented(id, 7, text, OWNER));
  const name = said.slice(7);
  return until(name, () =>
    l.events().find((e) => e.id === name && !/waiting|running/.test(e.state)),
  );
}

test("an answer to `needs-info` has the fault looked at anew", async (t) => {
  const l = begun(t, "ask");
  l.ok("do", "o/r#7");
  l.ok("run");
  const s = await serve(t, l);
  const e = await said(l, s, 1, "/agent run it with 2 3", [{ do: "change", answer: "" }, "ok"]);
  assert.equal(e.state, "done", e.why);
  assert.deepEqual(l.agent().at(-1).slice(0, 2), ["issue", "7"], "there is nothing to resume");
  assert.deepEqual(
    l.drafts().map((d) => [d.kind, d.run]),
    [["run", RUN]],
  );
});

test("an answer does not throw a finished change away; stop does", async (t) => {
  const l = begun(t, "ok");
  l.ok("do", "o/r#7");
  l.ok("run");
  const s = await serve(t, l);
  await said(l, s, 1, "how far is it?", [{ do: "answer", answer: "It waits for review." }]);
  assert.deepEqual(
    l
      .drafts()
      .map((d) => d.kind)
      .sort(),
    ["comment", "run"],
  );
  await said(l, s, 2, "leave it", [{ do: "stop", answer: "Understood." }]);
  assert.deepEqual(
    l.drafts().map((d) => d.kind),
    ["comment"],
  );
});

test("a yes is to what was shown, not to what became of it", (t) => {
  const l = begun(t, "ok");
  l.ok("do", "o/r#7");
  l.ok("run");
  const [d] = l.drafts();
  const typed = `import os,pty,sys
pid,fd=pty.fork()
if pid==0: os.execvp(sys.argv[2],sys.argv[2:])
seen=b"";asked=0
while True:
    try: b=os.read(fd,65536)
    except OSError: break
    if not b: break
    seen+=b
    if seen.count(b"Type yes: ")>asked:
        asked+=1
        if asked==1: os.system(sys.argv[1])
        os.write(fd,b"yes\\n")
sys.stdout.buffer.write(seen);sys.exit(os.waitstatus_to_exitcode(os.waitpid(pid,0)[1]))`;
  const r = spawnSync("python3", ["-c", typed, `'${BIN}' drop ${d.id}`, BIN, "post", d.id], {
    env: l.env,
    encoding: "utf8",
    timeout: 60_000,
  });
  assert.equal(r.status, 2, r.stdout);
  assert.match(r.stdout, /was dropped meanwhile; nothing was posted/);
  assert.deepEqual(l.sent(), []);
});

test("pictures of a draft do not go up without its yes", (t) => {
  const l = begun(t, "ok");
  l.ok("do", "o/r#7");
  l.ok("run");
  const [d] = l.drafts();
  for (const more of [[], ["guess"]]) {
    const r = l.run("upload", d.id, ...more);
    assert.notEqual(r.status, 0);
    assert.match(r.stderr, /go up when their draft is posted/);
  }
});

test("when the server starts it clears what idle runs left", async (t) => {
  const l = lab(t);
  const tmp = join(l.env.AGENT_STATE, RUN, "tmp");
  mkdirSync(tmp, { recursive: true });
  mkdirSync(join(l.root, "home/threads"), { recursive: true });
  writeFileSync(
    join(l.root, "home/threads/o__r__7.json"),
    JSON.stringify({ repo: "o/r", number: 7, run: RUN }),
  );
  await serve(t, l);
  await until("the scratch folder to go", () => !existsSync(tmp));
});

test("by looking, a draft pull request is read once it is made ready", (t) => {
  const l = lab(t);
  l.config((c) => (c.parallel = 0));
  const i = {
    number: 9,
    title: "x",
    body: "",
    state: "open",
    html_url: "u",
    user: { login: "sam", type: "User" },
    author_association: "NONE",
    created_at: at(),
    updated_at: at(),
    pull_request: {},
    draft: true,
  };
  const w = (more) =>
    l.world({
      api: {
        "repos/o/r/issues": [{ ...i, ...more }],
        "repos/o/r/pulls/9": { ...i, ...more, head: { sha: "abcdef0123456789" } },
      },
    });
  l.world({});
  l.ok("look");
  w({});
  assert.match(l.ok("look"), /0 new/);
  // It was opened long before the look that finds it ready.
  writeFileSync(join(l.root, "home/index/o__r.seen"), at(-60));
  w({ created_at: at(-9e5), draft: false });
  assert.match(l.ok("look"), /1 new/);
  assert.equal(l.events()[0].id, "o__r-review-9-abcdef012345");
  assert.match(l.ok("look"), /0 new/);
});

test("what is worked on is in the ledger of the clone, until it is merged", async (t) => {
  const l = begun(t, "ok", { ledger: true });
  l.env.FLYWHEEL_BIN = FLYWHEEL;
  const fly = (...a) => {
    const r = spawnSync(FLYWHEEL, a, { cwd: l.src, encoding: "utf8" });
    assert.equal(r.status, 0, r.stderr);
    return r.stdout;
  };
  fly("init", "--prefix", "fx");
  const all = () =>
    JSON.parse(fly("list", "--all", "--json")).issues.map(
      (i) => JSON.parse(fly("show", i.id, "--json"))[0],
    );
  l.ok("do", "o/r#7");
  l.ok("run");
  const [entry, ...more] = all();
  assert.deepEqual(more, []);
  assert.deepEqual(
    [entry.title, entry.issue_type, entry.status, entry.assignee, entry.external_ref],
    ["add.sh subtracts", "bug", "in_progress", "issues", "https://github.com/o/r/issues/7"],
  );
  assert.match(entry.comments.at(-1).text, /A tested change waits for a person: issues post/);
  assert.equal(l.post(l.drafts()[0].id, "yes,yes").status, 0);
  assert.match(all()[0].comments.at(-1).text, /Posted: https:\/\/github\.com\/o\/r\/pull\/50/);
  const s = await serve(t, l);
  await s.hook("pull_request", {
    action: "closed",
    repository: { full_name: "o/r" },
    pull_request: {
      number: 50,
      closed_at: at(),
      merged_at: at(),
      merge_commit_sha: "abc123",
      user: {},
    },
  });
  await until("closed", () => all()[0].status === "closed");
  assert.equal(all()[0].close_reason, "merged as abc123 in pull request #50");
});

test("without a ledger, or with a broken one, the work goes on", (t) => {
  const l = begun(t, "ok", { ledger: true });
  l.ok("do", "o/r#7");
  l.ok("run");
  assert.equal(l.drafts()[0].kind, "run");
  assert.match(l.ok("log", l.events()[0].id), /ledger of o\/r: there is no ledger of plain files/);
  assert.ok(!existsSync(join(l.src, ".beads")));
});

const dead = (pid) => {
  try {
    process.kill(pid, 0);
  } catch {
    return true;
  }
  // One nobody waits for is dead as well.
  const stat = `/proc/${pid}/stat`;
  return existsSync(stat) && / Z /.test(readFileSync(stat, "utf8"));
};

test("what a dead worker had running is ended before its issue is tried again", async (t) => {
  const l = lab(t);
  l.world({ issues: { 7: issue(7, "add.sh subtracts", "it does") } });
  l.answers(sorted("bug"), "cut", "ok");
  l.ok("do", "o/r#7");
  await serve(t, l);
  const id = l.events()[0].id;
  const e = await until("the run", () => {
    const x = l.events().find((y) => y.id === id);
    return x.state === "running" && l.agent().some((a) => a[0] === "issue") && x;
  });
  const [pid] = readFileSync(join(l.root, `home/logs/.${e.pid}.job`), "utf8")
    .split(" ")
    .map(Number);
  assert.ok(!dead(pid));
  // The worker alone, as when the system kills it for its memory.
  process.kill(e.pid, "SIGKILL");
  await until("its end", () => dead(pid));
  const x = await until("the retry", () =>
    l.events().find((y) => y.id === id && y.state !== "running"),
  );
  assert.match(x.why, /ended without a word/);
  assert.ok(!existsSync(join(l.root, `home/logs/.${e.pid}.job`)));
});

test("a number that belongs to another program now is left alone", async (t) => {
  const l = lab(t);
  const other = spawn("sleep", ["60"], { detached: true });
  t.after(() => other.kill("SIGKILL"));
  const gone = spawnSync("true").pid;
  mkdirSync(join(l.root, "home/logs"), { recursive: true });
  writeFileSync(join(l.root, `home/logs/.${gone}.job`), `${other.pid} 12345\n`);
  const event = {
    id: "o__r-x",
    kind: "triage",
    repo: "o/r",
    number: 7,
    state: "running",
    pid: gone,
    group: other.pid,
    begun: 1,
    made: 1,
  };
  writeFileSync(join(l.root, "home/events/o__r-x.json"), JSON.stringify(event));
  await serve(t, l);
  await until("the retry", () =>
    l.events().find((e) => e.id === "o__r-x" && e.state === "waiting"),
  );
  assert.ok(!dead(other.pid));
});

test("what ended long ago is put aside, and still known", async (t) => {
  const l = lab(t);
  const now = Math.floor(Date.now() / 1000);
  const put = (id, days, state) =>
    writeFileSync(
      join(l.root, `home/events/${id}.json`),
      JSON.stringify({
        id,
        kind: "triage",
        repo: "o/r",
        number: 7,
        state,
        made: now - days * 86_400,
        ended: now - days * 86_400,
        after: now + 9_999,
      }),
    );
  put("o__r-old", 40, "done");
  put("o__r-new", 5, "done");
  put("o__r-open", 40, "waiting");
  const s = await serve(t, l);
  await until("the old one", () => existsSync(join(l.root, "home/events/old/o__r-old.json")));
  const page = await s.api("/api/state");
  assert.deepEqual(page.body.events.map((e) => e.id).sort(), ["o__r-new", "o__r-open"]);
  assert.equal(l.events().length, 3);
  assert.equal(l.run("log", "o__r-old").status, 0);
  l.ok("retry", "o__r-old");
  assert.ok(existsSync(join(l.root, "home/events/o__r-old.json")));
  assert.ok(!existsSync(join(l.root, "home/events/old/o__r-old.json")));
});
