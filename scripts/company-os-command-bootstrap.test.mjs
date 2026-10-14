import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { copyFileSync, mkdtempSync, mkdirSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { homedir, tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const wrapperDirectory = process.env.COMPANY_OS_BOOTSTRAP_TEST_WRAPPER_DIR ?? join(root, "scripts");
const fixture = realpathSync(mkdtempSync(join(tmpdir(), "company-os-bootstrap-test-")));
try {
  const bin = join(fixture, "bin");
  const checkout = join(fixture, "checkout");
  mkdirSync(bin);
  mkdirSync(join(checkout, "scripts"), { recursive: true });
  for (const name of ["company-os-command-bootstrap.sh", "company-os-provider-broker", "company-os-resolve-binding.sh"]) {
    copyFileSync(join(wrapperDirectory, name), join(checkout, "scripts", name));
  }
  const cache = join(checkout, "target", "company-os-commands", "debug");
  mkdirSync(cache, { recursive: true });
  const prebuilt = join(cache, "company-os-command-runner");
  const runnerSource = `#!${process.execPath}
const fs = require("node:fs");
const cp = require("node:child_process");
const path = require("node:path");
if (process.env.BOOTSTRAP_TEST_NESTED === "parent") {
  const env = {...process.env, BOOTSTRAP_TEST_NESTED: "child"};
  delete env.HSM_COMMAND_RUNNER_EXECUTABLE;
  const nested = cp.spawnSync("/bin/bash", [path.join(process.cwd(), "scripts/company-os-resolve-binding.sh"), "nested-company"], {encoding:"utf8", env});
  if (nested.status !== 0) { process.stderr.write(nested.stderr); process.exit(nested.status ?? 1); }
  process.stdout.write(nested.stdout);
} else {
  console.log(JSON.stringify({runner:"built", argv:process.argv.slice(2), cwd:process.cwd(), env:process.env,
    cargo:JSON.parse(fs.readFileSync(path.join(process.env.CARGO_TARGET_DIR, "cargo-call.json"), "utf8"))}));
}
`;
  writeFileSync(join(fixture, "runner-source"), runnerSource);
  // Cargo is the external seam. Model its cache lock explicitly: `run`
  // retains it during the child, while `build` releases it before dispatch.
  // A nested public wrapper without inherited runner metadata must complete.
  writeFileSync(join(bin, "cargo"), `#!${process.execPath}
const fs = require("node:fs");
const cp = require("node:child_process");
const path = require("node:path");
const cache = process.env.CARGO_TARGET_DIR;
const lock = path.join(cache, "fixture-build-lock");
if (fs.existsSync(lock)) { console.error("fixture Cargo cache lock is held by ancestor cargo run"); process.exit(79); }
fs.mkdirSync(cache, {recursive:true});
fs.writeFileSync(lock, "held");
fs.writeFileSync(path.join(cache, "cargo-call.json"), JSON.stringify({argv:process.argv.slice(2), cwd:process.cwd(), env:process.env}));
const runner = path.join(cache, "debug/company-os-command-runner");
fs.mkdirSync(path.dirname(runner), {recursive:true});
fs.copyFileSync(${JSON.stringify(join(fixture, "runner-source"))}, runner);
fs.chmodSync(runner, 0o755);
let status = 0;
try {
  if (process.argv[2] === "run") {
    const args = process.argv.slice(process.argv.indexOf("--") + 1);
    const result = cp.spawnSync(runner, args, {stdio:"inherit", env:process.env});
    status = result.status ?? 1;
  }
} finally { fs.unlinkSync(lock); }
process.exit(status);
`, { mode: 0o755 });
  const wrappers = [
    ["company-os-provider-broker", ["--readiness", "fixture", "--model", "fixture"], ["--readiness", "fixture", "--model", "fixture"]],
    ["company-os-resolve-binding.sh", ["fixture-company"], ["resolve-binding", "fixture-company"]],
  ];
  const baseEnv = { PATH: `${bin}:/usr/bin:/bin`, HOME: homedir() };
  const nested = spawnSync("/bin/bash", [join(checkout, "scripts/company-os-provider-broker"), "--readiness", "fixture"], {
    encoding: "utf8", timeout: 5000,
    env: { ...baseEnv, BOOTSTRAP_TEST_NESTED: "parent" },
  });
  assert.equal(nested.status, 0, `a nested wrapper must acquire Cargo's cache after its ancestor builds: ${nested.stderr}`);
  assert.deepEqual(JSON.parse(nested.stdout).argv,
    ["dispatch", "--legacy-path", "scripts/company-os-resolve-binding.sh", "--", "resolve-binding", "nested-company"]);

  for (const [name, args, forwarded] of wrappers) {
    for (const inherited of [false, true]) {
      const result = spawnSync("/bin/bash", [join(checkout, "scripts", name), ...args], {
        encoding: "utf8",
        env: {
          PATH: `${bin}:/usr/bin:/bin`,
          ...(inherited ? {
            HOME: homedir(), CARGO_TARGET_DIR: join(fixture, "wrong-cache"),
            CARGO_PROFILE_DEV_DEBUG: "2", CARGO_INCREMENTAL: "1", CARGO_BUILD_JOBS: "16",
            RUSTC_WRAPPER: "missing-wrapper", RUSTC_WORKSPACE_WRAPPER: "missing-wrapper",
            RUSTUP_TOOLCHAIN: "wrong-toolchain", RUSTUP_AUTO_INSTALL: "1",
          } : {}),
        },
      });
      assert.equal(result.status, 0, `${name}: ${result.stderr}`);
      const call = JSON.parse(result.stdout);
      assert.deepEqual(call.argv, ["dispatch", "--legacy-path", `scripts/${name}`, "--", ...forwarded],
        `${name} must retain typed runner admission and exact forwarded arguments`);
      assert.deepEqual(call.cargo.argv, ["build", "--quiet", "--manifest-path", join(checkout, "Cargo.toml"),
        "-p", "company-os-command-runner", "--bin", "company-os-command-runner"]);
      assert.equal(call.cwd, checkout);
      assert.equal(call.env.HOME, homedir(), `${name} must recover the current account home`);
      assert.ok(call.env.PATH.split(":").includes(join(homedir(), ".cargo/bin")));
      assert.ok(call.env.PATH.split(":").includes("/opt/homebrew/bin"));
      assert.equal(call.env.CARGO_TARGET_DIR, join(checkout, "target", "company-os-commands"));
      assert.equal(call.env.CARGO_PROFILE_DEV_DEBUG, "0");
      assert.equal(call.env.CARGO_INCREMENTAL, "0");
      assert.equal(call.env.CARGO_BUILD_JOBS, "1");
      assert.equal(call.env.RUSTC_WRAPPER, "");
      assert.equal(call.env.RUSTC_WORKSPACE_WRAPPER, "");
      assert.equal(call.env.RUSTUP_TOOLCHAIN, "1.97.0");
      assert.equal(call.env.RUSTUP_AUTO_INSTALL, "0");
      assert.equal(call.env.HSM_COMMAND_RUNNER_EXECUTABLE, prebuilt);
    }
  }
  const stray = join(fixture, "stray-runner");
  writeFileSync(stray, `#!${process.execPath}\nconsole.log(JSON.stringify({runner:"stray"}));\n`, { mode: 0o755 });
  for (const [name, args, forwarded] of wrappers) {
    writeFileSync(prebuilt, `#!${process.execPath}\nconsole.log(JSON.stringify({runner:"prebuilt",argv:process.argv.slice(2),cwd:process.cwd()}));\n`, { mode: 0o755 });
    const direct = spawnSync("/bin/bash", [join(checkout, "scripts", name), ...args], {
      encoding: "utf8",
      env: { ...baseEnv, HSM_COMMAND_RUNNER_EXECUTABLE: prebuilt },
    });
    assert.equal(direct.status, 0, `${name}: ${direct.stderr}`);
    const call = JSON.parse(direct.stdout);
    assert.equal(call.runner, "prebuilt", `${name} must exec the handed-down runner instead of cargo`);
    assert.deepEqual(call.argv, ["dispatch", "--legacy-path", `scripts/${name}`, "--", ...forwarded]);
    assert.equal(call.cwd, checkout);
    const refused = spawnSync("/bin/bash", [join(checkout, "scripts", name), ...args], {
      encoding: "utf8",
      env: { ...baseEnv, HSM_COMMAND_RUNNER_EXECUTABLE: stray },
    });
    assert.equal(refused.status, 0, `${name}: ${refused.stderr}`);
    const viaCargo = JSON.parse(refused.stdout);
    assert.equal(viaCargo.runner, "built", `${name} must not honor a runner outside its cache`);
    assert.equal(viaCargo.cargo.argv[0], "build");
  }
  console.log("PASS: wrappers release Cargo's cache before nested dispatch, recover cleared environments, pin bounded build settings, and reuse only their own runner");
} finally {
  rmSync(fixture, { recursive: true, force: true });
}
