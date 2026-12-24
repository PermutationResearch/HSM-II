import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { chmodSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import test from "node:test";

const root = resolve(import.meta.dirname, "..");
const helper = join(root, "scripts/company-os-opencode-env.sh");

// A home with fake `opencode` and `node` executables on PATH.
function fixture(t, { version = "2.1.0" } = {}) {
  const home = mkdtempSync(join(tmpdir(), "company-os-opencode-env-"));
  t.after(() => rmSync(home, { recursive: true, force: true }));
  const bin = join(home, "bin");
  mkdirSync(bin);
  for (const [name, body] of [
    ["opencode", `echo ${version}`],
    ["node", "exit 0"],
  ]) {
    writeFileSync(join(bin, name), `#!/bin/sh\n${body}\n`);
    chmodSync(join(bin, name), 0o755);
  }
  return { home, bin };
}

function load({ home, bin }, environment = {}) {
  const script = [
    "set -euo pipefail",
    `ROOT=${JSON.stringify(root)}`,
    `source ${JSON.stringify(helper)}`,
    'printf \'%s\\n\' "$HSM_LLM_PROVIDER_ORDER" "$HSM_VENDOR_CLI_OPENCODE_BIN" "$HSM_EXECUTOR" "${HSM_OPENCODE_DATA_HOME-}"',
  ].join("\n");
  return spawnSync("/bin/bash", ["--noprofile", "--norc", "-c", script], {
    cwd: root,
    env: { PATH: `${bin}:/usr/bin:/bin`, HOME: home, ...environment },
    encoding: "utf8",
  });
}

test("opencode joins the end of the selected provider order exactly once", (t) => {
  const paths = fixture(t);
  for (const order of ["openrouter", "openrouter,opencode"]) {
    const result = load(paths, { HSM_LLM_PROVIDER_ORDER: order });
    assert.equal(result.status, 0, result.stderr);
    const [providers, binary, executor, dataHome] = result.stdout.trimEnd().split("\n");
    assert.equal(providers, "openrouter,opencode");
    assert.equal(binary, join(paths.bin, "opencode"));
    assert.equal(executor, "1");
    assert.equal(dataHome ?? "", "", "no HSM profile exists, so no login store may be selected");
  }
});

test("a launch without a provider order is refused instead of becoming opencode-only", (t) => {
  const result = load(fixture(t));
  assert.notEqual(result.status, 0, "an opencode-only order would drop the default provider chain");
  assert.match(result.stderr, /HSM_LLM_PROVIDER_ORDER/);
  assert.equal(result.stdout, "");
});

test("an OpenCode v1 executable is refused", (t) => {
  const result = load(fixture(t, { version: "1.4.3" }), { HSM_LLM_PROVIDER_ORDER: "openrouter" });
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /requires OpenCode v2/);
});

test("only the dedicated HSM profile supplies a login store", (t) => {
  const paths = fixture(t);
  mkdirSync(join(paths.home, ".hsmii", "opencode-v2"), { recursive: true });
  const result = load(paths, { HSM_LLM_PROVIDER_ORDER: "openrouter" });
  assert.equal(result.status, 0, result.stderr);
  assert.equal(
    result.stdout.trimEnd().split("\n")[3],
    join(paths.home, ".hsmii", "opencode-v2", ".local", "share"),
  );
});
