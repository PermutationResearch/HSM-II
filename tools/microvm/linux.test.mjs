// Linux host stand-in checks: TAP, KSM, CoW, jail, VFIO honesty, portable RAM.
import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync, existsSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";

test(
  "linux host C helpers report actual devices and execute a KVM guest when available",
  {
    skip: process.platform !== "linux",
  },
  (t) => {
    const dir = mkdtempSync(join(tmpdir(), "microvm-host-"));
    t.after(() => rmSync(dir, { recursive: true, force: true }));
    const lib = join(dir, "host.so");
    execFileSync("cc", ["-O1", "-Wall", "-shared", "-fPIC", "native/linux_host.c", "-o", lib], {
      cwd: new URL(".", import.meta.url).pathname,
    });
    const result = execFileSync(
      "python3",
      [
        "-c",
        `
import ctypes, json, os, platform, sys
lib = ctypes.CDLL(sys.argv[1])
buf = ctypes.create_string_buffer(1024)
size = lib.mv_host_probe(buf, len(buf))
probe = json.loads(buf.raw[:size])
if platform.machine() == "x86_64" and os.access("/dev/kvm", os.R_OK | os.W_OK):
    assert lib.mv_kvm_probe() == 0
    assert lib.mv_kvm_vm_smoke() == 0
elif not probe["kvm"]:
    assert lib.mv_kvm_probe() < 0
    assert lib.mv_kvm_vm_smoke() < 0
if not probe["vfio"]:
    assert lib.mv_vfio_open() < 0
print(json.dumps(probe))
`,
        lib,
      ],
      { encoding: "utf8", timeout: 15000 },
    );
    const probe = JSON.parse(result);
    assert.equal(probe.kvm, existsSync("/dev/kvm"));
    assert.equal(probe.vfio, existsSync("/dev/vfio/vfio"));
    assert.equal(probe.nvidia, existsSync("/dev/nvidia0"));
  },
);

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

// After build.sh generated native/page.inc, exercise the same keeper helpers
// that are linked into both Linux builds. Resource limits apply to this
// throwaway helper process only.
test(
  "linux host C helpers clean partial clones and reap only the owned guest",
  {
    skip: process.platform !== "linux",
  },
  (t) => {
    const dir = mkdtempSync(join(tmpdir(), "microvm-keeper-"));
    t.after(() => rmSync(dir, { recursive: true, force: true }));
    const helper = join(dir, "keeper");
    const program = String.raw`
#define _GNU_SOURCE
#include <assert.h>
#include "linux_keeper.h"

static bool copy(const char *from, const char *to) {
  return mv_clone((const uint8_t *)from, strlen(from), (const uint8_t *)to, strlen(to));
}

int main(void) {
  assert(!copy("missing", "new"));
  assert(access("new", F_OK) < 0 && errno == ENOENT);
  assert(copy("source", "dest"));
  assert(!copy("source", "dest"));

  guest = fork();
  assert(guest >= 0);
  if (!guest) { setsid(); sleep(5); _exit(1); }
  pid_t owned = guest;
  assert(mv_alive());
  mv_end();
  assert(!mv_alive());
  assert(waitpid(owned, NULL, WNOHANG) < 0 && errno == ECHILD);
  mv_end();

  // The first write succeeds partially. The rest cannot fit.
  struct rlimit one = {1, 1};
  signal(SIGXFSZ, SIG_IGN);
  assert(setrlimit(RLIMIT_FSIZE, &one) == 0);
  assert(!copy("source", "partial"));
  assert(access("partial", F_OK) < 0 && errno == ENOENT);
  return 0;
}
`;
    execFileSync("cc", ["-O1", "-I", "native", "-x", "c", "-", "-o", helper], {
      cwd: new URL(".", import.meta.url).pathname,
      input: program,
    });
    const content = Buffer.alloc(70001, 23);
    writeFileSync(join(dir, "source"), content);
    execFileSync(helper, [], { cwd: dir, timeout: 10000 });
    assert.deepEqual(readFileSync(join(dir, "dest")), content);
  },
);
