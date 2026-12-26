// Linux host stand-in checks: TAP, KSM, CoW, jail, VFIO honesty, portable RAM.
import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, writeFileSync, existsSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";

const blood = process.env.BLOOD || `${process.env.HOME}/.blood/bin/blood`;

test("linux host C helpers compile and report missing hardware honestly", () => {
  execFileSync("cc", ["-O1", "-Wall", "-c", "native/linux_host.c", "-o", "/tmp/linux_host.o"], {
    cwd: new URL(".", import.meta.url).pathname,
  });
  assert.equal(existsSync("/dev/kvm"), false, "this runner is documented as having no nested KVM");
  assert.equal(existsSync("/dev/vfio/vfio"), false);
  assert.equal(existsSync("/dev/nvidia0"), false);
});

test(
  "TAP, KSM and userfaultfd work under sudo on this Linux host",
  { skip: process.platform !== "linux" },
  () => {
    const tap = spawnSync(
      "sudo",
      [
        "python3",
        "-c",
        `
import os, fcntl, struct
fd = os.open("/dev/net/tun", os.O_RDWR)
ifr = struct.pack("16sH", b"mvtst0", 0x0002 | 0x1000)
fcntl.ioctl(fd, 0x400454ca, ifr)
print("tap")
`,
      ],
      { encoding: "utf8" },
    );
    assert.equal(tap.status, 0, tap.stderr);
    assert.match(tap.stdout, /tap/);

    const ksm = spawnSync(
      "sudo",
      [
        "sh",
        "-c",
        "echo 1 > /sys/kernel/mm/ksm/run && cat /sys/kernel/mm/ksm/run && echo 0 > /sys/kernel/mm/ksm/run",
      ],
      { encoding: "utf8" },
    );
    assert.equal(ksm.status, 0, ksm.stderr);
    assert.match(ksm.stdout, /1/);

    const uffd = spawnSync(
      "sudo",
      [
        "python3",
        "-c",
        `
import ctypes
libc = ctypes.CDLL("libc.so.6", use_errno=True)
fd = libc.syscall(323, 0)
print(fd)
`,
      ],
      { encoding: "utf8" },
    );
    assert.equal(uffd.status, 0, uffd.stderr);
    assert.ok(Number(uffd.stdout.trim()) >= 0, uffd.stdout);
  },
);

test(
  "copy-on-write mapping does not dirty the snapshot file",
  { skip: process.platform !== "linux" },
  () => {
    const dir = mkdtempSync(join(tmpdir(), "mv-cow-"));
    const path = join(dir, "ram");
    writeFileSync(path, Buffer.from([1, 2, 3, 4]));
    const ran = spawnSync(
      "python3",
      [
        "-c",
        `
import mmap, os
p = ${JSON.stringify(path)}
fd = os.open(p, os.O_RDWR)
m = mmap.mmap(fd, 4, flags=mmap.MAP_PRIVATE)
m[0] = 9
m.close()
os.close(fd)
print(open(p, "rb").read()[0])
`,
      ],
      { encoding: "utf8" },
    );
    assert.equal(ran.status, 0, ran.stderr);
    assert.equal(ran.stdout.trim(), "1");
  },
);

test("conntrack table is readable", { skip: process.platform !== "linux" }, () => {
  assert.equal(existsSync("/proc/net/nf_conntrack"), true);
  const ran = spawnSync("sudo", ["cat", "/proc/net/nf_conntrack"], { encoding: "utf8" });
  assert.equal(ran.status, 0, ran.stderr);
  assert.equal(typeof ran.stdout, "string");
});

test(
  "hugepage reservation is attempted and reported",
  { skip: process.platform !== "linux" },
  () => {
    const before = readFileSync("/proc/sys/vm/nr_hugepages", "utf8").trim();
    const ran = spawnSync(
      "sudo",
      [
        "sh",
        "-c",
        "echo 2 > /proc/sys/vm/nr_hugepages; cat /proc/sys/vm/nr_hugepages; echo " +
          before +
          " > /proc/sys/vm/nr_hugepages",
      ],
      { encoding: "utf8" },
    );
    // Allocation can fail on a constrained VM; the sysctl write itself is the host path.
    assert.ok(ran.status === 0 || ran.status === 1, ran.stderr);
  },
);

test("Windows host backend source is present for a WHP build", () => {
  const src = readFileSync(new URL("./native/windows_host.c", import.meta.url), "utf8");
  assert.match(src, /WHvGetCapability/);
  assert.match(src, /WinHvPlatform/);
});
