// `github` and `gitlab`, against stand-ins for `gh` and `glab`: nothing here
// reaches a real forge. The git work is real, with a bare folder as the remote.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { chmodSync, existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { lab } from "./chat-bench.mjs";

const answers = (l, k = -1) =>
  l.asked
    .at(k)
    .body.messages.filter((m) => m.role === "tool")
    .map((m) => m.content);
// What `read` answers, without its line numbers.
const said = (l) => answers(l).map((x) => x.replace(/^\d+\t/gm, "").trimEnd());
const put = (path, value) => {
  mkdirSync(join(path, ".."), { recursive: true });
  writeFileSync(path, typeof value === "string" ? value : JSON.stringify(value));
};
// The forge tools are off until the settings say so.
const config = (l, value) =>
  put(join(l.root, "config", "config.json"), {
    ...value,
    github: { enabled: true, ...value.github },
    gitlab: { enabled: true, ...value.gitlab },
  });

/** A program that logs its words and answers by the first pattern they fit. */
function standIn(l, name, table) {
  const log = join(l.root, `${name}.log`);
  const bin = join(l.root, name);
  put(join(l.root, `${name}.json`), table);
  put(
    bin,
    `#!/usr/bin/env node
const fs = require("node:fs");
const words = process.argv.slice(2);
fs.appendFileSync(${JSON.stringify(log)}, JSON.stringify(words) + "\\n");
const table = JSON.parse(fs.readFileSync(${JSON.stringify(join(l.root, `${name}.json`))}));
const hit = table.find(([p]) => new RegExp(p).test(words.join(" ")));
if (!hit) { process.stderr.write("no answer for: " + words.join(" ")); process.exit(1); }
let [p, out, code] = hit;
// One answer after the other, the last one from then on.
if (out && out.seq) {
  const before = fs.readFileSync(${JSON.stringify(log)}, "utf8").trim().split("\\n");
  const n = before.filter((x) => new RegExp(p).test(JSON.parse(x).join(" "))).length;
  out = out.seq[Math.min(n, out.seq.length) - 1];
}
(code ? process.stderr : process.stdout).write(typeof out === "string" ? out : JSON.stringify(out));
process.exit(code ?? 0);
`,
  );
  chmodSync(bin, 0o755);
  if (!existsSync(join(l.root, "config", "config.json"))) config(l, {});
  l.env[name === "gh" ? "GH_BIN" : "GLAB_BIN"] = bin;
  l.env.XDG_CACHE_HOME = join(l.root, "cache");
  return () =>
    existsSync(log)
      ? readFileSync(log, "utf8")
          .trim()
          .split("\n")
          .map((x) => JSON.parse(x))
      : [];
}

const file = (text) => ({ encoding: "base64", content: Buffer.from(text).toString("base64") });

