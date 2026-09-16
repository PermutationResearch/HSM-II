import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { copyFileSync, mkdtempSync, mkdirSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { homedir, tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const wrapperDirectory = process.env.COMPANY_OS_BOOTSTRAP_TEST_WRAPPER_DIR ?? join(root, "scripts");
const fixture = mkdtempSync(join(tmpdir(), "company-os-bootstrap-test-"));
try {
  const bin = join(fixture, "bin");
  mkdirSync(bin);
  // Cargo is the external process seam: record its invocation without building
  // Rust, contacting a provider, reading credentials, or issuing receipts.
  writeFileSync(join(bin, "cargo"), `#!${process.execPath}\nconsole.log(JSON.stringify({argv:process.argv.slice(2),cwd:process.cwd(),env:process.env}));\n`, { mode: 0o755 });
  const wrappers = [
    ["company-os-provider-broker", ["--readiness", "fixture", "--model", "fixture"], ["--readiness", "fixture", "--model", "fixture"]],
    ["company-os-resolve-binding.sh", ["fixture-company"], ["resolve-binding", "fixture-company"]],
  ];
  for (const [name, args, forwarded] of wrappers) {
    for (const inherited of [false, true]) {
      const result = spawnSync("/bin/bash", [join(wrapperDirectory, name), ...args], {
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
      assert.deepEqual(call.argv, ["run", "--quiet", "-p", "company-os-command-runner", "--", "dispatch", "--legacy-path", `scripts/${name}`, "--", ...forwarded],
        `${name} must retain typed runner admission and exact forwarded arguments`);
      assert.equal(call.cwd, root);
      assert.equal(call.env.HOME, homedir(), `${name} must recover the current account home`);
      assert.ok(call.env.PATH.split(":").includes(join(homedir(), ".cargo/bin")));
      assert.ok(call.env.PATH.split(":").includes("/opt/homebrew/bin"));
      assert.equal(call.env.CARGO_TARGET_DIR, join(root, "target", "company-os-commands"),
        `${name} must build in the wrapper-owned cache, not the shared target/ lock`);
      assert.equal(call.env.CARGO_PROFILE_DEV_DEBUG, "0");
      assert.equal(call.env.CARGO_INCREMENTAL, "0");
      assert.equal(call.env.CARGO_BUILD_JOBS, "1");
      assert.equal(call.env.RUSTC_WRAPPER, "");
      assert.equal(call.env.RUSTC_WORKSPACE_WRAPPER, "");
      assert.equal(call.env.RUSTUP_TOOLCHAIN, "1.97.0");
      assert.equal(call.env.RUSTUP_AUTO_INSTALL, "0");
    }
  }
  // A wrapper launched from inside a running governed command must not
  // re-enter cargo (the parent `cargo run` holds the build lock for its whole
  // lifetime). When the caller hands down the runner binary it already used,
  // and only when that binary lives in the wrapper-owned cache, the wrapper
  // execs it directly with the same typed dispatch.
  const nested = join(fixture, "nested");
  mkdirSync(join(nested, "scripts"), { recursive: true });
  for (const name of ["company-os-command-bootstrap.sh", "company-os-provider-broker", "company-os-resolve-binding.sh"]) {
    copyFileSync(join(root, "scripts", name), join(nested, "scripts", name));
  }
  const cache = join(nested, "target", "company-os-commands", "debug");
  mkdirSync(cache, { recursive: true });
  const prebuilt = join(cache, "company-os-command-runner");
  writeFileSync(prebuilt, `#!${process.execPath}\nconsole.log(JSON.stringify({runner:"prebuilt",argv:process.argv.slice(2),cwd:process.cwd()}));\n`, { mode: 0o755 });
  const stray = join(fixture, "stray-runner");
  writeFileSync(stray, `#!${process.execPath}\nconsole.log(JSON.stringify({runner:"stray"}));\n`, { mode: 0o755 });
  for (const [name, args, forwarded] of wrappers) {
    const direct = spawnSync("/bin/bash", [join(nested, "scripts", name), ...args], {
      encoding: "utf8",
      env: { PATH: `${bin}:/usr/bin:/bin`, HSM_COMMAND_RUNNER_EXECUTABLE: prebuilt },
    });
    assert.equal(direct.status, 0, `${name}: ${direct.stderr}`);
    const call = JSON.parse(direct.stdout);
    assert.equal(call.runner, "prebuilt", `${name} must exec the handed-down runner instead of cargo`);
    assert.deepEqual(call.argv, ["dispatch", "--legacy-path", `scripts/${name}`, "--", ...forwarded]);
    assert.equal(call.cwd, realpathSync(nested));

    const refused = spawnSync("/bin/bash", [join(nested, "scripts", name), ...args], {
      encoding: "utf8",
      env: { PATH: `${bin}:/usr/bin:/bin`, HSM_COMMAND_RUNNER_EXECUTABLE: stray },
    });
    assert.equal(refused.status, 0, `${name}: ${refused.stderr}`);
    const viaCargo = JSON.parse(refused.stdout);
    assert.equal(viaCargo.runner, undefined, `${name} must not honor a runner outside the wrapper-owned cache`);
    assert.equal(viaCargo.argv[0], "run", `${name} falls back to cargo for a stray runner path`);
  }
  console.log("PASS: both wrappers recover cleared environments, pin bounded cache/toolchain settings, preserve typed dispatch, and reuse a handed-down runner only from their own cache");
} finally {
  rmSync(fixture, { recursive: true, force: true });
}
