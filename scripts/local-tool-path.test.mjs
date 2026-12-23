import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import {
  chmodSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  readdirSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import test from "node:test";

const helper =
  process.env.HSM_LOCAL_TOOL_PATH ??
  fileURLToPath(new URL("./local-tool-path.sh", import.meta.url));
const commit =
  process.env.HSM_CHECK_BEFORE_COMMIT ??
  fileURLToPath(new URL("./check-before-commit.sh", import.meta.url));
const push =
  process.env.HSM_CHECK_BEFORE_PUSH ??
  fileURLToPath(new URL("./check-before-push.sh", import.meta.url));
const cleanEnv = Object.fromEntries(
  Object.entries(process.env).filter(
    ([key]) => !key.startsWith("GIT_") && key !== "NODE_TEST_CONTEXT",
  ),
);

function fixture(t) {
  const root = mkdtempSync(join(tmpdir(), "hsm-local-tool-path-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const home = join(root, "home with spaces"),
    bin = join(root, "original-bin");
  mkdirSync(home);
  mkdirSync(bin);
  const tool = (directory, name, body = `printf '${name} fixture\\n'\n`) => {
    const path = join(directory, name);
    mkdirSync(dirname(path), { recursive: true });
    writeFileSync(path, `#!/bin/sh\n${body}`);
    chmodSync(path, 0o755);
    return path;
  };
  const run = (code, extra = {}) =>
    spawnSync("/bin/sh", ["-c", `. "$1"\n${code}`, "fixture", helper], {
      cwd: root,
      env: { ...cleanEnv, HOME: home, PATH: bin, ...extra },
      encoding: "utf8",
    });
  return { root, home, bin, tool, run };
}

function standardTools(bin, names) {
  for (const name of names) {
    const executable = execFileSync("/bin/sh", ["-c", 'command -v "$1"', "fixture", name], {
      env: { ...cleanEnv, PATH: "/usr/bin:/bin" },
      encoding: "utf8",
    }).trim();
    symlinkSync(executable, join(bin, name));
  }
}

for (const [directory, name] of [
  [".local/bin", "pre-commit"],
  [".bun/bin", "bun"],
]) {
  test(`a missing ${name} resolves an existing ${directory} installation`, (t) => {
    const f = fixture(t),
      path = f.tool(join(f.home, directory), name);
    const result = f.run(`hsm_local_tool_path ${name}\ncommand -v ${name}\n${name}`);
    assert.equal(result.status, 0, result.stderr);
    assert.equal(result.stdout, `${path}\n${name} fixture\n`);
  });
}

test("discovering another missing tool preserves executable precedence and adds no duplicate paths", (t) => {
  const f = fixture(t);
  f.tool(f.bin, "bun", "printf 'original Bun\\n'\n");
  f.tool(join(f.home, ".local/bin"), "bun", "printf 'shadow Bun\\n'\n");
  f.tool(join(f.home, ".local/bin"), "pre-commit");
  const result = f.run(
    'hsm_local_tool_path pre-commit bun\nhsm_local_tool_path pre-commit bun\nprintf "%s\\n" "$PATH"\nbun',
  );
  assert.equal(result.status, 0, result.stderr);
  assert.equal(result.stdout, `${f.bin}:${join(f.home, ".local/bin")}\noriginal Bun\n`);
});

test("already available required tools leave PATH unchanged", (t) => {
  const f = fixture(t);
  f.tool(f.bin, "bun");
  f.tool(join(f.home, ".bun/bin"), "bun");
  const result = f.run('hsm_local_tool_path bun\nprintf "%s" "$PATH"');
  assert.equal(result.status, 0, result.stderr);
  assert.equal(result.stdout, f.bin);
});

test("an absent installation remains a caller failure and creates no files", (t) => {
  const f = fixture(t);
  const result = f.run(
    'set -eu\nhsm_local_tool_path missing_tool\nprintf "%s\\n" "$PATH"\nmissing_tool',
  );
  assert.equal(result.status, 127, result.stderr);
  assert.equal(result.stdout, `${f.bin}\n`);
  assert.deepEqual(readdirSync(f.home), []);
});

test("empty HOME is safe under nounset and cannot turn a missing tool green", (t) => {
  const f = fixture(t);
  const result = f.run("set -eu\nhsm_local_tool_path bun\nbun", { HOME: "" });
  assert.equal(result.status, 127, result.stderr);
});

test("the commit wrapper discovers local pre-commit and preserves a real failing hook result", (t) => {
  const f = fixture(t);
  execFileSync("git", ["init", "-q"], { cwd: f.root, env: cleanEnv });
  writeFileSync(join(f.root, "fixture.md"), "fixture\n");
  const calls = join(f.root, "hook-calls");
  standardTools(f.bin, ["git", "dirname", "mktemp", "rm", "xargs", "cat", "grep"]);
  f.tool(
    join(f.home, ".local/bin"),
    "pre-commit",
    'printf "called\\n" >> "$HOOK_CALLS"\nprintf "intentional failing hook fixture\\n"\nexit 7\n',
  );
  const result = spawnSync("/bin/sh", [commit, "fixture.md"], {
    cwd: f.root,
    env: { ...cleanEnv, HOME: f.home, PATH: f.bin, HOOK_CALLS: calls },
    encoding: "utf8",
  });
  assert.equal(result.status, 1, result.stdout + result.stderr);
  assert.match(result.stdout, /intentional failing hook fixture/);
  assert.equal(readFileSync(calls, "utf8"), "called\n");
});

test("pre-push startup discovers Bun and preserves Git environment cleanup before a failing Git probe", (t) => {
  const f = fixture(t);
  f.tool(join(f.home, ".local/bin"), "bun");
  symlinkSync("/usr/bin/dirname", join(f.bin, "dirname"));
  f.tool(
    f.bin,
    "git",
    'printf "%s\\n%s\\n" "$(command -v bun)" "${GIT_DIR-unset}" > "$PROBE_FILE"\nprintf "intentional Git probe failure\\n" >&2\nexit 13\n',
  );
  const probe = join(f.root, "probe");
  const result = spawnSync("/bin/sh", [push], {
    cwd: f.root,
    env: {
      ...cleanEnv,
      HOME: f.home,
      PATH: f.bin,
      GIT_DIR: "hook environment fixture",
      PROBE_FILE: probe,
    },
    encoding: "utf8",
  });
  assert.equal(result.status, 1, result.stderr);
  assert.match(result.stderr, /intentional Git probe failure/);
  assert.equal(readFileSync(probe, "utf8"), `${join(f.home, ".local/bin/bun")}\nunset\n`);
});
