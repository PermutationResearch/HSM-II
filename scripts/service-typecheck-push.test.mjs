import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import {
  chmodSync,
  copyFileSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import test from "node:test";

const source = dirname(fileURLToPath(import.meta.url));
const check = process.env.HSM_SERVICE_TYPECHECK_PUSH ?? join(source, "check-before-push.sh");
const cleanEnv = Object.fromEntries(
  Object.entries(process.env).filter(
    ([key]) => !key.startsWith("GIT_") && key !== "NODE_TEST_CONTEXT",
  ),
);

function fixture(t, packages) {
  const root = mkdtempSync(join(tmpdir(), "service-typecheck-push-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const scripts = join(root, "scripts");
  const bin = join(root, "external-tools");
  const calls = join(root, "typechecks.jsonl");
  mkdirSync(scripts);
  mkdirSync(bin);
  copyFileSync(check, join(scripts, "check-before-push.sh"));
  copyFileSync(join(source, "check-format.mjs"), join(scripts, "check-format.mjs"));
  copyFileSync(join(source, "local-tool-path.sh"), join(scripts, "local-tool-path.sh"));
  for (const file of ["security-review.mjs", "security-review-evidence.json"])
    copyFileSync(join(source, file), join(scripts, file));
  // Unrelated gates are external fixtures; package scripts and Git are real.
  for (const path of [
    join(scripts, "check-before-commit.sh"),
    join(scripts, "service-tests.sh"),
    join(bin, "gitleaks"),
    join(bin, "fixture-python"),
  ]) {
    writeFileSync(path, "#!/bin/sh\nexit 0\n");
    chmodSync(path, 0o755);
  }
  writeFileSync(join(scripts, "security-review.mjs"), "");
  writeFileSync(join(root, ".gitignore"), "node_modules/\ntypechecks.jsonl\n");
  const env = {
    ...cleanEnv,
    PATH: `${bin}:${process.env.PATH}`,
    HSM_PUSH_BASE: "main",
    HSM_PUSH_COMMIT: "",
    HSM_META_HARNESS_PYTHON: join(bin, "fixture-python"),
    TYPECHECK_CALLS: calls,
  };
  const git = (...args) =>
    execFileSync(
      "git",
      [
        "-c",
        "user.name=Fixture",
        "-c",
        "user.email=fixture@example.test",
        "-c",
        "commit.gpgsign=false",
        ...args,
      ],
      { cwd: root, env, encoding: "utf8" },
    );
  git("init", "-q", "-b", "main");
  for (const [name, options] of Object.entries(packages)) {
    const directory = join(root, "services", name);
    mkdirSync(directory, { recursive: true });
    const manifest = {
      name,
      ...(options.manager ? { packageManager: options.manager } : {}),
      scripts: options.noScript
        ? {}
        : {
            pretypecheck: "node check.cjs pre",
            typecheck: "node check.cjs check --types node",
            posttypecheck: "node check.cjs post",
          },
    };
    writeFileSync(join(directory, "package.json"), JSON.stringify(manifest));
    writeFileSync(join(directory, "tsconfig.json"), "{}\n");
    for (const lock of options.locks ?? []) writeFileSync(join(directory, lock), "fixture lock\n");
    writeFileSync(
      join(directory, "check.cjs"),
      `const assert = require("node:assert/strict");
const fs = require("node:fs");
const args = process.argv.slice(2);
fs.appendFileSync(process.env.TYPECHECK_CALLS, JSON.stringify({ name: ${JSON.stringify(name)}, args, manager: process.env.npm_execpath }) + "\\n");
if (args[0] === "check") {
  assert.deepEqual(args.slice(1), ["--types", "node"]);
  process.exitCode = ${options.exit ?? 0};
}
`,
    );
    if (!options.missingDependencies) {
      const legacy = join(directory, "node_modules/typescript/bin");
      mkdirSync(legacy, { recursive: true });
      // The previous hardcoded checker passes despite bypassing package flags.
      writeFileSync(
        join(legacy, "tsc"),
        'require("node:fs").appendFileSync(process.env.TYPECHECK_CALLS, JSON.stringify({name:"legacy-tsc",args:process.argv.slice(2)})+"\\n");\n',
      );
    }
  }
  git("add", "--", ".gitignore", "scripts", "external-tools", "services");
  git("commit", "-qm", "baseline");
  git("switch", "-qc", "changed");
  for (const name of Object.keys(packages))
    writeFileSync(join(root, "services", name, "changed.ts"), "export const changed = true;\n");
  git("add", "--", "services");
  git("commit", "-qm", "touch service source");
  const result = spawnSync("sh", ["scripts/check-before-push.sh"], {
    cwd: root,
    env,
    encoding: "utf8",
  });
  assert.ifError(result.error);
  let recorded = [];
  try {
    recorded = readFileSync(calls, "utf8").trim().split("\n").filter(Boolean).map(JSON.parse);
  } catch (error) {
    if (error.code !== "ENOENT") throw error;
  }
  return { result, recorded };
}

test("pre-push preserves actual package checker flags and pre/post hooks with Bun and npm", (t) => {
  const { result, recorded } = fixture(t, {
    "a-bun": { manager: "bun@1.4.4", locks: ["bun.lock"] },
    "b-bun-only-lock": { locks: ["bun.lock"] },
    "c-npm-exception": { manager: "npm@11.19.1", locks: ["package-lock.json"] },
  });
  assert.equal(result.status, 0, result.stdout + result.stderr);
  assert.equal(
    recorded.length,
    9,
    "each real package must execute pre/typecheck/post, rather than a hardcoded compiler",
  );
  for (const [name, manager] of [
    ["a-bun", "bun"],
    ["b-bun-only-lock", "bun"],
    ["c-npm-exception", "npm"],
  ]) {
    const events = recorded.filter((entry) => entry.name === name);
    assert.deepEqual(
      events.map(({ args }) => args),
      [["pre"], ["check", "--types", "node"], ["post"]],
    );
    assert(
      events.every((entry) => entry.manager?.includes(manager)),
      `${name}: wrong package runner`,
    );
  }
});

test("a package checker failure remains red while later services still execute", (t) => {
  const { result, recorded } = fixture(t, {
    "a-failing": { manager: "bun@1.4.4", exit: 23 },
    "b-later": { locks: ["package-lock.json"] },
  });
  assert.equal(result.status, 1, result.stdout + result.stderr);
  assert.match(result.stderr, /23/);
  assert.deepEqual(
    recorded.filter(({ name }) => name === "a-failing").map(({ args }) => args[0]),
    ["pre", "check"],
  );
  assert.deepEqual(
    recorded.filter(({ name }) => name === "b-later").map(({ args }) => args[0]),
    ["pre", "check", "post"],
  );
});

test("missing dependencies fail before the package checker and do not suppress later services", (t) => {
  const { result, recorded } = fixture(t, {
    "a-missing": { manager: "bun@1.4.4", missingDependencies: true },
    "b-later": { manager: "bun@1.4.4" },
  });
  assert.equal(result.status, 1, result.stdout + result.stderr);
  assert.match(result.stderr, /a-missing has no node_modules.*bun install --cwd/);
  assert.deepEqual(
    recorded.map(({ name }) => name),
    ["b-later", "b-later", "b-later"],
  );
});

test("a missing package typecheck is a failure rather than an implicit compiler fallback", (t) => {
  const { result, recorded } = fixture(t, {
    "a-no-script": { noScript: true },
    "b-later": { manager: "bun@1.4.4" },
  });
  assert.equal(result.status, 1, result.stdout + result.stderr);
  assert.match(result.stderr, /package-owned typecheck script is required/);
  assert.deepEqual(
    recorded.map(({ name }) => name),
    ["b-later", "b-later", "b-later"],
  );
});
