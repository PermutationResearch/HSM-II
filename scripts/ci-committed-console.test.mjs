import { test } from "node:test";
import assert from "node:assert/strict";
import { spawnSync, execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { readFileSync, writeFileSync, mkdtempSync, mkdirSync, rmSync } from "node:fs";
import { join } from "node:path";
import { tmpdir } from "node:os";
const source = readFileSync(
  new URL("../.github/workflows/committed-tree-compiles.yml", import.meta.url),
);
const { jobs } = JSON.parse(
  execFileSync(
    "bun",
    [
      "-e",
      'console.log(JSON.stringify(Bun.YAML.parse(require("node:fs").readFileSync(0,"utf8"))))',
    ],
    { input: source },
  ),
);
const producer = jobs["committed-tree-compiles"],
  consumer = jobs["committed-tree-starts"];
test("startup receives the linked console only from its own compile job", () => {
  const upload = producer.steps.find((s) => s.uses?.startsWith("actions/upload-artifact@"));
  const download = consumer.steps.find((s) => s.uses?.startsWith("actions/download-artifact@"));
  assert.ok(upload && download);
  assert.equal(consumer.needs, "committed-tree-compiles");
  assert.equal(upload.with.name, download.with.name);
  for (const key of ["github.sha", "github.run_id", "github.run_attempt"])
    assert.ok(upload.with.name.includes(key));
  assert.equal(download.with["run-id"], undefined);
  assert.equal(upload.with["if-no-files-found"], "error");
  assert.ok(
    producer.steps.find((s) => s.run?.includes("check-committed-tree-compiles.sh")).env
      .HSM_LINK_COMMITTED_CONSOLE,
  );
  assert.equal(consumer.steps.at(-1).run, "./scripts/check-committed-tree-starts.sh HEAD");
});
test("only the producer digest and revision can authorize the downloaded executable", (t) => {
  const check = consumer.steps.find((s) => s.name === "Verify committed console");
  assert.ok(check);
  const cwd = mkdtempSync(join(tmpdir(), "hsm-console-ci-"));
  t.after(() => rmSync(cwd, { force: true, recursive: true }));
  const executable = join(cwd, "hsm_console");
  writeFileSync(executable, "#!/bin/sh\necho ready\n");
  const digest = createHash("sha256").update(readFileSync(executable)).digest("hex");
  function verify(sha, digest) {
    return spawnSync("bash", ["-eo", "pipefail", "-c", check.run], {
      cwd,
      env: { ...process.env, GITHUB_SHA: "a".repeat(40), REVISION: sha, DIGEST: digest },
      encoding: "utf8",
    });
  }
  const rev = "a".repeat(40);
  assert.notEqual(verify("b".repeat(40), digest).status, 0);
  assert.notEqual(verify(rev, "").status, 0);
  const valid = verify(rev, digest);
  assert.equal(valid.status, 0, valid.stderr);
  assert.equal(execFileSync(executable, { encoding: "utf8" }).trim(), "ready");
  writeFileSync(executable, "changed");
  assert.notEqual(verify(rev, digest).status, 0);
});

test("the startup runner can read migrations through the path embedded by rustc", (t) => {
  const helper = new URL("./ci-committed-source.sh", import.meta.url).pathname;
  const env = { ...process.env, GITHUB_RUN_ID: String(process.pid), GITHUB_RUN_ATTEMPT: "7" };
  const allocate = () => execFileSync("bash", [helper], { env, encoding: "utf8" }).trim();
  const path = allocate();
  assert.equal(path, "/tmp/hsm-committed-" + process.pid + "-7");
  t.after(() => rmSync(path, { recursive: true, force: true }));
  assert.notEqual(spawnSync("bash", [helper], { env }).status, 0);
  const fixture = mkdtempSync(join(tmpdir(), "ci-migration-path-"));
  t.after(() => rmSync(fixture, { recursive: true, force: true }));
  writeFileSync(
    join(fixture, "probe.rs"),
    'fn main(){assert!(std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../migrations/check.sql")).exists());}',
  );
  const binary = join(fixture, "probe");
  const create = (dir) => {
    mkdirSync(join(dir, "crates/company-os-core"), { recursive: true });
    mkdirSync(join(dir, "migrations"));
    writeFileSync(join(dir, "migrations/check.sql"), "SELECT 1");
  };
  create(path);
  execFileSync("rustc", [join(fixture, "probe.rs"), "-o", binary], {
    env: { ...env, CARGO_MANIFEST_DIR: path + "/crates/company-os-core" },
  });
  rmSync(path, { recursive: true });
  assert.notEqual(spawnSync(binary).status, 0);
  const restored = allocate();
  assert.equal(restored, path);
  create(restored);
  execFileSync(binary);
});
