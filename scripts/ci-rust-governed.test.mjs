import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { copyFileSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import test from "node:test";
import { assertComplete } from "./ci-rust-governed.mjs";

const runner = fileURLToPath(new URL("./ci-rust-runner.sh", import.meta.url));

function directory(t) {
  const dir = mkdtempSync(join(tmpdir(), "rust-runner-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  return dir;
}

test("Cargo dispatches the hashed analytics binary with every libtest argument", (t) => {
  const dir = directory(t);
  const wrapper = join(dir, "ci-rust-runner.sh");
  copyFileSync(runner, wrapper);
  writeFileSync(
    join(dir, "ci-rust-governed.mjs"),
    "console.log(JSON.stringify(process.argv.slice(2)))",
  );
  const args = ["/target/debug/deps/governed_analytics_http-a7c2da34ab985100", "--include-ignored"];
  const result = spawnSync("bash", [wrapper, ...args], { encoding: "utf8" });
  assert.equal(result.status, 0, result.stderr);
  assert.deepEqual(JSON.parse(result.stdout), args);
});

test("workspace runner preserves unrelated commands, argv and failures", () => {
  const result = spawnSync(
    "bash",
    [runner, process.execPath, "-e", "console.log(process.argv[1]);process.exit(13)", "--", "a b"],
    { encoding: "utf8" },
  );
  assert.equal(result.status, 13, result.stderr);
  assert.equal(result.stdout, "a b\n");
});

test("standalone replay checks isolated Linux and macOS socket paths before reading metadata", (t) => {
  const dir = directory(t);
  const driver = fileURLToPath(
    new URL("./company-os-governed-analytics-http-driver.mjs", import.meta.url),
  );
  writeFileSync(join(dir, "executable.json"), "{}");
  const socket = "/tmp/cos-integration-pg-mY1Gcs/socket";
  for (const path of [
    socket,
    "/private" + socket,
    "/tmp/socket",
    socket + "/../other",
    "/var" + socket,
  ]) {
    const result = spawnSync(process.execPath, [driver, "run", dir], {
      encoding: "utf8",
      env: { HSM_INTEGRATION_DATABASE_KIND: "fresh", HSM_INTEGRATION_FIXTURE_PG_SOCKET: path },
    });
    assert.equal(result.status, 1, result.stderr);
    assert.match(
      result.stderr,
      path === socket || path === "/private" + socket
        ? /unexpected retained HTTP executable contract/
        : /isolated integration fixture socket/,
    );
  }
});

test("analytics runner requires one complete unfiltered libtest result per fixture", () => {
  const summary =
    "test result: ok. 51 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 4.6s";
  assertComplete(`running 51 tests\n${summary}\n`);
  for (const bad of [
    "",
    summary.replace("51 passed", "0 passed"),
    summary.replace("0 ignored", "1 ignored"),
    summary.replace("0 filtered", "1 filtered"),
    summary.replace("ok.", "FAILED."),
    `${summary}\n${summary}`,
  ]) {
    assert.throws(() => assertComplete(bad), /51/);
  }
});
