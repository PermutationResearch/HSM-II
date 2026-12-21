import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const reviewer = fileURLToPath(new URL("./security-review.mjs", import.meta.url));

function fixture(t) {
  const cwd = mkdtempSync(join(tmpdir(), "hsm-review-"));
  t.after(() => rmSync(cwd, { recursive: true, force: true }));
  const git = (...args) => execFileSync("git", args, { cwd, encoding: "utf8" }).trim();
  git("init", "-q");
  function snapshot(files, parent) {
    for (const [path, text] of Object.entries(files)) {
      mkdirSync(dirname(join(cwd, path)), { recursive: true });
      writeFileSync(join(cwd, path), text);
    }
    git("add", ".");
    return git(
      "-c",
      "user.name=Fixture",
      "-c",
      "user.email=test@example.invalid",
      "commit-tree",
      git("write-tree"),
      "-m",
      "fixture",
      ...(parent ? ["-p", parent] : []),
    );
  }
  function review(base, head, evidence) {
    let script = reviewer;
    if (evidence) {
      // Exercise a packaged reviewer against synthetic Git history.
      script = join(cwd, "security-review.mjs");
      writeFileSync(script, readFileSync(reviewer));
      writeFileSync(join(cwd, "security-review-evidence.json"), JSON.stringify(evidence));
    }
    const summary = join(cwd, "summary");
    const output = join(cwd, "output");
    writeFileSync(summary, "");
    writeFileSync(output, "");
    const result = spawnSync(process.execPath, [script, base, head], {
      cwd,
      encoding: "utf8",
      env: {
        ...process.env,
        GITHUB_ACTIONS: "true",
        GITHUB_STEP_SUMMARY: summary,
        GITHUB_OUTPUT: output,
      },
    });
    assert.ifError(result.error);
    return {
      ...result,
      summary: readFileSync(summary, "utf8"),
      output: readFileSync(output, "utf8"),
    };
  }
  const blob = (revision, file) => git("rev-parse", revision + ":" + file);
  return { snapshot, review, blob };
}

test("reviews only the PR side of a diverged branch and locates separate hunks", (t) => {
  const { snapshot, review } = fixture(t);
  const file = "web/file with spaces.ts";
  const before = "el.innerHTML = old;\n" + "// unchanged\n".repeat(12);
  const root = snapshot({ [file]: before });
  const base = snapshot({ [file]: "" }, root);
  const head = snapshot({ [file]: "eval(input);\n" + before + "el.innerHTML = html;\n" }, root);
  const run = review(base, head);
  assert.equal(run.status, 0, run.stderr);
  assert.match(run.stdout, /::warning file=web\/file with spaces.ts,line=1.*dynamic-code/);
  assert.match(run.stdout, /line=15.*raw-html/);
  assert.equal(run.stdout.match(/::warning/g)?.length, 2);
});

test("blocks credentials without echoing the matched line to any report", (t) => {
  const { snapshot, review } = fixture(t);
  const base = snapshot({});
  const token = "ghp_" + "x".repeat(36);
  const head = snapshot({ "config/a,b%.env": "TOKEN=" + token }, base);
  const run = review(base, head);
  assert.equal(run.status, 1, run.stderr);
  assert.match(run.stdout, /::error file=config\/a%2Cb%25.env,line=1/);
  assert.match(run.summary, /credential/);
  assert.equal(JSON.parse(run.output.split("\n")[0].slice("report=".length)), run.summary);
  assert.ok(![run.stdout, run.stderr, run.summary, run.output].join("").includes(token));
});

test("warns on removed Company OS guards and new SQL, TLS, shell and workflow risks", (t) => {
  const { snapshot, review } = fixture(t);
  const file = "src/company_os/example.rs";
  const base = snapshot({ [file]: "require_governed_principal_tx(tx).await?;\nwrite();\n" });
  const head = snapshot(
    {
      [file]: 'write();\nlet query = format!("SELECT * FROM t WHERE id = {}", id);\n',
      "client.py": "requests.get(url, verify=False)\nsubprocess.run(s, shell=True)\n",
      ".github/workflows/demo.yml": "on:\n  pull_request_target:\n",
    },
    base,
  );
  const run = review(base, head);
  assert.equal(run.status, 0, run.stderr);
  for (const rule of [
    "removed-guard",
    "dynamic-sql",
    "tls-verification",
    "shell-command",
    "privileged-pr",
  ]) {
    assert.ok(run.summary.includes(rule), rule);
  }
});

