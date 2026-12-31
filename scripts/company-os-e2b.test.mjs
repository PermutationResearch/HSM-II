import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { runPilot } from "./company-os-e2b.mjs";

function fixture(t) {
  const output = mkdtempSync(join(tmpdir(), "e2b-pilot-"));
  t.after(() => rmSync(output, { recursive: true, force: true }));
  const binary = join(output, "pilot");
  // A minimal ELF header for the remote SDK double. Never executed locally.
  const image = Buffer.alloc(64);
  image.set([0x7f, 69, 76, 70, 2, 1]);
  image.writeUInt16LE(62, 18);
  writeFileSync(binary, image);
  return { output, binary };
}

function provider({ brokenUpload = false, passed = true } = {}) {
  const active = new Set();
  const created = [];
  return {
    active,
    created,
    async create(template, opts) {
      assert.equal(template, "base");
      assert.equal(opts.allowInternetAccess, false);
      assert.deepEqual(opts.network, { allowPublicTraffic: false, dnsServers: [] });
      assert.equal(opts.lifecycle.onTimeout, "kill");
      assert.ok(opts.timeoutMs > 0 && opts.timeoutMs <= 60_000);
      const sandboxId = "test-" + created.length;
      created.push(sandboxId);
      active.add(sandboxId);
      return {
        sandboxId,
        files: {
          async write(path, image) {
            assert.match(path, /^\/home\/user\//);
            assert.equal(image[0], 0x7f);
            if (brokenUpload) throw new Error("sensitive diagnostic");
          },
        },
        commands: {
          async run(command, { timeoutMs }) {
            assert.ok(
              command.includes(
                "exec /usr/bin/unshare --user --map-current-user --net --keep-caps --",
              ),
            );
            assert.ok(command.includes('ip link set lo up && exec "$@"'));
            assert.ok(command.includes("CARGO_NET_OFFLINE=true OTEL_SDK_DISABLED=true"));
            assert.ok(timeoutMs > 0 && timeoutMs < opts.timeoutMs);
            const [, n, variant, repeat] = command.match(
              /--case (\d+) --variant (baseline|candidate) --repeat (\d+)$/,
            );
            const result = { passed, n: Number(n), variant, repeat: Number(repeat) };
            return { stdout: JSON.stringify(result), exitCode: 0 };
          },
        },
        async kill() {
          return active.delete(sandboxId);
        },
      };
    },
  };
}

test("a real local fixture sees all 100 distinct assignments and no host credentials", (t) => {
  const { output, binary } = fixture(t);
  const executable = binary + ".sh";
  writeFileSync(
    executable,
    `#!/bin/sh
[ -z "$E2B_API_KEY" ] || exit 1
printf '{"passed":%s,"assignment":"%s-%s-%s"}\\n' "$([ "$4" = candidate ] && echo true || echo false)" "$2" "$4" "$6"
`,
    { mode: 0o700 },
  );
  execFileSync(
    process.execPath,
    ["scripts/company-os-e2b.mjs", "local", "--binary", executable, "--output", output],
    { env: { E2B_API_KEY: "test-placeholder" } },
  );
  const rows = readFileSync(join(output, "local.jsonl"), "utf8").trim().split("\n").map(JSON.parse);
  assert.equal(rows.length, 100);
  assert.equal(new Set(rows.map(({ result }) => result.assignment)).size, 100);
  for (const row of rows) {
    assert.equal(row.result.assignment, [row.case, row.variant, row.repeat].join("-"));
    assert.equal(row.result.passed, row.variant === "candidate");
  }
});

test("a successful smoke authorizes only the same binary, with 100 fresh sandboxes", async (t) => {
  const paths = fixture(t);
  const remote = provider();
  await runPilot({ ...paths, mode: "smoke" }, remote);
  const original = readFileSync(paths.binary);
  writeFileSync(paths.binary, Buffer.concat([original, Buffer.of(1)]));
  await assert.rejects(runPilot({ ...paths, mode: "batch" }, remote), /smoke/);
  assert.equal(remote.created.length, 1);
  writeFileSync(paths.binary, original);
  await runPilot({ ...paths, mode: "batch" }, remote);
  assert.equal(remote.created.length, 101);
  assert.equal(remote.active.size, 0);
  const rows = readFileSync(join(paths.output, "batch.jsonl"), "utf8")
    .trim()
    .split("\n")
    .map(JSON.parse);
  assert.equal(new Set(rows.map((r) => r.sandbox_id)).size, 100);
  for (const row of rows) {
    assert.deepEqual(row.result, {
      passed: true,
      n: row.case,
      variant: row.variant,
      repeat: row.repeat,
    });
  }
  await assert.rejects(runPilot({ ...paths, mode: "batch" }, remote), { code: "EEXIST" });
  assert.equal(remote.created.length, 101);
});

test("a failed candidate smoke cannot start a batch", async (t) => {
  const paths = fixture(t);
  const remote = provider({ passed: false });
  await assert.rejects(runPilot({ ...paths, mode: "smoke" }, remote), /candidate/);
  await assert.rejects(runPilot({ ...paths, mode: "batch" }, remote), /smoke/);
  assert.equal(remote.created.length, 1);
});

test("failed upload destroys the sandbox and suppresses remote error text", async (t) => {
  const remote = provider({ brokenUpload: true });
  await assert.rejects(runPilot({ ...fixture(t), mode: "smoke" }, remote), (err) => {
    assert.match(err.message, /upload/i);
    assert.doesNotMatch(err.message, /sensitive diagnostic/);
    return true;
  });
  assert.equal(remote.active.size, 0);
});
