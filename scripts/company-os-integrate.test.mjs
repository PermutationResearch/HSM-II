import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import {
  chmodSync,
  existsSync,
  lstatSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  realpathSync,
  rmSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import test from "node:test";
import { acceptanceChecks } from "./company-os-integrate.mjs";

const cli = resolve(import.meta.dirname, "company-os-integrate.mjs");
function git(root, ...args) {
  return execFileSync("git", args, { cwd: root, encoding: "utf8" }).trim();
}
function fixture(t) {
  const root = mkdtempSync(join(tmpdir(), "cos-integration-test-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const source = join(root, "source");
  mkdirSync(source);
  git(source, "init", "-q");
  git(source, "config", "user.name", "Integration Test");
  git(source, "config", "user.email", "integration@example.invalid");
  mkdirSync(join(source, "migrations"));
  writeFileSync(
    join(source, "migrations/20260101000000__base.sql"),
    "CREATE TABLE item (id int PRIMARY KEY);\nINSERT INTO item VALUES (1);\n",
  );
  writeFileSync(join(source, "app.txt"), "base\n");
  git(source, "add", ".");
  git(source, "commit", "-qm", "base");
  const base = git(source, "rev-parse", "HEAD");
  const out = join(root, "candidate");
  const run = (...args) =>
    spawnSync(process.execPath, [cli, ...args], {
      cwd: source,
      encoding: "utf8",
      timeout: 120000,
    });
  return { root, source, base, out, run };
}
function commit(source, path, content) {
  writeFileSync(join(source, path), content);
  git(source, "add", path);
  git(source, "commit", "-qm", path);
  return git(source, "rev-parse", "HEAD");
}
function prepare(f, picks = []) {
  return f.run("prepare", "--base", f.base, ...picks.flatMap((p) => ["--pick", p]), "--out", f.out);
}
function ok(result) {
  assert.equal(result.status, 0, result.stderr || result.stdout);
}

test("prepare combines explicit commits while preserving source edits and index", (t) => {
  const f = fixture(t);
  const first = commit(f.source, "app.txt", "session one\n");
  const second = commit(
    f.source,
    "migrations/20260102000000__next.sql",
    "ALTER TABLE item ADD COLUMN title text DEFAULT 'kept';\n",
  );
  writeFileSync(join(f.source, "app.txt"), "another session staged this\n");
  git(f.source, "add", "app.txt");
  writeFileSync(join(f.source, "app.txt"), "another session is still editing\n");
  writeFileSync(join(f.source, "untracked.txt"), "preserve\n");
  const index = git(f.source, "write-tree");
  ok(prepare(f, [first, second]));
  assert.equal(readFileSync(join(f.out, "checkout/app.txt"), "utf8"), "session one\n");
  assert.ok(existsSync(join(f.out, "checkout/migrations/20260102000000__next.sql")));
  assert.equal(git(f.source, "write-tree"), index, "source staging must be untouched");
  assert.equal(
    readFileSync(join(f.source, "app.txt"), "utf8"),
    "another session is still editing\n",
  );
  assert.equal(readFileSync(join(f.source, "untracked.txt"), "utf8"), "preserve\n");
  const manifest = JSON.parse(readFileSync(join(f.out, "candidate.json")));
  assert.deepEqual(manifest.picks, [first, second]);
  assert.equal(manifest.base, f.base);
  assert.equal(manifest.status, "prepared");
});

test("prepare preserves conflicting candidates for resolution", (t) => {
  const f = fixture(t);
  const first = commit(f.source, "app.txt", "first\n");
  git(f.source, "checkout", "--detach", f.base);
  const conflicting = commit(f.source, "app.txt", "conflicting\n");
  const result = prepare(f, [first, conflicting]);
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /conflict|could not apply/i);
  assert.ok(existsSync(join(f.out, "checkout/app.txt")), "candidate must survive failure");
  assert.match(readFileSync(join(f.out, "checkout/app.txt"), "utf8"), /<<<<<<< /);
});

test("prepare can keep an independent Git database separate from the candidate checkout", (t) => {
  const f = fixture(t);
  const pick = commit(f.source, "app.txt", "owned change\n");
  const metadata = join(f.root, "private-git");
  writeFileSync(join(f.source, "app.txt"), "preserve uncommitted source\n");
  const index = git(f.source, "write-tree");
  ok(f.run("prepare", "--base", f.base, "--pick", pick, "--out", f.out, "--git-dir", metadata));
  const checkout = join(f.out, "checkout");
  assert.ok(lstatSync(join(checkout, ".git")).isFile(), "Git owns the separate-directory pointer");
  assert.equal(git(checkout, "rev-parse", "--absolute-git-dir"), realpathSync(metadata));
  assert.equal(readFileSync(join(checkout, "app.txt"), "utf8"), "owned change\n");
  assert.equal(readFileSync(join(f.source, "app.txt"), "utf8"), "preserve uncommitted source\n");
  assert.equal(git(f.source, "write-tree"), index);
  const object = f.base.slice(0, 2) + "/" + f.base.slice(2);
  const before = statSync(join(f.source, ".git/objects", object));
  const after = statSync(join(metadata, "objects", object));
  assert.notEqual(
    `${before.dev}:${before.ino}`,
    `${after.dev}:${after.ino}`,
    "candidate history must not hardlink source objects",
  );
  assert.equal(
    JSON.parse(readFileSync(join(f.out, "candidate.json"))).git_directory,
    realpathSync(metadata),
  );
});

test("prepare refuses existing or source-contained separate Git directories", (t) => {
  const f = fixture(t);
  const metadata = join(f.root, "existing-git");
  mkdirSync(metadata);
  writeFileSync(join(metadata, "keep"), "preserve");
  const existing = f.run("prepare", "--base", f.base, "--out", f.out, "--git-dir", metadata);
  assert.notEqual(existing.status, 0);
  assert.match(existing.stderr, /Git directory already exists/);
  assert.equal(readFileSync(join(metadata, "keep"), "utf8"), "preserve");
  const nested = join(f.source, "do-not-create");
  const inside = f.run("prepare", "--base", f.base, "--out", f.out, "--git-dir", nested);
  assert.notEqual(inside.status, 0);
  assert.match(inside.stderr, /Git directory must be outside the source checkout/);
  assert.equal(existsSync(nested), false);
});

test("prepare honors an explicit bounded Git wait for slow candidate checkouts", (t) => {
  const f = fixture(t);
  const realGit = execFileSync("/usr/bin/which", ["git"], { encoding: "utf8" }).trim();
  const bin = join(f.root, "bin");
  mkdirSync(bin);
  const wrapper = join(bin, "git");
  writeFileSync(
    wrapper,
    `#!/bin/sh\nif [ "$1" = checkout ]; then /bin/sleep 2; fi\nexec '${realGit.replaceAll("'", "'\\''")}' "$@"\n`,
  );
  chmodSync(wrapper, 0o700);
  const run = (timeout, out) =>
    spawnSync(process.execPath, [cli, "prepare", "--base", f.base, "--out", out], {
      cwd: f.source,
      encoding: "utf8",
      timeout: 20000,
      env: {
        ...process.env,
        PATH: `${bin}:${process.env.PATH}`,
        HSM_INTEGRATION_GIT_TIMEOUT_MS: timeout,
      },
    });
  const short = run("1000", f.out);
  assert.notEqual(short.status, 0, "the explicit Git deadline must be honored");
  assert.match(short.stderr, /ETIMEDOUT/);
  assert.equal(JSON.parse(readFileSync(join(f.out, "candidate.json"))).status, "blocked");
  const longer = join(f.root, "longer");
  ok(run("5000", longer));
  assert.equal(JSON.parse(readFileSync(join(longer, "candidate.json"))).status, "prepared");
  const invalid = run("0", join(f.root, "invalid"));
  assert.notEqual(invalid.status, 0, "zero cannot silently disable Git timeouts");
  assert.match(invalid.stderr, /HSM_INTEGRATION_GIT_TIMEOUT_MS/);
});

test("prepare refuses to overwrite an existing output directory", (t) => {
  const f = fixture(t);
  mkdirSync(f.out);
  writeFileSync(join(f.out, "keep"), "important");
  const result = prepare(f);
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /output already exists/i);
  assert.equal(readFileSync(join(f.out, "keep"), "utf8"), "important");
});

test("prepare rejects rewriting a baseline migration", (t) => {
  const f = fixture(t);
  const pick = commit(f.source, "migrations/20260101000000__base.sql", "SELECT 1;\n");
  const result = prepare(f, [pick]);
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /baseline migration.*changed/i);
});