test("github looks: a file and its lines, a folder, searches by date, a failed run", async (t) => {
  const calls = [
    ["github", { op: "file_read", repo: "o/r", path: "src/a.rs:2-3" }],
    ["github", { op: "file_read", repo: "o/r", path: "src/a.rs:-1", branch: "dev" }],
    ["github", { op: "file_read", repo: "o/r", path: "src" }],
    ["github", { op: "file_read", repo: "o/r", path: "src/a.rs:3-2" }],
    ["github", { op: "file_read", repo: "o/r", path: "src/a.rs:9-" }],
    ["github", { op: "search_issues", repo: "o/r", query: "crash", since: "2026-01-05" }],
    ["github", { op: "search_code", query: "x", since: "3d" }],
    ["github", { op: "search_commits" }],
    ["github", { op: "run_watch", repo: "o/r", run: 5, tail: 2 }],
    ["github", { op: "file_read", repo: "--evil", path: "a" }],
  ];
  const l = await lab(t, [{ calls }, { say: "ok" }]);
  const log = standIn(l, "gh", [
    ["contents/src/a.rs", file("one\ntwo\nthree\nfour\n")],
    [
      "contents/src( |$)",
      [
        { name: "a.rs", type: "file" },
        { name: "b", type: "dir" },
      ],
    ],
    [
      "search/issues",
      {
        items: [
          {
            number: 4,
            title: "It crashes",
            state: "open",
            user: { login: "ann" },
            repository_url: "https://api.github.com/repos/o/r",
            html_url: "https://github.com/o/r/issues/4",
          },
        ],
      },
    ],
    [
      "actions/runs/5/jobs",
      {
        jobs: [
          {
            id: 9,
            name: "test",
            status: "completed",
            conclusion: "failure",
            steps: [{ name: "run tests", conclusion: "failure" }],
          },
        ],
      },
    ],
    ["actions/runs/5$", { id: 5, name: "CI", status: "completed", conclusion: "failure" }],
    ["actions/jobs/9/logs", "first\nsecond\n\u001b[31mthird\u001b[0m\n"],
  ]);
  await l.pipe("go\n", "--web");
  const [some, last, folder, reversed, past, issues, code, empty, run, flag] = answers(l);
  assert.equal(some, "[lines 2-3 of 4]\ntwo\nthree");
  assert.equal(last, "[lines 4-4 of 4]\nfour");
  assert.match(folder, /a\.rs\nb\/$/);
  assert.match(reversed, /not a range of lines/);
  assert.match(past, /has 4 lines/);
  assert.match(issues, /1 result\n- #4 It crashes\n {2}o\/r open by ann/);
  assert.match(code, /knows no dates/);
  assert.match(empty, /give a query, or since or until/);
  assert.match(run, /^# Failed\nRun 5 CI: failure/);
  assert.match(run, /test: failure at step `run tests`/);
  assert.match(run, /the last 2 of 3 lines\nsecond\nthird\n/);
  assert.match(run, /whole logs are in /);
  assert.match(flag, /repo cannot be --evil/);
  const sent = log().map((w) => w.join(" "));
  assert.ok(sent.some((x) => x.includes("q=crash created:>=2026-01-05 repo:o/r is:issue")));
  assert.ok(sent.some((x) => x.endsWith("-f ref=dev")));
  assert.ok(!sent.some((x) => x.includes("evil")));
});

const WRITES = [
  ["github", { op: "pr_create", title: "T", body: "B" }],
  ["github", { op: "pr_update", pr: "3", label: ["bug"] }],
  ["github", { op: "pr_push", branch: "main" }],
  ["gitlab", { op: "mr_create", title: "T" }],
  ["gitlab", { op: "mr_update", mr: 2, state: "closed" }],
  ["gitlab", { op: "mr_note", mr: 2, body: "hello" }],
  ["gitlab", { op: "mr_discussion_resolve", mr: 2, discussion: "abcdefgh" }],
  ["gitlab", { op: "job_retry", job: 4 }],
];

test("nothing is written on a forge without the person, whatever the approval mode or project says", async (t) => {
  const l = await lab(t, [{ calls: WRITES }, { say: "ok" }]);
  const gh = standIn(l, "gh", [[".", "done"]]);
  const glab = standIn(l, "glab", [[".", "{}"]]);
  config(l, { tools: { approvalMode: "yolo" } });
  const ops = ["pr_create", "pr_update", "pr_push", "mr_create", "mr_note", "job_retry"];
  put(join(l.src, ".agent", "config.json"), { github: { allow: ops }, gitlab: { allow: ops } });
  await l.pipe("go\n", "--web");
  const said = answers(l);
  // The push stops earlier: the branch is not one a checkout made.
  for (const [k, x] of said.entries())
    assert.match(x, k === 2 ? /not made by pr_checkout/ : /nobody to give it/, `${k}: ${x}`);
  assert.deepEqual(gh(), []);
  assert.deepEqual(glab(), []);
});

test("the person's own settings may allow one operation by name, and only that one", async (t) => {
  const l = await lab(t, [{ calls: [WRITES[0], WRITES[1]] }, { say: "ok" }]);
  const gh = standIn(l, "gh", [
    ["pr create", "https://github.com/o/r/pull/8\n"],
    ["pr view", { number: 8, title: "T", url: "https://github.com/o/r/pull/8", state: "OPEN" }],
  ]);
  config(l, { tools: { approvalMode: "yolo" }, github: { allow: ["pr_create"] } });
  await l.pipe("go\n", "--web");
  const [made, changed] = answers(l);
  assert.match(made, /# Created Pull Request\n#8: T/);
  assert.match(changed, /pr_update writes on the server.*nobody/);
  assert.deepEqual(gh()[0], ["pr", "create", "--title=T", "--body=B"]);
  assert.ok(!gh().some((w) => w[1] === "edit"));
});

test("the person is asked at each write, and a yes is for that one only", async (t) => {
  const note = ["gitlab", { op: "mr_note", mr: 2, body: "looks right" }];
  const l = await lab(t, [{ calls: [note] }, { calls: [note] }, { say: "all told" }]);
  const glab = standIn(l, "glab", [[".", "{}"]]);
  config(l, { tools: { approvalMode: "yolo" } });
  const { out } = await l.type(
    [
      ["› ", "go\r"],
      ["body: looks right", "always\r"],
      ["body: looks right", "n\r"],
      ["all told", "/quit\r"],
    ],
    "--web",
  );
  assert.match(out, /gitlab mr_note writes on the server, as you:/);
  assert.equal(glab().length, 1);
  assert.match(answers(l)[1], /did not allow/);
});

const git = (cwd, ...words) =>
  execFileSync("git", ["-c", "user.name=a", "-c", "user.email=a@b.invalid", ...words], {
    cwd,
    encoding: "utf8",
  }).trim();

test("a pull request is fetched into its own worktree, and its new commit pushed back", async (t) => {
  const commit = [
    "bash",
    {
      command:
        "cd .agent/worktrees/pr-7 && echo fix > fix.txt && git add fix.txt && git -c user.name=a -c user.email=a@b.invalid commit -qm fix",
    },
  ];
  const l = await lab(t, [
    { calls: [["github", { op: "pr_checkout", pr: 7 }]] },
    { calls: [commit] },
    { calls: [["github", { op: "pr_push", branch: "pr-7" }]] },
    { calls: [["github", { op: "pr_checkout", pr: "#7" }]] },
    { say: "ok" },
  ]);
  const origin = join(l.root, "origin.git");
  git(l.root, "init", "-q", "--bare", origin);
  git(l.src, "checkout", "-qb", "main");
  git(l.src, "add", "greet.txt");
  git(l.src, "commit", "-qm", "one");
  git(l.src, "remote", "add", "origin", origin);
  git(l.src, "push", "-q", "origin", "main", "main:feature");
  standIn(l, "gh", [
    ["pr view 7", { number: 7, headRefName: "feature", url: "https://github.com/o/r/pull/7" }],
  ]);
  config(l, { tools: { approvalMode: "yolo" }, github: { allow: ["pr_push"] } });
  await l.pipe("go\n", "--web");
  const said = answers(l);
  assert.match(said[0], /Pr #7 checked out\nWorktree: .*\.agent\/worktrees\/pr-7\nBranch: pr-7/);
  assert.match(said[2], /# Pushed Branch\nLocal: pr-7\nRemote: origin/);
  assert.match(said[3], /was already checked out/);
  assert.equal(git(origin, "show", "feature:fix.txt"), "fix");
  assert.equal(git(l.src, "status", "--porcelain"), "");
  assert.equal(git(l.src, "config", "branch.pr-7.ompPrHeadRef"), "feature");
});

test("issue:// and pr:// are kept for a while, and an old copy shows when gh fails", async (t) => {
  const read = (path) => ["read", { path }];
  const l = await lab(t, [
    { calls: [read("issue://3"), read("pr://o/r/7/diff"), read("pr://o/r/7/diff/2")] },
    { say: "ok" },
    { calls: [read("issue://3")] },
    { say: "ok" },
    { calls: [read("issue://3")] },
    { say: "ok" },
    { calls: [read("issue://?state=closed&limit=5")] },
    { say: "ok" },
  ]);
  const diff =
    "diff --git a/x b/x\n--- a/x\n+++ b/x\n+new\ndiff --git a/y b/y\n--- a/y\n+++ b/y\n-old\n";
  const log = standIn(l, "gh", [
    ["issue view 3", "the third issue"],
    ["pr diff 7", diff],
    ["issue list", "3 open the third"],
  ]);
  await l.pipe("go\n", "--web");
  const [issue, files, second] = said(l);
  assert.equal(issue, "the third issue");
  assert.match(files, /2 changed files.*\n1\. x \+1 -0\n2\. y \+0 -1$/);
  assert.match(second, /^diff --git a\/y b\/y/);
  assert.equal(log().length, 2, "one view and one diff");

  // Past the soft age with gh failing: the old copy, and why.
  put(join(l.root, "gh.json"), [[".", "offline", 1]]);
  config(l, { github: { cache: { softTtlSec: 0 } } });
  await l.pipe("go\n", "--web");
  assert.match(said(l)[0], /^\[a copy \d+ s old: gh: offline\]\nthe third issue$/);

  // Past the hard age there is no copy to show.
  config(l, { github: { cache: { softTtlSec: 0, hardTtlSec: 0 } } });
  await l.pipe("go\n", "--web");
  assert.match(said(l)[0], /offline/);
  assert.doesNotMatch(said(l)[0], /third issue/);

  rmSync(join(l.root, "gh.log"));
  put(join(l.root, "gh.json"), [["issue list", "3 open the third"]]);
  await l.pipe("go\n", "--web");
  assert.equal(said(l)[0], "3 open the third");
  assert.deepEqual(log()[0], ["issue", "list", "--state=closed", "--limit=5"]);
});

test("gitlab looks and, once allowed, remarks on a changed line", async (t) => {
  const calls = [
    ["gitlab", { op: "file_read", repo: "g/p", path: "a/b.txt:2-" }],
    ["gitlab", { op: "mr_discussions", mr: 2 }],
    ["gitlab", { op: "mr_note", mr: 2, path: "a/b.txt", line: 2, body: "@here" }],
    ["gitlab", { op: "job_log", job: 4, tail: 1 }],
    ["gitlab", { op: "ci_lint" }],
  ];
  const l = await lab(t, [{ calls }, { say: "ok" }]);
  const glab = standIn(l, "glab", [
    ["repository/files/a%2Fb.txt\\?ref=HEAD", file("one\ntwo\n")],
    ["--method POST projects/:id/merge_requests/2/discussions", { id: "new" }],
    [
      "merge_requests/2/discussions",
      [{ id: "abcdefgh12345678", notes: [{ author: { username: "bo" }, body: "why?" }] }],
    ],
    ["merge_requests/2$", { diff_refs: { base_sha: "b", start_sha: "s", head_sha: "h" } }],
    ["jobs/4/trace", "a\nb\n"],
    ["ci/lint", { valid: false, errors: ["jobs config should contain at least one visible job"] }],
  ]);
  put(join(l.src, ".gitlab-ci.yml"), "stages: [a]\n");
  config(l, { gitlab: { allow: ["mr_note"] } });
  await l.pipe("go\n", "--web");
  const [lines, discussions, noted, trace, lint] = answers(l);
  assert.equal(lines, "[lines 2-2 of 2]\ntwo");
  assert.match(discussions, /- discussion abcdefgh1234\n {2}bo: why\?/);
  assert.equal(noted, "Remarked on a/b.txt of !2.");
  assert.match(trace, /the last 1 of 2 lines\nb/);
  assert.match(lint, /not valid\.\nErrors:\njobs config/);
  const post = glab().find((w) => w[2] === "POST" && w[3].endsWith("/discussions"));
  assert.ok(post.includes("body=@here") && post.includes("position[new_line]=2"));
  assert.equal(post[post.indexOf("body=@here") - 1], "--raw-field");
});

test("github: the repository, and a run watched until it ends", async (t) => {
  const calls = [
    ["github", { op: "repo_view", repo: "o/r" }],
    ["github", { op: "run_watch", repo: "o/r", run: 5 }],
    ["github", { op: "run_watch" }],
  ];
  const l = await lab(t, [{ calls }, { say: "ok" }]);
  git(l.src, "add", "greet.txt");
  git(l.src, "commit", "-qm", "one");
  const run = (status, conclusion) => ({ id: 5, name: "CI", status, conclusion });
  const job = { id: 9, name: "test", status: "completed", conclusion: "success", steps: [] };
  const log = standIn(l, "gh", [
    ["repo view o/r", { nameWithOwner: "o/r", description: "A thing", url: "u" }],
    ["repo view --json nameWithOwner", { nameWithOwner: "o/r" }],
    ["actions/runs/5/jobs", { jobs: [job] }],
    ["actions/runs/5$", { seq: [run("in_progress"), run("completed", "success")] }],
    ["actions/runs -f head_sha=", { workflow_runs: [run("completed", "success")] }],
  ]);
  await l.pipe("go\n", "--web");
  const [about, watched, commit] = answers(l);
  assert.match(about, /# o\/r\nA thing/);
  assert.match(watched, /^# Succeeded\nRun 5 CI: success/);
  assert.match(commit, /^# Succeeded\nRun 5 CI: success/);
  const sent = log().map((w) => w.join(" "));
  assert.equal(sent.filter((x) => x.endsWith("actions/runs/5")).length, 2);
  const head = git(l.src, "rev-parse", "HEAD");
  // A commit's runs are looked at again, in case more appear.
  assert.equal(sent.filter((x) => x.includes(`head_sha=${head}`)).length, 2);
});

test("a pull request from a fork is fetched from the fork", async (t) => {
  const l = await lab(t, [{ calls: [["github", { op: "pr_checkout", pr: 8 }]] }, { say: "ok" }]);
  const origin = join(l.root, "origin.git");
  const fork = join(l.root, "fork.git");
  git(l.root, "init", "-q", "--bare", origin);
  git(l.root, "init", "-q", "--bare", fork);
  git(l.src, "checkout", "-qb", "main");
  git(l.src, "add", "greet.txt");
  git(l.src, "commit", "-qm", "one");
  git(l.src, "remote", "add", "origin", origin);
  git(l.src, "push", "-q", "origin", "main");
  git(l.src, "push", "-q", fork, "main:patch");
  git(l.src, "config", `url.${fork}.insteadOf`, "https://github.com/ann/fork.git");
  standIn(l, "gh", [
    [
      "pr view 8",
      {
        number: 8,
        headRefName: "patch",
        url: "https://github.com/o/r/pull/8",
        isCrossRepository: true,
        maintainerCanModify: true,
        headRepository: { name: "fork" },
        headRepositoryOwner: { login: "ann" },
      },
    ],
  ]);
  config(l, { tools: { approvalMode: "yolo" } });
  await l.pipe("go\n", "--web");
  assert.match(answers(l)[0], /Pr #8 checked out[^]*Branch: pr-8/);
  assert.equal(git(l.src, "config", "branch.pr-8.remote"), "fork-ann");
  assert.equal(git(l.src, "config", "branch.pr-8.ompPrIsCrossRepository"), "true");
  assert.equal(git(l.src, "config", "branch.pr-8.ompPrMaintainerCanModify"), "true");
});

test("gitlab: project, issue, searches and pipelines", async (t) => {
  const calls = [
    ["gitlab", { op: "repo_view", repo: "g/p" }],
    ["gitlab", { op: "issue_view", repo: "g/p", issue: 3 }],
    ["gitlab", { op: "search_mrs", repo: "g/p", query: "x" }],
    ["gitlab", { op: "search_issues", repo: "g/p", query: "x" }],
    ["gitlab", { op: "search_code", repo: "g/p", query: "x" }],
    ["gitlab", { op: "search_commits", repo: "g/p", query: "x" }],
    ["gitlab", { op: "search_projects", query: "x" }],
    ["gitlab", { op: "pipeline_list", repo: "g/p", branch: "main" }],
    ["gitlab", { op: "pipeline_view", repo: "g/p", pipeline: 6 }],
    ["gitlab", { op: "pipeline_watch", repo: "g/p", pipeline: 6 }],
  ];
  const l = await lab(t, [{ calls }, { say: "ok" }]);
  const item = { iid: 4, title: "Fix", state: "opened", web_url: "w", author: { username: "bo" } };
  const pipeline = { id: 6, ref: "main", status: "success", web_url: "w", created_at: "today" };
  standIn(l, "glab", [
    ["projects/g%2Fp$", { path_with_namespace: "g/p", description: "A thing", web_url: "w" }],
    ["issues/3/notes", [{ author: { username: "bo" }, body: "me too" }]],
    ["issues/3$", { ...item, description: "It breaks" }],
    ["scope=merge_requests", [item]],
    ["scope=issues", [item]],
    ["scope=blobs", [{ path: "a.rs", startline: 2, data: "let x" }]],
    ["scope=commits", [{ short_id: "abc", title: "one", author_name: "bo" }]],
    ["scope=projects", [{ path_with_namespace: "g/q", web_url: "w" }]],
    ["pipelines/6/jobs", [{ id: 1, name: "test", status: "success" }]],
    ["pipelines/6/bridges", []],
    ["pipelines/6$", pipeline],
    ["pipelines\\?", [pipeline]],
  ]);
  await l.pipe("go\n", "--web");
  const [about, issue, mrs, issues, code, commits, projects, list, view, watched] = answers(l);
  assert.match(about, /# g\/p\nA thing/);
  assert.match(issue, /# #3 Fix \(opened\)[^]*It breaks[^]*me too/);
  assert.match(mrs, /1 result\n[^]*Fix/);
  assert.match(issues, /Fix/);
  assert.match(code, /- a\.rs:2\n {2}let x/);
  assert.match(commits, /- abc one by bo/);
  assert.match(projects, /- g\/q/);
  assert.match(list, /- 6 success on main/);
  assert.match(view, /Pipeline 6 on main: success/);
  assert.match(watched, /^# Finished\nPipeline 6/);
});

test("gitlab writes, each allowed by name: a merge request made, changed, fetched and pushed", async (t) => {
  const commit = [
    "bash",
    {
      command:
        "cd .agent/worktrees/mr-2 && echo fix > fix.txt && git add fix.txt && git -c user.name=a -c user.email=a@b.invalid commit -qm fix",
    },
  ];
  const l = await lab(t, [
    {
      calls: [
        ["gitlab", { op: "mr_create", repo: "g/p", title: "T", body: "B" }],
        ["gitlab", { op: "mr_update", repo: "g/p", mr: 2, title: "U", state: "closed" }],
        ["gitlab", { op: "mr_checkout", repo: "g/p", mr: 2 }],
      ],
    },
    { calls: [commit] },
    {
      calls: [
        ["gitlab", { op: "mr_push", branch: "mr-2" }],
        ["gitlab", { op: "mr_discussion_resolve", repo: "g/p", mr: 2, discussion: "abcdefgh" }],
        ["gitlab", { op: "job_retry", repo: "g/p", job: 4 }],
      ],
    },
    { say: "ok" },
  ]);
  const origin = join(l.root, "origin.git");
  git(l.root, "init", "-q", "--bare", origin);
  git(l.src, "checkout", "-qb", "main");
  git(l.src, "add", "greet.txt");
  git(l.src, "commit", "-qm", "one");
  git(l.src, "remote", "add", "origin", origin);
  git(l.src, "push", "-q", "origin", "main", "main:feature");
  const glab = standIn(l, "glab", [
    ["^mr create", "made !2\n"],
    ["^mr update", "updated\n"],
    ["^mr close", "closed\n"],
    ["--method PUT .*discussions/abcdefgh12345678\\?resolved=true", {}],
    ["merge_requests/2/discussions", [{ id: "abcdefgh12345678" }]],
    [
      "merge_requests/2$",
      { source_branch: "feature", web_url: "w", source_project_id: 1, target_project_id: 1 },
    ],
    ["jobs/4/retry", { id: 5, status: "pending" }],
  ]);
  const allow = ["mr_create", "mr_update", "mr_push", "mr_discussion_resolve", "job_retry"];
  config(l, { tools: { approvalMode: "yolo" }, gitlab: { allow } });
  await l.pipe("go\n", "--web");
  const said = answers(l);
  assert.match(said[0], /# Created Merge Request\nmade !2/);
  assert.match(said[1], /# Updated Merge Request\nupdated\nclosed/);
  assert.match(said[2], /Mr #2 checked out[^]*Branch: mr-2/);
  assert.match(said[4], /# Pushed Branch\nLocal: mr-2/);
  assert.equal(git(origin, "show", "feature:fix.txt"), "fix");
  assert.match(said[5], /abcdefgh12345678 of !2 is now resolved/);
  assert.match(said[6], /Retried job 4: new job 5, pending/);
  assert.ok(glab().some((w) => w[1] === "create" && w.includes("--push=false")));
});

test("plan mode: a forge is looked at and not written to", async (t) => {
  const calls = [
    ["github", { op: "pr_checkout", pr: 7 }],
    ["github", { op: "pr_create", title: "T", body: "B" }],
    ["gitlab", { op: "ci_lint" }],
    ["github", { op: "repo_view", repo: "o/r" }],
  ];
  const l = await lab(t, [{ calls }, { say: "planned" }]);
  const gh = standIn(l, "gh", [["repo view", { nameWithOwner: "o/r" }]]);
  config(l, { tools: { approvalMode: "yolo" }, github: { allow: ["pr_create"] } });
  await l.pipe("/plan go\n", "--web");
  const [checkout, create, lint, about] = answers(l);
  for (const x of [checkout, create, lint]) assert.match(x, /plan/i);
  assert.match(about, /# o\/r/);
  assert.equal(gh().length, 1);
});

test("worktree.clone: the new worktree starts with the ignored files", async (t) => {
  const l = await lab(t, [{ calls: [["github", { op: "pr_checkout", pr: 7 }]] }, { say: "ok" }]);
  const origin = join(l.root, "origin.git");
  git(l.root, "init", "-q", "--bare", origin);
  git(l.src, "checkout", "-qb", "main");
  put(join(l.src, ".gitignore"), "build/\n.env\n");
  git(l.src, "add", "greet.txt", ".gitignore");
  git(l.src, "commit", "-qm", "one");
  git(l.src, "remote", "add", "origin", origin);
  git(l.src, "push", "-q", "origin", "main", "main:feature");
  put(join(l.src, "build", "out.bin"), "made");
  put(join(l.src, ".env"), "A=1\n");
  standIn(l, "gh", [
    ["pr view 7", { number: 7, headRefName: "feature", url: "https://github.com/o/r/pull/7" }],
  ]);
  config(l, { tools: { approvalMode: "yolo" }, worktree: { clone: true } });
  await l.pipe("go\n", "--web");
  assert.match(answers(l)[0], /ignored files were copied/);
  const tree = join(l.src, ".agent", "worktrees", "pr-7");
  assert.equal(readFileSync(join(tree, "build", "out.bin"), "utf8"), "made");
  assert.equal(readFileSync(join(tree, ".env"), "utf8"), "A=1\n");
});