test("ignores generated code, safe bindings, comments and deleted secrets", (t) => {
  const { snapshot, review } = fixture(t);
  const base = snapshot({ "key.pem": "-----BEGIN " + "PRIVATE KEY-----\n" });
  const head = snapshot(
    {
      "key.pem": "",
      "target/debug/build.ts": "eval(data);",
      "service.rs": 'sqlx::query("SELECT * FROM t WHERE id = $1").bind(id);',
      "app.ts": "// eval(input);\nnode.textContent = value;",
    },
    base,
  );
  const run = review(base, head);
  assert.equal(run.status, 0, run.stderr);
  assert.doesNotMatch(run.stdout, /::(error|warning)/);
  assert.match(run.summary, /0 errors.*0 warnings/);
});

test("an unavailable base fails the check without publishing a clean report", (t) => {
  const { snapshot, review } = fixture(t);
  const run = review("missing-ref", snapshot({}));
  assert.equal(run.status, 2);
  assert.match(run.stderr, /diff/i);
  assert.equal(run.output, "");
});

test("a JavaScript object after a parameterized query is not SQL interpolation", (t) => {
  const { snapshot, review } = fixture(t);
  const base = snapshot({});
  const head = snapshot(
    {
      "db.js":
        "db.prepare('SELECT name FROM t WHERE id=?').all(id).map(row => ({ name: row.name }));",
    },
    base,
  );
  const run = review(base, head);
  assert.equal(run.status, 0, run.stderr);
  assert.doesNotMatch(run.summary, /dynamic-sql/);
});

test("example tokens in test files are redacted warnings, not blockers", (t) => {
  const { snapshot, review } = fixture(t);
  const base = snapshot({});
  const token = "sk-ant-" + "example-".repeat(6) + "123";
  const head = snapshot({ "web/tests/example.test.mjs": "const key='" + token + "';" }, base);
  const run = review(base, head);
  assert.equal(run.status, 0, run.stderr);
  assert.match(run.summary, /warning · credential/);
  assert.ok(!run.summary.includes(token));
});

test("only literal SQL filter choices are safe, including when another value is on the line", (t) => {
  const { snapshot, review } = fixture(t);
  const base = snapshot({});
  const head = snapshot(
    {
      "queries.js": [
        "db.prepare(`SELECT * FROM items ${kind ? 'WHERE kind=?' : ''} ORDER BY id`).all(kind);",
        "db.prepare(`SELECT * FROM items ${kind ? filter : ''}`);",
        "db.prepare(`SELECT * FROM ${table} ${kind ? 'WHERE kind=?' : ''}`);",
        "db.prepare(`SELECT * FROM items ${kind ? 'WHERE kind=?' : ''}`); db.prepare(`SELECT ${column} FROM x`);",
        "db.exec(`ALTER TABLE items ADD COLUMN ${name}`);",
      ].join("\n"),
    },
    base,
  );
  const run = review(base, head);
  assert.equal(run.status, 0, run.stderr);
  assert.deepEqual(
    [...run.stdout.matchAll(/line=(\d+),title=dynamic-sql/g)].map((m) => m[1]),
    ["2", "3", "4", "5"],
  );
  assert.match(run.stdout, /line=5,title=shell-command/);
});

test("React prop comparisons are not assignments, including in bundles", (t) => {
  const { snapshot, review } = fixture(t);
  const base = snapshot({});
  const head = snapshot(
    {
      "runtime.bundle.js":
        "if (props.dangerouslySetInnerHTML == null) return;\nnode.innerHTML = input;",
      "view.tsx": "<div dangerouslySetInnerHTML={{__html: content}} />",
    },
    base,
  );
  const run = review(base, head);
  assert.equal(run.status, 0, run.stderr);
  assert.doesNotMatch(run.stdout, /file=runtime.bundle.js,line=1/);
  assert.match(run.stdout, /file=runtime.bundle.js,line=2,title=raw-html/);
  assert.match(run.stdout, /file=view.tsx,line=1,title=raw-html/);
});