test("prepare rejects duplicate numeric migration versions", (t) => {
  const f = fixture(t);
  const pick = commit(f.source, "migrations/020260101000000__collision.sql", "SELECT 1;\n");
  const result = prepare(f, [pick]);
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /duplicate migration version/i);
});

test("prepare rejects migrations inserted before the baseline head", (t) => {
  const f = fixture(t);
  const pick = commit(f.source, "migrations/20251201000000__late.sql", "SELECT 1;\n");
  const result = prepare(f, [pick]);
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /must be newer/i);
});

test("verify refuses candidate drift before starting PostgreSQL", (t) => {
  const f = fixture(t);
  ok(prepare(f));
  writeFileSync(join(f.out, "checkout/app.txt"), "drift\n");
  const result = f.run("verify", "--candidate", f.out, "--schema-only");
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /candidate.*changed|unstaged/i);
});

test("full verification requires both build and runtime acceptance checks", (t) => {
  const f = fixture(t);
  ok(prepare(f));
  const result = f.run("verify", "--candidate", f.out);
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /build.*runtime.*checks/i);
});

test("acceptance deadlines are explicit and bounded", (t) => {
  const root = mkdtempSync(join(tmpdir(), "cos-acceptance-deadline-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const path = join(root, "checks.json");
  const checks = [
    { name: "build", kind: "build", argv: [process.execPath, "-e", "0"], timeout_ms: 1800000 },
    { name: "runtime", kind: "runtime", argv: [process.execPath, "-e", "0"] },
  ];
  writeFileSync(path, JSON.stringify({ checks }));
  assert.equal(acceptanceChecks({ checks: path })[0].timeout_ms, 1800000);
  for (const timeout of [0, -1, 3600001, 1.5, null, "1800000"]) {
    checks[0].timeout_ms = timeout;
    writeFileSync(path, JSON.stringify({ checks }));
    assert.throws(
      () => acceptanceChecks({ checks: path }),
      /timeout_ms/,
      `unsafe deadline ${timeout}`,
    );
  }
});

test("doctor reports unpublished migration files without claiming a live DB probe", (t) => {
  const f = fixture(t);
  writeFileSync(join(f.source, "migrations/20260102000000__draft.sql"), "SELECT 1;\n");
  const result = f.run("doctor");
  ok(result);
  const report = JSON.parse(result.stdout);
  assert.equal(report.database_checked, false);
  assert.equal(report.changed_paths, 1);
  assert.equal(report.migrations.untracked.length, 1);
  assert.equal(report.published_ref, null, "no cached remote means publication is unknown");
});

const pgBin = process.env.HSM_TEST_PG_BIN ?? "/opt/homebrew/opt/postgresql@16/bin";
function databaseFixture(f) {
  const dir = join(f.source, "infrastructure/docker/postgres-init");
  mkdirSync(dir, { recursive: true });
  // External role bootstrap is a real fixture cluster, never a mocked DB.
  writeFileSync(
    join(dir, "10-company-os-roles.sh"),
    `set -eu
psql "$COMPANY_OS_SUPERUSER_URL" -X -v ON_ERROR_STOP=1 -v runtime_pw="$COMPANY_OS_RUNTIME_PASSWORD" <<'SQL'
DO $$ BEGIN
IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname='hsm_company_migration_owner') THEN
CREATE ROLE hsm_company_migration_owner NOLOGIN;
CREATE ROLE hsm_vcs_ledger_owner NOLOGIN;
CREATE ROLE hsm_review_ledger_owner NOLOGIN;
CREATE ROLE hsm_company_runtime NOLOGIN;
CREATE ROLE company_migration_login LOGIN NOINHERIT;
CREATE ROLE company_runtime_login LOGIN NOINHERIT;
GRANT hsm_company_migration_owner TO company_migration_login;
GRANT hsm_company_runtime TO company_runtime_login;
END IF; END $$;
SELECT format('ALTER ROLE company_runtime_login PASSWORD %L', :'runtime_pw')
\\gexec
SQL
`,
  );
  git(f.source, "add", "infrastructure");
  git(f.source, "commit", "-qm", "role bootstrap");
  f.base = git(f.source, "rev-parse", "HEAD");
}

test(
  "temporary PostgreSQL verifies fresh and upgrade paths with preserved rows",
  {
    skip: !existsSync(join(pgBin, "initdb")),
  },
  (t) => {
    const f = fixture(t);
    databaseFixture(f);
    const pick = commit(
      f.source,
      "migrations/20260102000000__next.sql",
      "ALTER TABLE item ADD COLUMN title text DEFAULT 'kept';\nGRANT SELECT ON item TO hsm_company_runtime;\n",
    );
    ok(prepare(f, [pick]));
    const checks = join(f.root, "checks.json");
    writeFileSync(
      checks,
      JSON.stringify({
        checks: [
          {
            name: "fixture build",
            kind: "build",
            argv: [
              process.execPath,
              "-e",
              "require('node:assert').equal(require('node:fs').readFileSync('app.txt','utf8'),'base\\n')",
            ],
          },
          {
            name: "row survives upgrade through runtime role",
            kind: "runtime",
            argv: [
              process.execPath,
              "-e",
              "const {execFileSync}=require('node:child_process'); const result=execFileSync('psql',[process.env.HSM_COMPANY_OS_DATABASE_URL,'-XAt','-v','ON_ERROR_STOP=1','-c',\"SET ROLE hsm_company_runtime; SELECT id || ':' || title FROM item;\"],{encoding:'utf8'}); const assert=require('node:assert'); assert.match(result,/1:kept/); assert.equal(process.env.UNRELATED_SECRET,undefined); assert.match(process.env.HSM_CONSOLE_URL,/^http:\\/\\/127\\.0\\.0\\.1:2[0-9]{4}$/); assert.match(process.env.HSM_COMPANY_CONSOLE_URL,/^http:\\/\\/127\\.0\\.0\\.1:3[0-9]{4}$/);",
            ],
          },
        ],
      }),
    );
    const result = spawnSync(
      process.execPath,
      [cli, "verify", "--candidate", f.out, "--checks", checks],
      {
        cwd: f.source,
        encoding: "utf8",
        timeout: 120000,
        env: {
          ...process.env,
          HSM_TEST_PG_BIN: pgBin,
          UNRELATED_SECRET: "must-not-leak",
          HSM_COMPANY_OS_DATABASE_URL: "postgres://operating.invalid/production",
        },
      },
    );
    ok(result);
    const receipt = JSON.parse(readFileSync(join(f.out, "verification.json")));
    assert.equal(receipt.status, "integration_verified");
    assert.equal(receipt.production_promoted, false);
    assert.ok(
      receipt.gates.some((gate) => gate.name === "fresh migrations" && gate.status === "passed"),
    );
    assert.ok(
      receipt.gates.some((gate) => gate.name === "upgrade migrations" && gate.status === "passed"),
    );
    assert.ok(
      receipt.gates.some(
        (gate) => gate.name === "temporary cluster cleanup" && gate.status === "passed",
      ),
    );
  },
);

test(
  "a failing migration records failure and still stops its temporary cluster",
  {
    skip: !existsSync(join(pgBin, "initdb")),
  },
  (t) => {
    const f = fixture(t);
    databaseFixture(f);
    const pick = commit(
      f.source,
      "migrations/20260102000000__bad.sql",
      "SELECT definitely_missing_column FROM item;\n",
    );
    ok(prepare(f, [pick]));
    const result = f.run("verify", "--candidate", f.out, "--schema-only");
    assert.notEqual(result.status, 0);
    assert.match(result.stderr, /definitely_missing_column/);
    const receipt = JSON.parse(readFileSync(join(f.out, "verification.json")));
    assert.equal(receipt.status, "failed");
    assert.ok(receipt.gates.some((gate) => gate.status === "failed"));
    assert.ok(
      receipt.gates.some(
        (gate) => gate.name === "temporary cluster cleanup" && gate.status === "passed",
      ),
    );
  },
);

test(
  "an expired acceptance deadline fails and cleans up its private cluster",
  {
    skip: !existsSync(join(pgBin, "initdb")),
  },
  (t) => {
    const f = fixture(t);
    databaseFixture(f);
    ok(prepare(f));
    const checks = join(f.root, "checks.json");
    writeFileSync(
      checks,
      JSON.stringify({
        checks: [
          {
            name: "deliberately slow build",
            kind: "build",
            timeout_ms: 1000,
            argv: [process.execPath, "-e", "setTimeout(() => process.exit(0), 3000)"],
          },
          { name: "runtime", kind: "runtime", argv: [process.execPath, "-e", "0"] },
        ],
      }),
    );
    const result = f.run("verify", "--candidate", f.out, "--checks", checks);
    assert.notEqual(result.status, 0, "an expired deadline must refuse integration success");
    assert.match(result.stderr, /deliberately slow build failed/);
    const receipt = JSON.parse(readFileSync(join(f.out, "verification.json")));
    assert.equal(receipt.status, "failed");
    assert.ok(
      receipt.gates.some(
        (gate) => gate.name.includes("deliberately slow build") && gate.status === "failed",
      ),
    );
    assert.ok(
      receipt.gates.some(
        (gate) => gate.name === "temporary cluster cleanup" && gate.status === "passed",
      ),
    );
  },
);

test("verify refuses a candidate already owned by another verification", (t) => {
  const f = fixture(t);
  ok(prepare(f));
  mkdirSync(join(f.out, "verification.lock"));
  const result = f.run("verify", "--candidate", f.out, "--schema-only");
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /verification.*locked|verification.*in progress/i);
  assert.equal(
    existsSync(join(f.out, "verification.json")),
    false,
    "another run must not overwrite the receipt",
  );
});

test("doctor correctly counts an unstaged tracked file as its first status entry", (t) => {
  const f = fixture(t);
  writeFileSync(join(f.source, "app.txt"), "unstaged\n");
  const result = f.run("doctor");
  ok(result);
  const report = JSON.parse(result.stdout);
  assert.equal(report.changed_paths, 1);
  assert.deepEqual(report.changed[0], { status: " M", path: "app.txt" });
});
