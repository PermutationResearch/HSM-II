// An opt-in integration test for an installed Windows/WSL pair. Never
// unmap a drive unless this test's mount command succeeded.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import test from "node:test";

const drive = process.env.CHECKOUT_TEST_DRIVE;
test(
  "Windows Explorer reads a copied checkout through a temporary SMB drive",
  {
    skip: process.platform !== "win32" || !drive || !process.env.CHECKOUT_BIN,
  },
  () => {
    assert.match(drive, /^[D-Z]:$/i);
    const root = drive + "\\";
    assert.equal(existsSync(root), false, "choose an unused letter");
    const bin = resolve(process.env.CHECKOUT_BIN);
    const dir = mkdtempSync(join(tmpdir(), "checkout windows "));
    const source = join(dir, "source");
    const run = (...args) =>
      execFileSync(bin, ["--state", join(dir, "state"), "--mount", join(dir, "work"), ...args], {
        cwd: dir,
        timeout: 60000,
        encoding: "utf8",
      });
    let mapped = false;
    try {
      mkdirSync(source);
      writeFileSync(join(source, "hello world.txt"), "local fixture\n");
      run("new", source, "--name", "sample", "--copy");
      run("mount", "sample", drive, "--proto", "smb");
      mapped = true;
      assert.equal(readFileSync(join(root, "hello world.txt"), "utf8"), "local fixture\n");
    } finally {
      if (mapped) {
        run("unmount", root);
        assert.equal(existsSync(root), false);
      }
      rmSync(dir, { recursive: true, force: true });
    }
  },
);
