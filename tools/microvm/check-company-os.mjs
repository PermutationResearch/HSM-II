// Opt-in Apple Virtualization integration test. Exercise the real Linux exec
// server and the repository's isolation probe without a running Company OS.
import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { createHash, generateKeyPairSync, randomUUID, sign } from "node:crypto";
import { once } from "node:events";
import { existsSync, mkdtempSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { connect } from "node:net";
import { join, resolve } from "node:path";
import test from "node:test";
import { setTimeout as delay } from "node:timers/promises";

const bin = process.env.MICROVM_BIN ?? join(import.meta.dirname, "microvm");
const kernel = process.env.HSM_VMON_KERNEL;
const guest = process.env.HSM_GUEST_EXECD;
const probeSource = resolve(
  import.meta.dirname,
  "../../crates/company-os-remote-exec/tests/fixtures/vm-probe/main.rs",
);
const digest = (bytes) => "sha256:" + createHash("sha256").update(bytes).digest("hex");

// Match VibemonProvider::initramfs and the newc writer in initramfs.rs.
function initrd(projection) {
  const parts = [];
  let inode = 0;
  function entry(name, mode, uid = 0, data = Buffer.alloc(0), major = 0, minor = 0) {
    const fields = [
      ++inode,
      mode,
      uid,
      uid,
      1,
      0,
      data.length,
      0,
      0,
      major,
      minor,
      name.length + 1,
      0,
    ];
    const header = Buffer.from(
      "070701" + fields.map((v) => v.toString(16).padStart(8, "0")).join("") + name + "\0",
    );
    parts.push(header, Buffer.alloc(-header.length & 3), data, Buffer.alloc(-data.length & 3));
  }
  for (const dir of ["dev", "proc", "sys", "sandbox"]) entry(dir, 0o40755);
  entry("dev/console", 0o20600, 0, undefined, 5, 1);
  entry("dev/null", 0o20666, 0, undefined, 1, 3);
  entry("init", 0o100755, 0, readFileSync(guest));
  for (const dir of ["workspace", "proposals", "tmp"]) entry("sandbox/" + dir, 0o40700, 1000);
  entry("sandbox/artifacts", 0o40755);
  entry("sandbox/memory", 0o40555);
  entry("sandbox/memory/projection.json", 0o100444, 0, projection);
  entry("TRAILER!!!", 0);
  return Buffer.concat(parts);
}

// A disposable issuer for this guest only. The VM host sees no private key.
function grant(privateKey, run_id, company_id) {
  const now = Math.floor(Date.now() / 1000);
  const schema = "hsm.company_os.run_capability_grant.v1";
  const bytes = Buffer.from(
    JSON.stringify({
      schema,
      grant_id: randomUUID(),
      company_id,
      principal: "agent:remote-lane-test",
      role: "worker",
      run_id,
      task_id: null,
      provider: "test",
      model: "test",
      scopes: ["company_os:tasks"],
      mcp_tools: [],
      workspace_roots: ["/sandbox/workspace"],
      command_prefixes: [],
      egress_domains: [],
      native_tools: [],
      allow_subagents: false,
      risk_ceiling: 0.65,
      policy_version: null,
      issued_at_unix: now,
      expires_at_unix: now + 60,
      delegable: false,
    }),
  );
  const signature = sign(null, Buffer.concat([Buffer.from(schema + "\0"), bytes]), privateKey);
  return bytes.toString("base64url") + "." + signature.toString("base64url");
}

// serial.rs uses one outstanding request and a guest clock update per frame.
async function frame(socket, body) {
  const header = Buffer.alloc(12);
  header.writeBigUInt64LE(BigInt(Date.now()));
  header.writeUInt32LE(body.length, 8);
  socket.write(Buffer.concat([header, body]));
  let bytes = Buffer.alloc(0);
  for await (const chunk of socket.iterator({ destroyOnReturn: false })) {
    bytes = Buffer.concat([bytes, chunk]);
    if (bytes.length < 4) continue;
    const size = bytes.readUInt32LE();
    assert.ok(size <= 64 * 1024 * 1024, "unexpected response frame length " + size);
    if (bytes.length >= size + 4) {
      assert.equal(bytes.length, size + 4);
      return bytes.subarray(4);
    }
  }
  throw new Error("guest disconnected before replying");
}

test(
  "a Company OS guest enforces run grants and isolates the uploaded command",
  { timeout: 65_000 },
  async () => {
    assert.ok(kernel && guest, "set HSM_VMON_KERNEL and HSM_GUEST_EXECD");
    const dir = mkdtempSync("/tmp/companyos-vm-");
    const path = join(dir, "guest.sock");
    const run = randomUUID(),
      company = randomUUID();
    const { publicKey, privateKey } = generateKeyPairSync("ed25519");
    const key = Buffer.from(publicKey.export({ format: "jwk" }).x, "base64url").toString("base64");
    const memory = Buffer.from(
      JSON.stringify(
        {
          schema: "hsm.company_os.sandbox_memory_projection.v1",
          company_id: company,
          run_id: run,
          entries: [
            {
              id: "mem-1",
              scope: "shared",
              content: "Invoices over 5k need two approvers",
              provenance: "company_memory:mem-1",
            },
          ],
        },
        null,
        2,
      ),
    );
    let socket, child, closed;
    try {
      const probe = join(dir, "probe");
      execFileSync("rustc", [
        "--edition",
        "2021",
        "-O",
        "--target",
        "aarch64-unknown-linux-musl",
        "-C",
        "linker=rust-lld",
        "-o",
        probe,
        probeSource,
      ]);
      const archive = join(dir, "initrd");
      writeFileSync(archive, initrd(memory));
      const cmdline =
        "console=ttyS0 quiet reboot=t panic=-1 rdinit=/init -- --guest true --root /sandbox " +
        `--command-uid 1000 --run-id ${run} --company-id ${company} --verifying-key base64:${key} --max-lifetime-secs 45`;
      child = spawn(
        bin,
        [
          "vmm",
          "--kernel",
          kernel,
          "--initrd",
          archive,
          "--cmdline",
          cmdline,
          "--cpus",
          "2",
          "--mem",
          "512",
          "--timeout-secs",
          "45",
          "--rng",
          "--console-agent",
          "--agent-sock",
          path,
        ],
        { env: {}, stdio: ["ignore", "ignore", "inherit"] },
      );
      closed = once(child, "close");
      const deadline = Date.now() + 30000;
      while (!existsSync(path)) {
        assert.equal(child.exitCode, null, "VM exited during boot");
        assert.ok(Date.now() < deadline, "no guest socket within 30 seconds");
        await delay(10);
      }
      assert.equal(statSync(path).mode & 0o077, 0);
      socket = connect(path);
      await once(socket, "connect");
      assert.equal((await frame(socket, Buffer.alloc(0))).length, 0);
      const token = grant(privateKey, run, company);
      async function call(method, route, status, body = Buffer.alloc(0), authorization = token) {
        const auth = authorization ? "Authorization: Bearer " + authorization + "\r\n" : "";
        const header = Buffer.from(
          `${method} ${route} HTTP/1.1\r\nHost: guest\r\n${auth}Content-Length: ${body.length}\r\n\r\n`,
        );
        const response = (await frame(socket, Buffer.concat([header, body]))).toString();
        assert.equal(Number(response.split(" ", 2)[1]), status, method + " " + route);
        return JSON.parse(response.slice(response.indexOf("\r\n\r\n") + 4));
      }
      await call("GET", "/v1/health", 401, undefined, "");
      await call("GET", "/v1/health", 403, undefined, grant(privateKey, randomUUID(), company));
      const health = await call("GET", "/v1/health", 200);
      assert.equal(health.memory_projection_digest, digest(memory));
      const bytes = readFileSync(probe),
        artifact = digest(bytes);
      await call("PUT", "/v1/artifacts/" + artifact, 201, bytes);
      const result = await call(
        "POST",
        "/v1/exec",
        200,
        Buffer.from(JSON.stringify({ artifact, args: [probeSource], timeout_ms: 10000 })),
      );
      assert.equal(result.exit_status, 7);
      assert.deepEqual(Buffer.from(result.stdout_b64, "base64").toString().trim().split("\n"), [
        "uid=1000",
        "root=dev,init,proc,root,sandbox,sys",
        "network_cards=0",
        "network_connect=false",
        "host_path=false",
        "workspace_write=true",
        "memory_read=true",
        "memory_write=false",
        "server_write=false",
      ]);
      await call("POST", "/v1/shutdown", 200);
      socket.end();
      assert.deepEqual(await closed, [0, null]);
      assert.equal(existsSync(path), false);
    } finally {
      socket?.destroy();
      if (child && child.exitCode === null) child.kill("SIGKILL");
      await closed;
      rmSync(dir, { recursive: true, force: true });
    }
  },
);
