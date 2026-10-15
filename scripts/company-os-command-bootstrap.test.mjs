import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import {
  copyFileSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  realpathSync,
  rmSync,
  utimesSync,
  writeFileSync,
} from "node:fs";
import { homedir, tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const wrapperDirectory = process.env.COMPANY_OS_BOOTSTRAP_TEST_WRAPPER_DIR ?? join(root, "scripts");
const fixture = realpathSync(mkdtempSync(join(tmpdir(), "company-os-bootstrap-test-")));
try {
  // The wrappers run from a copied repository so their wrapper-owned runner
  // cache is the fixture's, never this checkout's real runner.
  const repo = join(fixture, "repo");
  mkdirSync(join(repo, "scripts"), { recursive: true });
  for (const name of ["company-os-command-bootstrap.sh", "company-os-provider-broker", "company-os-resolve-binding.sh"]) {
    copyFileSync(join(wrapperDirectory, name), join(repo, "scripts", name));
  }
  const crate = join(repo, "crates", "company-os-command-runner");
  mkdirSync(join(crate, "src"), { recursive: true });
  const sources = [join(repo, "Cargo.toml"), join(repo, "Cargo.lock"), join(crate, "Cargo.toml"), join(crate, "src", "main.rs")];
  for (const source of sources) writeFileSync(source, "fixture\n");

  const cache = join(repo, "target", "company-os-commands", "debug");
  const runner = join(cache, "company-os-command-runner");
  const runnerSource = `#!${process.execPath}\nconsole.log(JSON.stringify({runner:"cache",argv:process.argv.slice(2),cwd:process.cwd()}));\n`;
  const cargoLog = join(fixture, "cargo.jsonl");
  const bin = join(fixture, "bin");
  const checkout = join(fixture, "checkout");
  mkdirSync(bin);
  // Cargo is the external process seam: record the invocation and "build" the
  // runner into the cache it was pointed at, without compiling Rust,
  // contacting a provider, reading credentials, or issuing receipts.
  writeFileSync(join(bin, "cargo"), `#!${process.execPath}
const fs = require("node:fs");
const path = require("node:path");
fs.appendFileSync(${JSON.stringify(cargoLog)}, JSON.stringify({argv:process.argv.slice(2),cwd:process.cwd(),env:process.env}) + "\\n");
const runner = path.join(process.env.CARGO_TARGET_DIR, "debug", "company-os-command-runner");
fs.mkdirSync(path.dirname(runner), { recursive: true });
fs.writeFileSync(runner, ${JSON.stringify(runnerSource)}, { mode: 0o755 });
`, { mode: 0o755 });
  const cargoCalls = () => existsSync(cargoLog)
    ? readFileSync(cargoLog, "utf8").trim().split("\n").filter(Boolean).map((line) => JSON.parse(line))
    : [];
  const resetCache = () => {
    rmSync(join(repo, "target"), { recursive: true, force: true });
    rmSync(cargoLog, { force: true });
  };
  const run = (name, args, env) => spawnSync("/bin/bash", [join(repo, "scripts", name), ...args], {
    encoding: "utf8",
    env: { PATH: `${bin}:/usr/bin:/bin`, ...env },
  });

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
      resetCache();
      const result = run(name, args, inherited ? {
        HOME: homedir(), CARGO_TARGET_DIR: join(fixture, "wrong-cache"),
        CARGO_PROFILE_DEV_DEBUG: "2", CARGO_INCREMENTAL: "1", CARGO_BUILD_JOBS: "16",
        RUSTC_WRAPPER: "missing-wrapper", RUSTC_WORKSPACE_WRAPPER: "missing-wrapper",
        RUSTUP_TOOLCHAIN: "wrong-toolchain", RUSTUP_AUTO_INSTALL: "1",
      } : {});
      assert.equal(result.status, 0, `${name}: ${result.stderr}`);
      const [call, ...extra] = cargoCalls();
      assert.equal(extra.length, 0, `${name} builds the runner once`);
      assert.deepEqual(call.argv, ["build", "--quiet", "--manifest-path", join(repo, "Cargo.toml"), "-p", "company-os-command-runner", "--bin", "company-os-command-runner"],
        `${name} must build the typed runner rather than hold cargo's lock with \`cargo run\``);
      assert.equal(call.cwd, repo);
      assert.equal(call.env.HOME, homedir(), `${name} must recover the current account home`);
      assert.ok(call.env.PATH.split(":").includes(join(homedir(), ".cargo/bin")));
      assert.ok(call.env.PATH.split(":").includes("/opt/homebrew/bin"));
      assert.equal(call.env.CARGO_TARGET_DIR, join(repo, "target", "company-os-commands"),
        `${name} must build in the wrapper-owned cache, not the shared target/ lock`);
      assert.equal(call.env.CARGO_PROFILE_DEV_DEBUG, "0");
      assert.equal(call.env.CARGO_INCREMENTAL, "0");
      assert.equal(call.env.CARGO_BUILD_JOBS, "1");
      assert.equal(call.env.RUSTC_WRAPPER, "");
      assert.equal(call.env.RUSTC_WORKSPACE_WRAPPER, "");
      assert.equal(call.env.RUSTUP_TOOLCHAIN, "1.97.0");
      assert.equal(call.env.RUSTUP_AUTO_INSTALL, "0");
      const dispatched = JSON.parse(result.stdout);
      assert.equal(dispatched.runner, "cache");
      assert.deepEqual(dispatched.argv, ["dispatch", "--legacy-path", `scripts/${name}`, "--", ...forwarded],
        `${name} must retain typed runner admission and exact forwarded arguments`);
      assert.equal(dispatched.cwd, repo);
    }
  }

  // A cached runner newer than every input Cargo recorded for it (dep-info),
  // the lockfile, and the manifests of the crates it was built from is
  // reused without a no-op `cargo build`; any newer, missing, or overriding
  // input sends the wrapper back through cargo.
  const [name, args] = wrappers[0];
  const old = new Date("2026-10-01T00:00:00Z");
  const built = new Date("2026-10-05T00:00:00Z");
  const freshCache = () => {
    resetCache();
    mkdirSync(cache, { recursive: true });
    writeFileSync(runner, runnerSource, { mode: 0o755 });
    writeFileSync(`${runner}.d`, `${runner}: ${join(crate, "src", "main.rs")}\n`);
    for (const source of sources) utimesSync(source, old, old);
    utimesSync(runner, built, built);
  };
  const cases = [
    ["every input is older than the runner", () => {}, {}, false],
    ["a recorded source is newer", () => utimesSync(join(crate, "src", "main.rs"), new Date(), new Date()), {}, true],
    ["a path crate manifest is newer", () => utimesSync(join(crate, "Cargo.toml"), new Date(), new Date()), {}, true],
    ["the lockfile is newer", () => utimesSync(join(repo, "Cargo.lock"), new Date(), new Date()), {}, true],
    ["the dep-info is missing", () => rmSync(`${runner}.d`), {}, true],
    ["the migration manifest is overridden", () => {}, { HSM_VERIFIED_MIGRATION_MANIFEST: "fixture" }, true],
  ];
  for (const [label, change, env, rebuilds] of cases) {
    freshCache();
    change();
    const result = run(name, args, env);
    assert.equal(result.status, 0, `${label}: ${result.stderr}`);
    assert.equal(cargoCalls().length, rebuilds ? 1 : 0, `${label}: ${rebuilds ? "must" : "must not"} run cargo`);
    assert.equal(JSON.parse(result.stdout).runner, "cache", `${label}: dispatches through the cached runner`);
  }

  // A wrapper launched from inside a running governed command reuses the
  // runner binary its caller handed down, and only when that binary lives in
  // the wrapper-owned cache.
  const stray = join(fixture, "stray-runner");
  writeFileSync(stray, `#!${process.execPath}\nconsole.log(JSON.stringify({runner:"stray"}));\n`, { mode: 0o755 });
  for (const [name, args, forwarded] of wrappers) {
    resetCache();
    mkdirSync(cache, { recursive: true });
    writeFileSync(runner, runnerSource, { mode: 0o755 });
    const direct = run(name, args, { HSM_COMMAND_RUNNER_EXECUTABLE: runner });
    assert.equal(direct.status, 0, `${name}: ${direct.stderr}`);
    assert.equal(cargoCalls().length, 0, `${name} must exec the handed-down runner instead of cargo`);
    assert.deepEqual(JSON.parse(direct.stdout).argv, ["dispatch", "--legacy-path", `scripts/${name}`, "--", ...forwarded]);

    rmSync(runner);
    const refused = run(name, args, { HSM_COMMAND_RUNNER_EXECUTABLE: stray });
    assert.equal(refused.status, 0, `${name}: ${refused.stderr}`);
    assert.equal(JSON.parse(refused.stdout).runner, "cache", `${name} must not honor a runner outside the wrapper-owned cache`);
    assert.equal(cargoCalls().length, 1, `${name} falls back to cargo for a stray runner path`);
  }
  console.log("PASS: both wrappers recover cleared environments, pin bounded cache/toolchain settings, preserve typed dispatch, skip cargo only for a provably fresh cached runner, and reuse a handed-down runner only from their own cache");
} finally {
  rmSync(fixture, { recursive: true, force: true });
}
