// Linux CI drives the same bterm control command as WSL. Only the registry
// process is replaced, so the test never changes a real user's associations.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";

test(
  "Explorer registration stores per-user handlers and rejects unexpected arguments",
  { skip: !process.env.BTERM },
  (t) => {
    const dir = mkdtempSync(join(tmpdir(), "bterm-reg-"));
    t.after(() => rmSync(dir, { recursive: true, force: true }));
    const log = join(dir, "registry");
    writeFileSync(
      join(dir, "reg.exe"),
      '#!/bin/sh\nif [ "$FAIL" = 1 ]; then exit 9; fi\nprintf "%s\\n" "$*" >> "$HOME/registry"\n',
      { mode: 0o700 },
    );
    const env = { PATH: dir + ":" + process.env.PATH, HOME: dir, WSL_DISTRO_NAME: "Debian Work" };
    const ctl = (...args) =>
      spawnSync(process.env.BTERM, ["ctl", ...args], { encoding: "utf8", env, timeout: 10000 });
    const registered = ctl("register", "windows");
    assert.equal(registered.status, 0, registered.stderr);
    const keys = readFileSync(log, "utf8").trim().split("\n");
    assert.equal(keys.length, 12);
    for (const line of keys) assert.ok(line.startsWith("add HKCU\\Software\\Classes\\"));
    assert.ok(
      keys[1].includes(
        '--distribution "Debian Work" --exec "' +
          process.env.BTERM +
          '" ctl windows-open folder "%1"',
      ),
    );
    assert.ok(keys[3].includes('folder "%V"'));
    assert.ok(keys[5].includes('file "%1"'));
    assert.ok(keys[11].includes('link "%1"'));
    assert.equal(ctl("register", "windows", "--tern").status, 0);
    assert.ok(readFileSync(log, "utf8").includes("Classes\\tern\\shell\\open"));
    assert.equal(ctl("register", "windows", "--other").status, 2);
    assert.equal(ctl("windows-open", "link", "bterm://chat/code-agent/id;evil").status, 1);
    assert.equal(ctl("windows-open", "link", "bterm://chat/agent/ok", "extra").status, 2);
    env.FAIL = "1";
    assert.match(ctl("register", "windows").stderr, /could not register/);
    delete env.WSL_DISTRO_NAME;
    assert.match(ctl("register", "windows").stderr, /requires WSL/);
  },
);
