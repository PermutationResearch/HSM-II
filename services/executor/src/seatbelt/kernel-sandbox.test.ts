import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import test from "node:test";
import { resolveKernelSandbox } from "../kernel-sandbox.js";
import { NODE_BIN, workspace, existsSyncFor } from "../kernel-sandbox-fixture.js";

assert.equal(process.platform, "darwin", "Seatbelt cases require a macOS runner");

// The load-bearing tests: prove the KERNEL profile blocks escape even with NO
// Node --permission flags (a deliberately weakened application layer). These
// run only where Seatbelt exists.
test("kernel profile blocks reading outside the workspace with no Node permission flags", () => {
  const ws = workspace();
  const decision = resolveKernelSandbox({
    nodeBin: NODE_BIN,
    // Deliberately weakened: NO --permission, NO --allow-fs-read. Only the
    // kernel profile stands between this worker and the secret.
    workerArgs: ["-e", `require('node:fs').readFileSync(${JSON.stringify(ws.outside)}, 'utf8')`],
    workspaceRoot: ws.root,
    entryFile: ws.entry,
    profile: "workspace",
    platform: "darwin",
  });
  const result = spawnSync(decision.command, decision.args, { encoding: "utf8" });
  // The launcher itself must have run (no ENOENT), or the denial is vacuous.
  assert.equal(result.error, undefined, `sandbox-exec must be spawnable: ${result.error?.message}`);
  assert.notEqual(
    result.status,
    0,
    "reading outside the workspace must fail under the kernel profile",
  );
  assert.doesNotMatch(
    result.stdout ?? "",
    /TOP SECRET/,
    "secret content must never reach the worker",
  );
  // A genuine Seatbelt denial surfaces as an EPERM/operation-not-permitted,
  // distinguishing it from an unrelated crash.
  assert.match(
    result.stderr ?? "",
    /not permitted|EPERM|deny/i,
    `expected a sandbox denial, got: ${result.stderr}`,
  );
});

test("kernel profile permits reading inside the workspace", () => {
  const ws = workspace();
  const inside = join(ws.root, "allowed.txt");
  writeFileSync(inside, "workspace-visible\n");
  const decision = resolveKernelSandbox({
    nodeBin: NODE_BIN,
    workerArgs: [
      "-e",
      `process.stdout.write(require('node:fs').readFileSync(${JSON.stringify(inside)}, 'utf8'))`,
    ],
    workspaceRoot: ws.root,
    entryFile: ws.entry,
    profile: "workspace",
    platform: "darwin",
  });
  const result = spawnSync(decision.command, decision.args, { encoding: "utf8" });
  assert.equal(result.status, 0, result.stderr);
  assert.match(result.stdout ?? "", /workspace-visible/);
});

test("read-only profile denies writing into the workspace", () => {
  const ws = workspace();
  const target = join(ws.root, "should-not-write.txt");
  const decision = resolveKernelSandbox({
    nodeBin: NODE_BIN,
    workerArgs: ["-e", `require('node:fs').writeFileSync(${JSON.stringify(target)}, 'x')`],
    workspaceRoot: ws.root,
    entryFile: ws.entry,
    profile: "read-only",
    platform: "darwin",
  });
  const result = spawnSync(decision.command, decision.args, { encoding: "utf8" });
  assert.equal(result.error, undefined, `sandbox-exec must be spawnable: ${result.error?.message}`);
  assert.notEqual(result.status, 0, "read-only profile must deny workspace writes");
  // A genuine Seatbelt write denial, not an unrelated crash (mirrors the
  // read-denial test's assertion for symmetry).
  assert.match(
    result.stderr ?? "",
    /not permitted|EPERM|deny/i,
    `expected a sandbox denial, got: ${result.stderr}`,
  );
  assert.equal(existsSyncFor(target), false, "the ungoverned file must not exist");
});

test("network is denied under the kernel profile", () => {
  const ws = workspace();
  const decision = resolveKernelSandbox({
    nodeBin: NODE_BIN,
    workerArgs: [
      "-e",
      `const s=require('node:net').connect(53,'1.1.1.1');s.on('error',()=>process.exit(7));s.on('connect',()=>process.exit(0));setTimeout(()=>process.exit(7),2000);`,
    ],
    workspaceRoot: ws.root,
    entryFile: ws.entry,
    profile: "workspace",
    platform: "darwin",
  });
  const result = spawnSync(decision.command, decision.args, { encoding: "utf8" });
  assert.equal(result.error, undefined, `sandbox-exec must be spawnable: ${result.error?.message}`);
  assert.notEqual(result.status, 0, "outbound network must be denied");
});

