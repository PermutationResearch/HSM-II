// Runs the real sandbox. Install it first: npm ci --ignore-scripts --prefix tools/srt
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { dirname, join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const root = dirname(dirname(fileURLToPath(import.meta.url)));
const run = (args, env = {}) =>
  spawnSync("bash", [join(root, "scripts/srt-run.sh"), ...args], {
    cwd: root,
    encoding: "utf8",
    env: { ...process.env, ...env },
  });

test("a missing sandbox stops the command instead of running it bare", () => {
  const result = run(["echo", "ran"], { HSM_SRT_BIN: "/nonexistent/srt" });
  assert.equal(result.status, 69, result.stderr);
  assert.equal(result.stdout, "");
});

test("arguments and the exit code pass through unchanged", () => {
  const result = run(["bash", "-c", 'printf "[%s]" "$@"; exit 7', "_", "a  b", "$HOME", "it's"]);
  assert.equal(result.stdout, "[a  b][$HOME][it's]", result.stderr);
  assert.equal(result.status, 7);
});

test("the checkout is writable; the home folder and the sandbox itself are not", () => {
  const inside = mkdtempSync(join(root, "srt-run-test-"));
  const outside = join(homedir(), `srt-run-test-${process.pid}`);
  try {
    assert.equal(run(["touch", join(inside, "ok")]).status, 0);
    assert.ok(existsSync(join(inside, "ok")));
    assert.notEqual(run(["touch", outside]).status, 0);
    assert.ok(!existsSync(outside));
    assert.notEqual(run(["touch", join(root, "tools/srt/package.json")]).status, 0);
  } finally {
    rmSync(inside, { recursive: true, force: true });
    rmSync(outside, { force: true });
  }
});

test("secrets in the environment and in credential files are hidden", () => {
  const home = mkdtempSync(join(root, "srt-run-home-"));
  try {
    writeFileSync(join(home, ".netrc"), "dummy-secret");
    const result = run(["bash", "-c", 'echo "[$DUMMY_API_KEY]"; cat ~/.netrc'], {
      HOME: home,
      DUMMY_API_KEY: "dummy-secret",
    });
    assert.match(result.stdout, /^\[\]$/m, result.stderr);
    assert.doesNotMatch(result.stdout, /dummy-secret/);
  } finally {
    rmSync(home, { recursive: true, force: true });
  }
});

test("env files in any folder of the checkout are hidden and protected, examples are not", () => {
  const folder = mkdtempSync(join(root, "srt-run-env-"));
  const secrets = [".env", ".env.local", ".env.production", ".envrc"];
  try {
    mkdirSync(join(folder, "deep"));
    for (const name of secrets) writeFileSync(join(folder, "deep", name), "dummy-secret");
    writeFileSync(join(folder, "deep/.env.example"), "example-text");
    for (const name of secrets) {
      const file = join(folder, "deep", name);
      assert.doesNotMatch(run(["cat", file]).stdout, /dummy-secret/, `${name} is readable`);
      run(["bash", "-c", 'echo changed > "$1"', "_", file]);
      assert.equal(readFileSync(file, "utf8"), "dummy-secret", `${name} is writable`);
    }
    assert.equal(run(["cat", join(folder, "deep/.env.example")]).stdout, "example-text");
    // Moving the folder out of the checkout must not uncover them.
    const moved = `/tmp/claude/srt-run-env-${process.pid}`;
    const move = 'mv "$1" "$2"; cat "$2/.env"; rm -rf "$2"';
    const result = run(["bash", "-c", move, "_", join(folder, "deep"), moved]);
    assert.doesNotMatch(result.stdout, /dummy-secret/, "a moved folder is readable");
  } finally {
    rmSync(folder, { recursive: true, force: true });
  }
});

test("a host outside the list is refused by the sandbox proxy", () => {
  const curl = [
    "curl",
    "-sS",
    "-m",
    "10",
    "-o",
    "/dev/null",
    "-w",
    "%{http_connect}",
    "https://example.com",
  ];
  assert.equal(run(curl).stdout, "403");
});
