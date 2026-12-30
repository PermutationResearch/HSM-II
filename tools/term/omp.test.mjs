// Run with BTERM set to the built binary. The download fixture stays local.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";

test("omp management is opt-in, checks the release digest and stops without touching the user's omp", (t) => {
  const root = mkdtempSync(join(tmpdir(), "bterm omp "));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const home = join(root, "state");
  const env = {
    PATH: root + ":" + process.env.PATH,
    HOME: root,
    HSM_TERM_DIR: home,
    RELEASE: "v1.2.3",
    TRACE: join(root, "trace"),
  };
  const curl = `#!/bin/sh
set -eu
while test "$1" != -o; do shift; done
file=$2
shift 2
case $1 in
  -w) printf 'https://github.com/can1357/oh-my-pi/releases/tag/%s' "$RELEASE" ;;
  */"$RELEASE"/SHA256SUMS.txt)
    sum=$(printf '%s' "$RELEASE" | shasum -a 256)
    for os in darwin linux linux-musl; do
      for arch in arm64 x64; do echo "\${sum%% *}  omp-$os-$arch"; done
    done >"$file" ;;
  */"$RELEASE"/omp-*) echo "$RELEASE" >>"$TRACE"; printf '%s' "$RELEASE$BAD" >"$file" ;;
  *) exit 2 ;;
esac
`;
  writeFileSync(join(root, "curl"), curl, { mode: 0o700 });
  const original = join(root, "omp");
  writeFileSync(original, "unmanaged command", { mode: 0o700 });
  const managed = join(home, "omp/bin/omp");
  const run = (op, expected = 0, bad = "") => {
    const r = spawnSync(process.env.BTERM, ["ctl", "omp", op], {
      env: { ...env, BAD: bad },
      encoding: "utf8",
      timeout: 10000,
    });
    assert.equal(r.status, expected, r.error?.message || r.stdout + r.stderr);
    return r.stdout.trim();
  };
  assert.equal(run("status"), "unmanaged");
  run("check", 1);
  assert.equal(run("install"), env.RELEASE);
  assert.equal(statSync(managed).mode & 0o777, 0o700);
  assert.equal(run("check"), env.RELEASE);
  assert.equal(readFileSync(env.TRACE, "utf8"), "v1.2.3\n");
  env.RELEASE = "v2.1.0";
  run("check", 1, "corrupt");
  assert.equal(readFileSync(managed, "utf8"), "v1.2.3");
  assert.equal(run("status"), "v1.2.3");
  assert.equal(run("check"), env.RELEASE);
  assert.equal(readFileSync(managed, "utf8"), env.RELEASE);
  run("stop");
  assert.equal(run("status"), "unmanaged");
  run("check", 1);
  assert.equal(readFileSync(original, "utf8"), "unmanaged command");
});
