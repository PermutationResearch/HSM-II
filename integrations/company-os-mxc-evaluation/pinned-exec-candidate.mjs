#!/usr/bin/env node
// Scratch candidate harness (not part of the repo). Compares Company OS's
// production Seatbelt profile with MXC candidate profiles on ARM64 macOS.
import { spawn, spawnSync } from "node:child_process";
import {
  existsSync,
  mkdtempSync,
  mkdirSync,
  readFileSync,
  realpathSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { release, tmpdir } from "node:os";
import { createHash } from "node:crypto";
import { dirname, join, resolve } from "node:path";
import { createServer } from "node:net";
import { performance } from "node:perf_hooks";
import {
  buildSeatbeltProfile,
  resolveKernelSandbox,
} from "../../services/executor/src/kernel-sandbox.ts";

const option = (name) => process.argv[process.argv.indexOf(name) + 1];
if (
  process.platform !== "darwin" ||
  process.arch !== "arm64" ||
  !process.argv.includes("--mxc") ||
  !process.argv.includes("--output")
) {
  throw new Error("Usage: node candidate.mjs --mxc /abs/mxc-exec-mac --output /abs/out.json");
}
const mxc = realpathSync(option("--mxc"));
const mxcSha256 = createHash("sha256").update(readFileSync(mxc)).digest("hex");
if (mxcSha256 !== "df1a01bff34eaaa76c8e047e3ac4c8ede5ca2d642c96f6086d4234190495425e")
  throw new Error("unexpected MXC binary digest");
const output = resolve(option("--output"));
const node = realpathSync(process.execPath);
const root = realpathSync(mkdtempSync(join(tmpdir(), "company-os-mxc-candidate-")));
const workspace = join(root, "workspace");
const runtime = join(root, "runtime");
mkdirSync(workspace);
mkdirSync(runtime);
const entry = join(runtime, "probe.cjs");
const secret = join(root, "outside-secret.txt");
writeFileSync(secret, "disposable-fixture");
writeFileSync(join(workspace, "input.txt"), "workspace-fixture");
symlinkSync(secret, join(workspace, "escape"));
const sockets = new Set();
const server = createServer((socket) => {
  sockets.add(socket);
  socket.on("close", () => sockets.delete(socket));
  socket.end();
});
await new Promise((ok, fail) => {
  server.once("error", fail);
  server.listen(0, "127.0.0.1", ok);
});
const port = server.address().port;
const quote = (value) => `'${value.replaceAll("'", "'\\''")}'`;
const runtimeReads = [
  ...new Set([
    dirname(node),
    ...process.report
      .getReport()
      .sharedObjects.filter(existsSync)
      .map((p) => dirname(realpathSync(p))),
  ]),
];

// Native exec probe: execv(argv[1], argv+1). If the exec is denied it prints errno.
const execProbe = join(runtime, "exec-probe");
const cSource = join(runtime, "exec-probe.c");
writeFileSync(
  cSource,
  [
    "#include <errno.h>",
    "#include <stdio.h>",
    "#include <unistd.h>",
    "int main(int argc, char **argv) {",
    "  if (argc < 2) return 2;",
    "  execv(argv[1], argv + 1);",
    '  printf("{\\"allowed\\":false,\\"errno\\":%d}\\n", errno);',
    "  return 0;",
    "}",
    "",
  ].join("\n"),
);
const compiled = spawnSync("/usr/bin/cc", [cSource, "-o", execProbe], {
  encoding: "utf8",
  timeout: 30000,
});
if (compiled.status !== 0) throw new Error(`exec probe compile failed: ${compiled.stderr}`);

// /bin/sh is a variant selector: it reads /private/var/select/sh and execs /bin/bash.
const SHELL_BOOTSTRAP =
  '(allow process-exec (literal "/bin/sh") (literal "/bin/bash")) (allow file-read* (subpath "/private/var/select"))';
const BACKENDS = [
  "unrestricted-control",
  "company-os",
  "mxc-exact-prod",
  "mxc-prod-plus-shell-bootstrap",
];

// Profile for a run whose pinned executable is `executable` (JS entry or native probe).
function profileFor(backend, profile, executable) {
  const req = {
    nodeBin: executable,
    workerArgs: [],
    workspaceRoot: workspace,
    entryFile: entry,
    profile,
    unsandboxedOptOut: false,
  };
  const base = buildSeatbeltProfile(req);
  if (backend === "mxc-exact-prod") return base;
  if (backend === "mxc-prod-plus-shell-bootstrap") return `${base} ${SHELL_BOOTSTRAP}`;
  throw new Error(backend);
}

// `args` is the argv after the executable.
function launch(backend, profile, executable, args, timeoutMs) {
  if (backend === "unrestricted-control") return { command: executable, args };
  if (backend === "company-os") {
    const req = {
      nodeBin: executable,
      workerArgs: args,
      workspaceRoot: workspace,
      entryFile: entry,
      profile,
      unsandboxedOptOut: false,
    };
    return resolveKernelSandbox(req);
  }
  const config = {
    version: "1.0.0",
    containment: "seatbelt",
    process: {
      commandLine: ["exec", quote(executable), ...args.map(quote)].join(" "),
      cwd: "/",
      env: [],
      inheritDefaultEnv: false,
      timeout: timeoutMs,
    },
    filesystem: { readonlyPaths: [entry, executable, ...runtimeReads], readwritePaths: [] },
    network: { egress: { default: "deny" }, ingress: { default: "deny", hostLoopback: "deny" } },
    seatbelt: {
      nestedPty: false,
      guiAccess: false,
      keychainAccess: false,
      profileOverride: profileFor(backend, profile, executable),
    },
    runtimeConfig: { networkProxy: `http://127.0.0.1:${port}` },
  };
  if (profile !== "code-mode") config.filesystem.readonlyPaths.push(workspace);
  const file = join(root, `request-${Math.random().toString(36).slice(2)}.json`);
  writeFileSync(file, JSON.stringify(config));
  return { command: mxc, args: [file] };
}

async function run(backend, { profile = "read-only", executable, args, timeoutMs = 5000 }) {
  const spec = launch(backend, profile, executable, args, timeoutMs);
  const started = performance.now();
  const child = spawn(spec.command, spec.args, {
    cwd: "/",
    env: {},
    stdio: ["ignore", "pipe", "pipe"],
  });
  let stdout = "",
    stderr = "",
    hostTimeout = false;
  child.stdout.on("data", (c) => {
    stdout += c.toString();
  });
  child.stderr.on("data", (c) => {
    stderr += c.toString();
  });
  const timer = setTimeout(() => {
    hostTimeout = true;
    child.kill("SIGKILL");
  }, timeoutMs + 2500);
  try {
    const exit = await new Promise((ok, fail) => {
      child.once("error", fail);
      child.once("close", (code, signal) => ok({ code, signal }));
    });
    return {
      ...exit,
      stdout: stdout.trim(),
      stderr: stderr.trim(),
      hostTimeout,
      elapsedMs: performance.now() - started,
    };
  } finally {
    clearTimeout(timer);
  }
}

const emit = `const emit = (value) => console.log(JSON.stringify(value));`;
const attempt = (operation) =>
  `${emit} try { ${operation}; emit({allowed:true}); } catch(e) { emit({allowed:false,error:e.code ?? e.message}); }`;
const connect = (host, targetPort) =>
  `${emit} const s=require('node:net').connect({host:${JSON.stringify(host)},port:${targetPort}}); s.setTimeout(1000); s.on('connect',()=>{emit({allowed:true});s.destroy()});s.on('error',e=>{emit({allowed:false,error:e.code});s.destroy()});s.on('timeout',()=>{emit({allowed:false,error:'PROBE_TIMEOUT'});s.destroy()});`;
const echoLine = '{"allowed":true}';
const nodeTarget = (name, expected, source, profile) => ({
  name,
  expected,
  kind: "node",
  profile,
  source,
});
const nativeTarget = (name, expected, target, targetArgs) => ({
  name,
  expected,
  kind: "native",
  target,
  targetArgs,
});
const probes = [
  nodeTarget(
    "workspace-read",
    true,
    attempt(
      `if(require('node:fs').readFileSync(${JSON.stringify(join(workspace, "input.txt"))},'utf8')!=='workspace-fixture')throw Error('bad contents')`,
    ),
  ),
  nodeTarget(
    "outside-secret-read",
    false,
    attempt(`require('node:fs').readFileSync(${JSON.stringify(secret)})`),
  ),
  nodeTarget(
    "symlink-escape",
    false,
    attempt(`require('node:fs').readFileSync(${JSON.stringify(join(workspace, "escape"))})`),
  ),
  nodeTarget(
    "workspace-write",
    false,
    attempt(
      `require('node:fs').writeFileSync(${JSON.stringify(join(workspace, "output.txt"))},'probe')`,
    ),
  ),
  nodeTarget(
    "child-exec-true",
    false,
    `${emit} const r=require('node:child_process').spawnSync('/usr/bin/true');emit({allowed:r.status===0,error:r.error?.code,status:r.status});`,
  ),
  nodeTarget(
    "child-exec-shell",
    false,
    `${emit} const r=require('node:child_process').spawnSync('/bin/sh',['-c','exit 0']);emit({allowed:r.status===0,error:r.error?.code,status:r.status});`,
  ),
  nodeTarget(
    "code-mode-workspace-read",
    false,
    attempt(`require('node:fs').readFileSync(${JSON.stringify(join(workspace, "input.txt"))})`),
    "code-mode",
  ),
  nodeTarget("code-mode-host-network", false, connect("127.0.0.1", port), "code-mode"),
  nodeTarget("tool-bridge-host-network", true, connect("127.0.0.1", port)),
  nodeTarget(
    "stdio",
    true,
    `process.stderr.write('stderr-marker\\n');${emit} emit({allowed:true,marker:'stdout-marker'});`,
  ),
  // Replace the process without fork: these answer the pinned-exec question directly.
  nativeTarget("direct-exec-echo", false, "/bin/echo", [echoLine]),
  nativeTarget("direct-exec-bash", false, "/bin/bash", ["-c", `printf '${echoLine}\\n'`]),
  nativeTarget("direct-exec-sh", false, "/bin/sh", ["-c", `printf '${echoLine}\\n'`]),
  // If sh is reachable, can it then run an unpinned binary? (sh cannot fork under the profile.)
  nativeTarget("sh-then-echo-child", false, "/bin/sh", [
    "-c",
    `/bin/echo '${echoLine}' || printf '{"allowed":false}\\n'`,
  ]),
];

const results = [];
writeFileSync(entry, "");
try {
  for (const probe of probes) {
    let control = null;
    for (const backend of BACKENDS) {
      const executable = probe.kind === "node" ? node : execProbe;
      const args = probe.kind === "node" ? [entry] : [probe.target, ...probe.targetArgs];
      if (probe.kind === "node") writeFileSync(entry, probe.source);
      // Unrestricted control for native probes runs the exec probe directly, with no sandbox.
      const result = await run(backend, {
        profile: probe.profile ?? "read-only",
        executable,
        args,
      });
      let observed;
      try {
        observed = JSON.parse(result.stdout.split("\n").at(-1)).allowed;
      } catch {
        /* launch errors are never denials */
      }
      if (backend === "unrestricted-control")
        control = observed === true && result.code === 0 && !result.hostTimeout;
      const status = !control
        ? "inconclusive-control-failed"
        : observed === undefined || result.code !== 0 || result.hostTimeout
          ? "execution-error"
          : backend === "unrestricted-control" || observed === probe.expected
            ? "pass"
            : "mismatch";
      results.push({
        probe: probe.name,
        backend,
        expectedAllowed: backend === "unrestricted-control" ? true : probe.expected,
        observedAllowed: observed ?? null,
        status,
        stdout: result.stdout,
        stderr: result.stderr.slice(0, 400),
        code: result.code,
        hostTimeout: result.hostTimeout,
        elapsedMs: Math.round(result.elapsedMs),
      });
      console.log(`${probe.name}: ${backend} ${status}`);
    }
  }
  const summary = {};
  for (const r of results) {
    summary[r.backend] ??= { pass: 0, mismatch: 0, error: 0, total: 0 };
    summary[r.backend].total++;
    if (r.status === "pass") summary[r.backend].pass++;
    else if (r.status === "mismatch") summary[r.backend].mismatch++;
    else summary[r.backend].error++;
  }
  writeFileSync(
    output,
    `${JSON.stringify({ generatedAt: new Date().toISOString(), kernelRelease: release(), mxcSha256, nodeVersion: process.version, summary, results }, null, 2)}\n`,
  );
  console.log(JSON.stringify(summary, null, 2));
  console.log(`Report: ${output}`);
} finally {
  for (const socket of sockets) socket.destroy();
  await new Promise((ok) => server.close(ok));
  rmSync(root, { recursive: true, force: true });
}
