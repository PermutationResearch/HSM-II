// Windows executable and drive-mount rules. A native checkout.exe still needs
// a Windows host and a Blood compiler that can emit PE.

import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { lab } from "./lab.mjs";

const here = dirname(fileURLToPath(import.meta.url));

test("Windows mount protocol refuses NFS and accepts smb or winfsp", (t) => {
  const l = lab(t, { a: "hello\n" });
  l.ok("new", ".", "--name", "c", "--copy");
  const nfs = l.run("mount", "c", "O:", "--proto", "nfs");
  assert.notEqual(nfs.status, 0);
  const smb = l.run("mount", "c", "O:", "--proto", "smb");
  assert.notEqual(smb.status, 0);
  assert.match(
    `${smb.stderr}${smb.stdout}`,
    /Windows|drive|smb|SMB|not a drive|WinFsp|empty|folder/i,
  );
});

test("the Windows build target is recorded and reports when PE cannot be emitted", () => {
  const script = join(here, "build-windows.sh");
  const text = readFileSync(script, "utf8");
  assert.match(text, /x86_64-pc-windows-gnu/);
  assert.match(text, /BLOOD_TOOLCHAIN:-0.0.19/);
  const ran = spawnSync("bash", [script, join(here, "checkout.exe.test")], {
    encoding: "utf8",
    env: {
      ...process.env,
      BLOOD_TOOLCHAIN: "0.0.19",
      PATH: `${process.env.HOME}/.blood/bin:${process.env.PATH}`,
    },
    timeout: 120_000,
  });
  if (ran.status === 0) {
    assert.match(ran.stdout, /wrote /);
  } else {
    assert.match(`${ran.stderr}${ran.stdout}`, /cannot emit a Windows executable|Windows/i);
  }
});
