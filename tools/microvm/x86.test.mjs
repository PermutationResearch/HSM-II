// The only generated disk is a tiny program that writes a serial banner and reboots.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const binary = process.env.MICROVM_BIN ?? fileURLToPath(new URL("./microvm", import.meta.url));
function run(args, qemu) {
  const env = { ...process.env };
  if (qemu) env.MICROVM_QEMU = qemu;
  const r = spawnSync(binary, ["x86", ...args], {
    encoding: "utf8",
    timeout: 15000,
    detached: true,
    env,
  });
  if (r.error) {
    if (r.error.code === "ETIMEDOUT") {
      try {
        process.kill(-r.pid, "SIGKILL");
      } catch {}
    }
    throw r.error;
  }
  return r;
}
function scratch(t) {
  const dir = mkdtempSync(join(tmpdir(), "microvm-x86-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  return dir;
}
test("x86 refuses invalid combinations before spawn", () => {
  for (const args of [
    [],
    ["--disk", "disk", "--initrd", "rd"],
    ["--disk", "f", "--accel", "other"],
    ["--kernel", "k", "--vfio", "0000:00:20.0"],
    ["--kernel", "k", "--accel", "whpx", "--vfio", "0000:02:00.0"],
    ["--kernel", "k", "--tap", "tap0,script=x"],
    ["--kernel", "k", "--cpus", "0"],
  ]) {
    const r = run(args, "/usr/bin/false");
    assert.equal(r.status, 125, r.stderr);
  }
});
test("x86 passes explicit acceleration, device and boot options and propagates failures", (t) => {
  const exe = join(scratch(t), "qemu fixture");
  writeFileSync(exe, '#!/bin/sh\nprintf "%s\\n" "$@"\nexit 37\n', { mode: 0o700 });
  const kvm = run(
    [
      "--kernel",
      "k",
      "--cmdline",
      "console=ttyS0 quiet",
      "--initrd",
      "rd",
      "--tap",
      "tap1",
      "--vfio",
      "0000:02:00.0",
      "--vfio",
      "0000:02:00.1",
    ],
    exe,
  );
  assert.equal(kvm.status, 37, kvm.stderr);
  assert.match(kvm.stdout, /-accel\nkvm\n/);
  assert.match(kvm.stdout, /-kernel\nk\n-initrd\nrd\n-append\nconsole=ttyS0 quiet\n/);
  assert.match(kvm.stdout, /-netdev\ntap,id=net0,ifname=tap1,script=no,downscript=no\n/);
  assert.match(
    kvm.stdout,
    /-device\nvfio-pci,host=0000:02:00\.0\n-device\nvfio-pci,host=0000:02:00\.1\n/,
  );
  const whpx = run(["--accel", "whpx", "--disk", "C:\\VM Images\\boot.raw"], exe);
  assert.equal(whpx.status, 37, whpx.stderr);
  assert.match(whpx.stdout, /-accel\nwhpx\n/);
  assert.match(whpx.stdout, /-nic\nnone\n/);
  assert.ok(whpx.stdout.includes("file.filename=C:\\VM Images\\boot.raw"));
});
const accel = process.env.MICROVM_TEST_ACCEL ?? "tcg";
test("boot x86 guest with " + accel, (t) => {
  const exe =
    process.env.MICROVM_QEMU ??
    (accel === "whpx" ? "qemu-system-x86_64.exe" : "qemu-system-x86_64");
  if (spawnSync(exe, ["--version"]).error?.code === "ENOENT" && !process.env.MICROVM_TEST_ACCEL)
    return t.skip("install qemu-system-x86 to boot a guest");
  const disk = join(scratch(t), "boot, disk.raw");
  const image = Buffer.alloc(1024 * 1024);
  // Real mode: mov dx, COM1; mov al, byte; out dx, al. Reset via Q35 RST_CNT.
  const code = [0xba, 0xf8, 0x03];
  for (const c of Buffer.from("Blood x86 OK\n")) code.push(0xb0, c, 0xee);
  code.push(0xba, 0xf9, 0x0c, 0xb0, 0x06, 0xee, 0xf4, 0xeb, 0xfd);
  image.set(code);
  image.set([0x55, 0xaa], 510);
  writeFileSync(disk, image);
  const path =
    accel === "whpx"
      ? spawnSync("wslpath", ["-w", disk], { encoding: "utf8" }).stdout.trim()
      : disk;
  const r = run(["--disk", path, "--memory", "128", "--accel", accel], exe);
  assert.equal(r.status, 0, r.stderr);
  assert.match(r.stdout, /Blood x86 OK/);
  assert.deepEqual(readFileSync(disk), image);
});
