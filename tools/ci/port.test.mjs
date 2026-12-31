import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { existsSync, readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";
import test from "node:test";
import { tools } from "./regressions.mjs";

const read = (path) => readFileSync(join(tools, path), "utf8");
const packages = readdirSync(tools).filter((dir) => existsSync(join(tools, dir, "package.blood")));

// The agent and Blood Terminal share the newer toolchain; every other tool shares the older one.
test("Blood packages, lockfiles and Terminal build resolve their group's toolchain", () => {
  const newer = {
    version: read("term/workspace.blood").match(/toolchain:\s*"([^"]+)"/)[1],
    commit: read("term/build.sh").match(/^commit=([a-f0-9]{40})$/m)[1],
  };
  const older = {
    version: read("issues/package.blood").match(/toolchain:\s*"([^"]+)"/)[1],
    commit: read("issues/package.lock").match(/commit:\s*"([a-f0-9]{40})"/)[1],
  };
  assert.ok(packages.includes("agent") && packages.includes("checkout"));
  // This package's build script writes its workspace, so its pin is there.
  const script = read("grouped-commit/build.sh");
  assert.equal(script.match(/^\s*toolchain:\s*"([^"]+)"/m)?.[1], newer.version, "grouped-commit");
  assert.equal(script.match(/^rev=([a-f0-9]{40})$/m)?.[1], newer.commit, "grouped-commit");
  for (const dir of packages.filter((dir) => dir !== "grouped-commit")) {
    const { version, commit } = dir === "agent" ? newer : older;
    const pkg = read(dir + "/package.blood");
    assert.equal(pkg.match(/toolchain:\s*"([^"]+)"/)?.[1], version, dir);
    const path = dir + "/package.lock";
    if (!existsSync(join(tools, path))) {
      assert.doesNotMatch(pkg, /source:\s*\.Blood\b/, path + " missing");
      continue;
    }
    const lock = read(path);
    const pinned = new Set();
    for (const [dep] of lock.matchAll(/LockedDep\s*\{[^}]+\}/g)) {
      if (!dep.includes("github.com/anomalyco/blood.git")) continue;
      pinned.add(dep.match(/name:\s*"([^"]+)"/)[1]);
      assert.equal(dep.match(/commit:\s*"([^"]+)"/)?.[1], commit, path);
      const tag = dep.match(/ref:\s*"([^"]+)"/)?.[1];
      if (tag) assert.equal(tag, "refs/tags/v" + version, path);
    }
    for (const [, name] of pkg.matchAll(/Dep\s*\{\s*name:\s*"([^"]+)",\s*source:\s*\.Blood\b/g)) {
      assert.ok(pinned.has(name), path + " missing dependency " + name);
    }
  }
});

test("parse the port's shell launchers and CI entrypoints", () => {
  for (const file of [
    "test-linux.sh",
    "ci/native.sh",
    "term/build.sh",
    "term/linux-test.sh",
    "agent/managed-mac/preview-omp.sh",
    "microvm/standin/try.sh",
    "microvm/standin/cluster.sh",
    "../scripts/check-before-push.sh",
  ])
    execFileSync("bash", ["-n", join(tools, file)]);
});

test("parse port modules and resolve their local imports without starting them", () => {
  execFileSync(
    process.execPath,
    [
      "--experimental-vm-modules",
      join(tools, "ci/imports.mjs"),
      ...packages,
      "ci",
      "term",
      "knowledge",
      "knowledge/omp",
      "microvm/standin",
      "agent/managed-mac",
    ],
    { stdio: "pipe" },
  );
});
