// Exercise only the child-side readback. Never run systemd or write cgroups.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";

const source = readFileSync(new URL("./bt_limits_scope.blood", import.meta.url), "utf8");
const guard = source
  .match(/BT_SCOPE_GUARD: str = r##"([\s\S]*?)"##/)[1]
  .replace("/proc/self/cgroup", "./membership")
  .replace("/sys/fs/cgroup/", "./groups/");
const active = "0::/user.slice/run-fixture.scope";
const cases = [
  ["both caps", 2, 4294967296, "200000 100000", "4294967296", 0],
  ["alternate CPU period", 2, 0, "40000 20000", null, 0],
  ["memory only", 0, 1073741824, null, "1073741824", 0],
  ["controller absent", 1, 0, null, null, 125],
  ["unlimited CPU", 1, 0, "max 100000", null, 125],
  ["wrong CPU ratio", 2, 0, "500000 100000", null, 125],
  ["zero CPU period", 1, 0, "0 0", null, 125],
  ["unlimited memory", 0, 1073741824, null, "max", 125],
  ["wrong memory", 1, 1073741824, "100000 100000", "2147483648", 125],
  ["outside scope", 1, 0, "100000 100000", null, 125, "0::/user.slice"],
  ["invalid membership", 1, 0, "100000 100000", null, 125, "0::/../user.slice/run-fixture.scope"],
];
for (const [name, cpu, ram, quota, memory, status, membership = active] of cases) {
  test(name, { skip: process.platform === "win32" }, (t) => {
    const cwd = mkdtempSync(join(tmpdir(), "blood-limits-"));
    t.after(() => rmSync(cwd, { recursive: true, force: true }));
    const group = join(cwd, "groups/user.slice/run-fixture.scope");
    mkdirSync(group, { recursive: true });
    writeFileSync(join(cwd, "membership"), membership + "\n");
    if (quota) writeFileSync(join(group, "cpu.max"), quota + "\n");
    if (memory) writeFileSync(join(group, "memory.max"), memory + "\n");
    const literal = "literal $1 and spaces";
    const result = spawnSync(
      "/bin/sh",
      [
        "-c",
        guard,
        "blood-scope",
        String(cpu),
        String(ram),
        "--",
        "/usr/bin/printf",
        "%s",
        literal,
      ],
      { cwd, encoding: "utf8", timeout: 3000, env: { PATH: "/usr/bin:/bin" } },
    );
    assert.equal(result.status, status, result.stderr);
    assert.equal(result.stdout, status === 0 ? literal : "");
    if (status !== 0) assert.match(result.stderr, /No shell was started/);
  });
}