test("localhost TCP egress is permitted while external egress is denied", async () => {
  // Raw-socket proof that the kernel profile PERMITS loopback TCP. The
  // HTTP-layer proof (fetch under the full worker flag set) is the separate
  // promotion test below; the historical "Node HTTP hangs under sandbox-exec"
  // quirk no longer reproduces now the profile grants the mDNSResponder
  // mach-lookup getaddrinfo needs.
  const { createServer } = await import("node:net");
  const server = createServer((socket) => socket.end());
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const address = server.address();
  const port = typeof address === "object" && address ? address.port : 0;
  try {
    const ws = workspace();
    const decision = resolveKernelSandbox({
      nodeBin: NODE_BIN,
      workerArgs: [
        "-e",
        `const s=require('node:net').connect(${port},'127.0.0.1');s.on('connect',()=>process.exit(0));s.on('error',()=>process.exit(9));setTimeout(()=>process.exit(8),3000);`,
      ],
      workspaceRoot: ws.root,
      entryFile: ws.entry,
      profile: "workspace",
      platform: "darwin",
    });
    const result = spawnSync(decision.command, decision.args, { encoding: "utf8" });
    assert.equal(
      result.error,
      undefined,
      `sandbox-exec must be spawnable: ${result.error?.message}`,
    );
    assert.equal(result.status, 0, `localhost TCP egress must be permitted: ${result.stderr}`);
  } finally {
    server.close();
  }
});

test("HTTP over loopback works under the kernel profile with full worker flags", async () => {
  // Promotion evidence (bead hsm-executor-kernel-sandbox-http-linux-nk0,
  // macOS half): the preamble's real HTTP client (fetch/undici) completes a
  // loopback request under the exact production posture — the kernel profile
  // plus Node's --permission flag set. This retires the historical
  // "HTTP-under-Seatbelt" caveat with a pinned proof instead of a note.
  //
  // MUST use async spawn: spawnSync blocks this process's event loop, so an
  // in-process HTTP server could never send its response — which mimics a
  // sandbox hang and is very likely the origin of the old quirk report (raw
  // net.connect "passed" only because the TCP handshake completes in the
  // kernel's listen backlog without userspace).
  const { createServer } = await import("node:http");
  const server = createServer((_req, res) => res.end("kernel-http-ok"));
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const address = server.address();
  const port = typeof address === "object" && address ? address.port : 0;
  try {
    const ws = workspace();
    const probe = join(ws.root, "fetch-probe.mjs");
    writeFileSync(
      probe,
      `const res = await fetch('http://127.0.0.1:${port}/', { signal: AbortSignal.timeout(5000) });
` +
        `const body = await res.text();
` +
        `if (!res.ok || body !== 'kernel-http-ok') process.exit(9);
`,
    );
    const decision = resolveKernelSandbox({
      nodeBin: NODE_BIN,
      workerArgs: [
        "--permission",
        "--no-addons",
        "--disallow-code-generation-from-strings",
        `--allow-fs-read=${probe}`,
        probe,
      ],
      workspaceRoot: ws.root,
      entryFile: probe,
      profile: "read-only",
      platform: "darwin",
    });
    const { spawn } = await import("node:child_process");
    const child = spawn(decision.command, decision.args, { stdio: ["ignore", "pipe", "pipe"] });
    let stderr = "";
    child.stderr.on("data", (chunk: Buffer) => {
      stderr += chunk.toString();
    });
    const status = await new Promise<number | null>((resolve) => {
      const timer = setTimeout(() => {
        child.kill("SIGKILL");
        resolve(-1);
      }, 15_000);
      child.on("exit", (code) => {
        clearTimeout(timer);
        resolve(code);
      });
    });
    assert.equal(status, 0, `loopback HTTP must complete under the kernel profile: ${stderr}`);
  } finally {
    server.close();
  }
});

test("code-mode kernel profile denies localhost TCP egress", async () => {
  const { createServer } = await import("node:net");
  const server = createServer((socket) => socket.end());
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const address = server.address();
  const port = typeof address === "object" && address ? address.port : 0;
  try {
    const ws = workspace();
    const decision = resolveKernelSandbox({
      nodeBin: NODE_BIN,
      workerArgs: [
        "-e",
        `const s=require('node:net').connect(${port},'127.0.0.1');s.on('connect',()=>process.exit(0));s.on('error',()=>process.exit(9));setTimeout(()=>process.exit(8),3000);`,
      ],
      workspaceRoot: ws.root,
      entryFile: ws.entry,
      profile: "code-mode",
      platform: "darwin",
    });
    const result = spawnSync(decision.command, decision.args, { encoding: "utf8" });
    assert.equal(result.error, undefined);
    assert.notEqual(result.status, 0, "code-mode must not reach localhost directly");
  } finally {
    server.close();
  }
});
