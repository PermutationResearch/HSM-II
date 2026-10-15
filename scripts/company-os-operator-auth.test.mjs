import test from "node:test";
import assert from "node:assert/strict";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, statSync, symlinkSync, writeFileSync, chmodSync } from "node:fs";
import { tmpdir } from "node:os";
import { delimiter, resolve } from "node:path";
import { spawnSync } from "node:child_process";

const repoRoot = resolve(import.meta.dirname, "..");
const helper = resolve(repoRoot, "scripts/company-os-operator-auth.sh");
const launcherSource = readFileSync(resolve(repoRoot, "scripts/company-os-up.sh"), "utf8");

// Every probe runs under a throwaway HOME so the real ~/.hsmii is never read or written.
function makeHome() {
  return mkdtempSync(resolve(tmpdir(), "hsm-operator-auth-"));
}

function probe(home, extraEnv = {}) {
  const script = [
    "set -euo pipefail",
    'ROOT="$1"',
    'source "$2"',
    's="${OPERATOR_SECRET:-}"',
    'printf "source=%s open=%s secret_len=%s file=%s\\n" "$OPERATOR_AUTH_SOURCE" "${HSM_OPERATOR_AUTH_OPEN:-unset}" "${#s}" "${HSM_OPERATOR_SECRET_FILE:-none}"',
    'printf "%s" "${OPERATOR_SECRET:-}" >"$3"',
  ].join("; ");
  const dump = resolve(home, "exported-secret");
  const env = { PATH: process.env.PATH ?? "", HOME: home, TMPDIR: tmpdir(), ...extraEnv };
  const result = spawnSync("bash", ["-c", script, "operator-auth-probe", home, helper, dump], {
    cwd: repoRoot,
    encoding: "utf8",
    env,
  });
  return { ...result, exportedSecret: existsSync(dump) ? readFileSync(dump, "utf8") : "" };
}

test("an unset OPERATOR_SECRET is generated into a private file, never open mode", () => {
  const home = makeHome();
  try {
    const first = probe(home);
    assert.equal(first.status, 0, first.stderr || first.stdout);
    const secretFile = resolve(home, ".hsmii/company-os-operator.secret");
    assert.equal(statSync(secretFile).mode & 0o777, 0o600, "secret file must be owner-only");
    const stored = readFileSync(secretFile, "utf8").trim();
    assert.match(stored, /^[0-9a-f]{64}$/, "secret must be 32 random bytes in hex");
    assert.equal(first.exportedSecret, stored, "the exported OPERATOR_SECRET must be the stored one");
    assert.match(first.stdout, /source=file open=unset secret_len=64 /, "HSM_OPERATOR_AUTH_OPEN must stay unset");
    assert.ok(first.stdout.includes(secretFile), "output should say where the secret lives");
    assert.ok(!`${first.stdout}${first.stderr}`.includes(stored), "the secret itself must never be printed");

    // A restart reuses the stored secret; a broken generator proves nothing is regenerated.
    const bin = resolve(home, "bin");
    mkdirSync(bin);
    writeFileSync(resolve(bin, "openssl"), "#!/usr/bin/env bash\nexit 91\n", { mode: 0o700 });
    chmodSync(resolve(bin, "openssl"), 0o700);
    chmodSync(secretFile, 0o644);
    const second = probe(home, { PATH: `${bin}${delimiter}${process.env.PATH ?? ""}` });
    assert.equal(second.status, 0, second.stderr || second.stdout);
    assert.equal(second.exportedSecret, stored);
    assert.equal(statSync(secretFile).mode & 0o777, 0o600, "permissions are tightened again on reuse");
  } finally {
    rmSync(home, { recursive: true, force: true });
  }
});

test("open mode is only kept when the operator sets HSM_OPERATOR_AUTH_OPEN=1 themselves", () => {
  const home = makeHome();
  try {
    const result = probe(home, { HSM_OPERATOR_AUTH_OPEN: "1" });
    assert.equal(result.status, 0, result.stderr || result.stdout);
    assert.match(result.stdout, /source=open open=1 secret_len=0 file=none/);
    assert.ok(!existsSync(resolve(home, ".hsmii/company-os-operator.secret")), "no secret file in explicit open mode");

    // "0" is not an opt-in: it must not suppress the generated secret.
    const closed = probe(home, { HSM_OPERATOR_AUTH_OPEN: "0" });
    assert.equal(closed.status, 0, closed.stderr || closed.stdout);
    assert.match(closed.stdout, /source=file /);
  } finally {
    rmSync(home, { recursive: true, force: true });
  }
});

test("a configured secret is left alone and no file is written", () => {
  const home = makeHome();
  try {
    const configured = "operator-secret-configured-by-the-user-0123456789";
    const viaEnv = probe(home, { OPERATOR_SECRET: configured });
    assert.equal(viaEnv.status, 0, viaEnv.stderr || viaEnv.stdout);
    assert.equal(viaEnv.exportedSecret, configured);
    assert.match(viaEnv.stdout, /source=env /);

    const viaAlias = probe(home, { HSM_OPERATOR_SECRET: configured });
    assert.equal(viaAlias.status, 0, viaAlias.stderr || viaAlias.stdout);
    assert.equal(viaAlias.exportedSecret, configured);
    assert.ok(!existsSync(resolve(home, ".hsmii")), "nothing is created under the auth home");
  } finally {
    rmSync(home, { recursive: true, force: true });
  }
});

test("a symlinked or truncated secret file is refused", () => {
  const home = makeHome();
  try {
    const dir = resolve(home, ".hsmii");
    mkdirSync(dir);
    writeFileSync(resolve(home, "elsewhere"), "x".repeat(64));
    symlinkSync(resolve(home, "elsewhere"), resolve(dir, "company-os-operator.secret"));
    const linked = probe(home);
    assert.notEqual(linked.status, 0);
    assert.match(linked.stderr, /refusing symlink/);

    rmSync(resolve(dir, "company-os-operator.secret"));
    writeFileSync(resolve(dir, "company-os-operator.secret"), "short\n", { mode: 0o600 });
    const short = probe(home);
    assert.notEqual(short.status, 0);
    assert.match(short.stderr, /at least 32 characters/);
  } finally {
    rmSync(home, { recursive: true, force: true });
  }
});

test("the launcher sources the helper before any child starts and no longer forces open mode", () => {
  assert.doesNotMatch(
    launcherSource,
    /^\s*export HSM_OPERATOR_AUTH_OPEN=1\s*$/m,
    "company-os-up.sh must not default operator routes to open auth",
  );
  const localAuth = launcherSource.indexOf('source "$ROOT/scripts/company-os-local-auth.sh"');
  const operatorAuth = launcherSource.indexOf('source "$ROOT/scripts/company-os-operator-auth.sh"');
  const consoleStart = launcherSource.indexOf("start_next_console() {");
  assert.ok(localAuth > -1 && operatorAuth > localAuth, "operator auth is sourced after local auth");
  assert.ok(consoleStart > operatorAuth, "operator auth is resolved before the Console starts");
});
