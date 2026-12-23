import assert from "node:assert/strict";
import {
  chmodSync,
  copyFileSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import test from "node:test";

const helper =
  process.env.HSM_CI_CARGO_TOOL_HELPER ??
  fileURLToPath(new URL("./ci-install-cargo-tool.sh", import.meta.url));

function fixture(crate, version, run) {
  const directory = mkdtempSync(join(tmpdir(), "hsm-ci-cargo-tool-"));
  try {
    const binary = crate === "wasm-bindgen-cli" ? "wasm-bindgen" : "cargo-audit";
    const installRoot = join(directory, "tool root");
    const stubBin = join(directory, "stubs");
    const template = join(directory, "binary-template");
    const calls = join(directory, "cargo-calls");
    const args = join(directory, "cargo-args");
    const githubPath = join(directory, "github-path");
    mkdirSync(stubBin);
    writeFileSync(
      template,
      '#!/usr/bin/env bash\nprintf "%s\\n" "$TOOL_TEST_REPORTED"\nexit "$TOOL_TEST_VERSION_EXIT"\n',
    );
    chmodSync(template, 0o755);
    writeFileSync(
      join(stubBin, "cargo"),
      `#!/usr/bin/env bash
set -euo pipefail
printf 'cargo invoked\\n' >> "$TOOL_TEST_CALLS"
printf '%s\\n' "$@" > "$TOOL_TEST_ARGS"
if [[ "$TOOL_TEST_INSTALL_EXIT" != 0 ]]; then exit "$TOOL_TEST_INSTALL_EXIT"; fi
mkdir -p "$TOOL_TEST_ROOT/bin"
cp "$TOOL_TEST_TEMPLATE" "$TOOL_TEST_ROOT/bin/$TOOL_TEST_BINARY"
`,
    );
    chmodSync(join(stubBin, "cargo"), 0o755);
    const env = {
      ...process.env,
      PATH: `${stubBin}:${process.env.PATH}`,
      GITHUB_PATH: githubPath,
      TOOL_TEST_ROOT: installRoot,
      TOOL_TEST_BINARY: binary,
      TOOL_TEST_REPORTED: `${binary} ${version}`,
      TOOL_TEST_TEMPLATE: template,
      TOOL_TEST_CALLS: calls,
      TOOL_TEST_ARGS: args,
      TOOL_TEST_INSTALL_EXIT: "0",
      TOOL_TEST_VERSION_EXIT: "0",
    };
    run({
      installRoot,
      githubPath,
      installCachedBinary() {
        mkdirSync(join(installRoot, "bin"), { recursive: true });
        copyFileSync(template, join(installRoot, "bin", binary));
      },
      invoke(cacheHit, overrides = {}) {
        const result = spawnSync("bash", [helper, crate, version, installRoot, cacheHit], {
          encoding: "utf8",
          env: { ...env, ...overrides },
        });
        assert.ifError(result.error);
        return {
          status: result.status,
          output: result.stdout + result.stderr,
          cargoCalls: existsSync(calls) ? readFileSync(calls, "utf8").trim().split("\n").length : 0,
          cargoArgs: existsSync(args) ? readFileSync(args, "utf8").trim().split("\n") : [],
        };
      },
    });
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
}

for (const [crate, version] of [
  ["wasm-bindgen-cli", "0.2.127"],
  ["cargo-audit", "0.22.1"],
]) {
  test(`${crate} miss installs its pinned version once and publishes the verified bin path`, () => {
    fixture(crate, version, ({ invoke, githubPath, installRoot }) => {
      const result = invoke("false");
      assert.equal(result.status, 0, result.output);
      assert.equal(result.cargoCalls, 1);
      assert.deepEqual(result.cargoArgs, [
        "install",
        crate,
        "--version",
        version,
        "--locked",
        "--root",
        installRoot,
      ]);
      assert.equal(readFileSync(githubPath, "utf8"), `${installRoot}/bin\n`);
    });
  });

  test(`${crate} verified cache hit does not invoke Cargo`, () => {
    fixture(crate, version, ({ invoke, installCachedBinary }) => {
      installCachedBinary();
      const result = invoke("true");
      assert.equal(result.status, 0, result.output);
      assert.equal(result.cargoCalls, 0);
    });
  });
}

test("wrong cached version fails without reinstalling or publishing a path", () => {
  fixture("wasm-bindgen-cli", "0.2.127", ({ invoke, installCachedBinary, githubPath }) => {
    installCachedBinary();
    const result = invoke("true", { TOOL_TEST_REPORTED: "wasm-bindgen 0.2.126" });
    assert.equal(result.status, 1, result.output);
    assert.match(result.output, /version mismatch/);
    assert.equal(result.cargoCalls, 0);
    assert.equal(existsSync(githubPath), false);
  });
});

test("missing cached executable fails without reinstalling", () => {
  fixture("wasm-bindgen-cli", "0.2.127", ({ invoke }) => {
    const result = invoke("true");
    assert.equal(result.status, 1, result.output);
    assert.match(result.output, /executable is missing/);
    assert.equal(result.cargoCalls, 0);
  });
});

test("an install failure preserves its status and does not retry", () => {
  fixture("cargo-audit", "0.22.1", ({ invoke, githubPath }) => {
    const result = invoke("false", { TOOL_TEST_INSTALL_EXIT: "63" });
    assert.equal(result.status, 63, result.output);
    assert.equal(result.cargoCalls, 1);
    assert.equal(existsSync(githubPath), false);
  });
});

test("a version command failure preserves its status", () => {
  fixture("cargo-audit", "0.22.1", ({ invoke, installCachedBinary, githubPath }) => {
    installCachedBinary();
    const result = invoke("true", { TOOL_TEST_VERSION_EXIT: "19" });
    assert.equal(result.status, 19, result.output);
    assert.equal(existsSync(githubPath), false);
  });
});

test("only explicit cache hit or miss states are accepted", () => {
  fixture("cargo-audit", "0.22.1", ({ invoke }) => {
    const result = invoke("unknown");
    assert.equal(result.status, 2, result.output);
    assert.equal(result.cargoCalls, 0);
  });
});

test("version ranges cannot become cache identities", () => {
  fixture("cargo-audit", "^0.22.1", ({ invoke }) => {
    const result = invoke("false");
    assert.equal(result.status, 2, result.output);
    assert.equal(result.cargoCalls, 0);
  });
});
