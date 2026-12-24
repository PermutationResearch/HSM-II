import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { chmodSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

const script = fileURLToPath(new URL("./test-database-template.sh", import.meta.url));

/** Runs the script with a stand-in for psql that reports this many tables. */
function run(t, tables) {
  const dir = mkdtempSync(join(tmpdir(), "test-database-template-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const psql = join(dir, "psql");
  const log = join(dir, "log");
  writeFileSync(
    psql,
    `#!/bin/sh
sql=$(cat)
printf '%s\\n%s\\n' "$*" "$sql" >> "${log}"
case "$sql" in
  *"SELECT datname"*) echo company ;;
  *pg_class*) echo ${tables} ;;
esac
`,
  );
  chmodSync(psql, 0o755);
  const result = spawnSync("bash", [script], {
    encoding: "utf8",
    env: {
      ...process.env,
      PSQL: psql,
      DATABASE_URL: "postgres://u@db.invalid:1/company?host=/run",
    },
  });
  return { ...result, log: readFileSync(log, "utf8") };
}

test("a server that holds tables is left alone", (t) => {
  const result = run(t, 1);
  assert.equal(result.status, 1);
  assert.match(result.stderr, /database 'company' holds tables/);
  assert.doesNotMatch(result.log, /DROP|CREATE|ALTER/);
});

test("an empty server gets the migrated template", (t) => {
  const result = run(t, 0);
  assert.equal(result.status, 0, result.stderr);
  assert.match(result.log, /postgres:\/\/u@db\.invalid:1\/_sqlx_test_template\?host=\/run/);
  assert.match(result.log, /ALTER DATABASE _sqlx_test_template RENAME TO template1/);
});
