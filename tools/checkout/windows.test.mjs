// Windows executable and drive-mount rules. A native checkout.exe still needs
// a Windows host and a Blood compiler that can emit PE.

import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { lab } from "./lab.mjs";

const here = dirname(fileURLToPath(import.meta.url));

test("Windows mount protocol refuses NFS and accepts smb or winfsp", (t) => {
  const l = lab(t, { a: "hello\n" });
  l.ok("new", ".", "--name", "c", "--copy");
  delete l.env.WSL_INTEROP;
  const nfs = l.run("mount", "c", "O:", "--proto", "nfs");
  assert.notEqual(nfs.status, 0);
  const smb = l.run("mount", "c", "O:", "--proto", "smb");
  assert.notEqual(smb.status, 0);
  assert.match(
    `${smb.stderr}${smb.stdout}`,
    /Windows|drive|smb|SMB|not a drive|WinFsp|empty|folder/i,
  );
});

test("the Windows build target is recorded and reports when PE cannot be emitted", (t) => {
  const dir = mkdtempSync(join(tmpdir(), "checkout-win-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const exe = join(dir, "checkout.exe");
  const script = join(here, "build-windows.sh");
  const text = readFileSync(script, "utf8");
  assert.match(text, /x86_64-pc-windows-msvc/);
  assert.match(text, /BLOOD_TOOLCHAIN:-0.0.23/);
  const ran = spawnSync("bash", [script, exe], {
    encoding: "utf8",
    env: {
      ...process.env,
      BLOOD_TOOLCHAIN: "0.0.23",
      PATH: `${process.env.HOME}/.blood/bin:${process.env.PATH}`,
    },
    timeout: 120_000,
  });
  if (ran.status === 0) {
    assert.match(ran.stdout, /wrote /);
    assert.equal(readFileSync(exe).subarray(0, 2).toString(), "MZ");
  } else {
    assert.match(ran.stderr, /cannot emit a Windows executable/);
  }
});

test(
  "WSL hands an authenticated local SMB share to the Windows mount process",
  {
    skip: process.platform !== "linux",
  },
  (t) => {
    const l = lab(t, { a: "hello\n" });
    l.ok("new", ".", "--name", "c", "--copy");
    const executable = join(l.root, "rclone.exe");
    writeFileSync(
      executable,
      `#!/bin/sh
set -eu
if [ "$1" = obscure ]; then
  test "$2" = -
  read -r input
  test -n "$input"
  echo opaque
  exit 0
fi
test "$RCLONE_SMB_PASS" = opaque
test "$1" = mount && test "$2" = :smb:c && test "$3" = O: || exit 1
test "$4" = --smb-host && test "$5" = 127.0.0.1 || exit 1
test "$6" = --smb-port && test "$7" -gt 0 || exit 1
case "$WSLENV" in RCLONE_SMB_PASS/w:*) ;; *) exit 1 ;; esac
case "$*" in *opaque*) exit 1 ;; esac
echo mounted
`,
      { mode: 0o700 },
    );
    l.env.PATH = l.root + ":" + l.env.PATH;
    l.env.WSL_INTEROP = "test";
    assert.match(l.ok("mount", "c", "o:", "--proto", "winfsp"), /mounted/);
  },
);

test(
  "WSL maps and unmaps a Windows SMB drive with the password only on stdin",
  {
    skip: process.platform !== "linux",
  },
  (t) => {
    const l = lab(t, { a: "hello\n" });
    l.ok("new", ".", "--name", "c", "--copy");
    const dir = join(l.env.CHECKOUTS_STATE, "serve", "smb-mounts");
    const leases = () => readdirSync(dir).filter((name) => name !== "log");
    const executable = join(l.root, "powershell.exe");
    writeFileSync(
      executable,
      "#!/usr/bin/env node\n" +
        'const fs = require("node:fs");\n' +
        'const m = JSON.parse(fs.readFileSync(0, "utf8"));\n' +
        "const code = process.argv.at(-1);\n" +
        'if (m.letter !== "O:" || m.share !== "c" || !code.includes("ConvertFrom-Json")) process.exit(1);\n' +
        'if (code.includes("New-SmbMapping")) {\n' +
        '  if (!m.password || !(Number(m.port) > 0) || !code.includes("-TcpPort")) process.exit(2);\n' +
        '  if (process.argv.join(" ").includes(m.password) || JSON.stringify(process.env).includes(m.password)) process.exit(3);\n' +
        '  const socket = require("node:net").connect(Number(m.port), "127.0.0.1", () => socket.destroy());\n' +
        '} else if (!code.includes("Remove-SmbMapping") || !code.includes("RemotePath -ne") || m.password) process.exit(4);\n' +
        "if (process.env.FAIL_MAPPING) process.exit(5);\n",
      { mode: 0o700 },
    );
    l.env.PATH = l.root + ":" + l.env.PATH;
    l.env.WSL_INTEROP = "test";
    l.env.FAIL_MAPPING = "1";
    assert.match(l.run("mount", "c", "O:", "--proto", "smb").stderr, /cannot map SMB drive/);
    assert.deepEqual(leases(), []);
    delete l.env.FAIL_MAPPING;
    assert.equal(l.ok("mount", "c", "o:"), "O:");
    const lease = leases().find((name) => !name.startsWith("at-"));
    assert.equal(readFileSync(join(dir, lease), "utf8"), "c");
    assert.match(l.run("mount", "c", "O:", "--proto", "smb").stderr, /already a checkout drive/);
    l.env.FAIL_MAPPING = "1";
    assert.match(l.run("unmount", "O:").stderr, /cannot unmount SMB drive/);
    assert.equal(leases().length, 2);
    delete l.env.FAIL_MAPPING;
    l.ok("unmount", "o:\\");
    assert.deepEqual(leases(), []);
    assert.match(l.run("unmount", "O:").stderr, /no checkout SMB mapping/);
  },
);