test("an example cannot hide a second blocking credential on the same line", (t) => {
  const { snapshot, review } = fixture(t);
  const base = snapshot({});
  const example = "sk-ant-" + "example-".repeat(6) + "123";
  const other = "ghp_" + "z".repeat(36);
  const head = snapshot({ "tests/example.js": [example, other].join(" ") }, base);
  const run = review(base, head);
  assert.equal(run.status, 1, run.stderr);
  assert.match(run.stdout, /::error .*title=credential/);
  for (const value of [example, other])
    assert.ok(!(run.stdout + run.summary + run.output).includes(value));
});

test("a review applies only to its exact committed file, path, rule and line", (t) => {
  const { snapshot, review, blob } = fixture(t);
  const file = "app.js";
  const source =
    "const label = 'Local';\nnode.innerHTML = label; eval(text);\nother.innerHTML = label;";
  const base = snapshot({});
  const head = snapshot({ [file]: source, "copy.js": source }, base);
  const evidence = [
    { file, blob: blob(head, file), lines: { "raw-html": [2] }, reason: "Fixed label" },
  ];
  const changed = snapshot({ [file]: source.replace("'Local'", "externalLabel") }, head);
  const first = review(base, head, evidence);
  assert.equal(first.status, 0, first.stderr);
  assert.doesNotMatch(first.stdout, /app.js,line=2,title=raw-html/);
  assert.match(first.stdout, /app.js,line=2,title=dynamic-code/);
  assert.match(first.stdout, /app.js,line=3,title=raw-html/);
  assert.match(first.stdout, /copy.js,line=2,title=raw-html/);
  assert.match(review(base, changed, evidence).stdout, /app.js,line=2,title=raw-html/);
  assert.match(review(head, changed, evidence).summary, /review-context/);
});

test("authorization review depends on the deleted code and the replacement helper", (t) => {
  const { snapshot, review, blob } = fixture(t);
  const file = "src/company_os/example.rs",
    helper = "src/company_os/check.rs";
  const guard = "require_governed_principal_tx(tx).await?;\n";
  const base = snapshot({ [file]: guard + "write();\n" });
  const head = snapshot({ [file]: "check(tx).await?;\nwrite();\n", [helper]: guard }, base);
  const evidence = [
    {
      file,
      blob: blob(head, file),
      before: blob(base, file),
      lines: { "removed-guard": [1] },
      requires: [{ path: helper, oid: blob(head, helper) }],
      reason: "Guard extracted",
    },
  ];
  const changed = snapshot({ [helper]: "return Ok(());\n" }, head);
  const first = review(base, head, evidence);
  assert.equal(first.status, 0, first.stderr);
  assert.match(first.summary, /0 errors, 0 warnings/);
  assert.match(first.summary, /1 match covered/);
  assert.match(review(base, changed, evidence).summary, /removed-guard/);
  assert.match(review(head, changed, evidence).summary, /review-context/);
  assert.match(
    review(base, head, [{ ...evidence[0], before: blob(head, file) }]).summary,
    /removed-guard/,
  );
});

test("a guard removed in the final hunk still needs review", (t) => {
  const { snapshot, review } = fixture(t);
  const file = "src/company_os/example.rs";
  const base = snapshot({ [file]: "require_governed_principal_tx(tx).await?;\nwrite();\n" });
  const head = snapshot({ [file]: "write();\n" }, base);
  assert.match(review(base, head).summary, /removed-guard/);
});

test("reviewed evidence can never dismiss a blocking credential", (t) => {
  const { snapshot, review, blob } = fixture(t);
  const file = "keys.env";
  const base = snapshot({});
  const head = snapshot({ [file]: "TOKEN=ghp_" + "y".repeat(36) }, base);
  const run = review(base, head, [
    { file, blob: blob(head, file), lines: { credential: [1] }, reason: "test" },
  ]);
  assert.equal(run.status, 1, run.stderr);
  assert.match(run.stdout, /::error .*title=credential/);
});
