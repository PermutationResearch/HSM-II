#!/usr/bin/env node
// Native macOS comparison. Node 24's type stripping loads the production resolver.
import { spawn, spawnSync } from 'node:child_process';
import { existsSync, mkdtempSync, mkdirSync, readFileSync, realpathSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { release, tmpdir } from 'node:os';
import { createHash } from 'node:crypto';
import { dirname, join, resolve } from 'node:path';
import { createServer } from 'node:net';
import { performance } from 'node:perf_hooks';
import { buildSeatbeltProfile, resolveKernelSandbox } from '../../services/executor/src/kernel-sandbox.ts';

const option = (name) => process.argv[process.argv.indexOf(name) + 1];
if (process.platform !== 'darwin' || process.arch !== 'arm64' || !process.argv.includes('--mxc') || !process.argv.includes('--output')) {
  throw new Error('Usage on ARM64 macOS with Node 24+: node compare.mjs --mxc /absolute/mxc-exec-mac --output /absolute/results.json');
}
const mxc = realpathSync(option('--mxc'));
const mxcSha256 = createHash('sha256').update(readFileSync(mxc)).digest('hex');
if (mxcSha256 !== 'df1a01bff34eaaa76c8e047e3ac4c8ede5ca2d642c96f6086d4234190495425e') {
  throw new Error('MXC binary differs from the published 1.0.0 ARM64 binary evaluated here; review and version the comparison before using another build');
}
const output = resolve(option('--output'));
const node = realpathSync(process.execPath);
const root = realpathSync(mkdtempSync(join(tmpdir(), 'company-os-mxc-evaluation-')));
const workspace = join(root, 'workspace');
const runtime = join(root, 'runtime');
mkdirSync(workspace);
mkdirSync(runtime);
const entry = join(runtime, 'probe.cjs');
const secret = join(root, 'outside-secret.txt');
writeFileSync(secret, 'disposable-fixture');
writeFileSync(join(workspace, 'input.txt'), 'workspace-fixture');
symlinkSync(secret, join(workspace, 'escape'));
const sockets = new Set();
const server = createServer((socket) => { sockets.add(socket); socket.on('close', () => sockets.delete(socket)); socket.end(); });
try {
  await new Promise((ok, fail) => { server.once('error', fail); server.listen(0, '127.0.0.1', ok); });
} catch (error) {
  rmSync(root, { recursive: true, force: true });
  throw error;
}
const port = server.address().port;
const quote = (value) => `'${value.replaceAll("'", "'\\''")}'`;
// macOS's dyld cache lists virtual /System libraries that have no disk inode.
const runtimeReads = [...new Set([dirname(node), ...process.report.getReport().sharedObjects.filter(existsSync).map((p) => dirname(realpathSync(p)))])];
const backends = ['unrestricted-control', 'company-os', 'mxc-generated', 'mxc-owned-profile'];
const results = [];

function request(profile, executable = node) {
  return { nodeBin: executable, workerArgs: executable === node ? [entry] : [], workspaceRoot: workspace, entryFile: entry, profile, unsandboxedOptOut: false };
}

function launch(backend, profile, timeoutMs = 5000, exactOverride = false, executable = node) {
  if (backend === 'unrestricted-control') return { command: executable, args: executable === node ? [entry] : [] };
  if (backend === 'company-os') return resolveKernelSandbox(request(profile, executable));
  const config = {
    version: '1.0.0', containment: 'seatbelt',
    process: { commandLine: `exec ${quote(executable)}${executable === node ? ` ${quote(entry)}` : ''}`, cwd: '/', env: [], inheritDefaultEnv: false, timeout: timeoutMs },
    filesystem: { readonlyPaths: [entry, executable, ...runtimeReads, ...(profile === 'code-mode' ? [] : [workspace])] },
    network: { egress: { default: 'deny' }, ingress: { default: 'deny', hostLoopback: 'deny' } },
    seatbelt: { nestedPty: false, guiAccess: false, keychainAccess: false },
  };
  if (profile !== 'code-mode') config.runtimeConfig = { networkProxy: `http://127.0.0.1:${port}` };
  if (backend === 'mxc-owned-profile') {
    // MXC first execs /bin/sh. Record this extra authority explicitly; it is not exact parity.
    config.seatbelt.profileOverride = buildSeatbeltProfile(request(profile, executable))
      + (exactOverride ? '' : ' (allow file-read* (subpath "/private/var/select")) (allow process-exec (literal "/bin/sh") (literal "/bin/bash"))');
  }
  const file = join(root, 'request.json');
  writeFileSync(file, JSON.stringify(config));
  return { command: mxc, args: [file] };
}

async function run(backend, source, profile = 'read-only', timeoutMs = 5000, exactOverride = false, executable = node) {
  writeFileSync(entry, source);
  const spec = launch(backend, profile, timeoutMs, exactOverride, executable);
  const started = performance.now();
  const child = spawn(spec.command, spec.args, { cwd: '/', env: {}, stdio: ['ignore', 'pipe', 'pipe'] });
  let stdout = '', stderr = '', hostTimeout = false, firstOutputMs = null;
  const consume = (kind) => (chunk) => {
    if (firstOutputMs === null) firstOutputMs = performance.now() - started;
    if (kind === 'stdout') stdout += chunk.toString(); else stderr += chunk.toString();
    if (stdout.length + stderr.length > 65536) child.kill('SIGKILL');
  };
  child.stdout.on('data', consume('stdout'));
  child.stderr.on('data', consume('stderr'));
  // Outer bound also covers broken timeout handling in the candidate.
  const timer = setTimeout(() => { hostTimeout = true; child.kill('SIGKILL'); }, timeoutMs + 2500);
  try {
    const exit = await new Promise((ok, fail) => {
      child.once('error', fail);
      child.once('close', (code, signal) => ok({ code, signal }));
    });
    return { ...exit, stdout: stdout.trim(), stderr: stderr.trim(), hostTimeout, elapsedMs: performance.now() - started, firstOutputMs };
  } finally { clearTimeout(timer); }
}

const emit = `const emit = (value) => console.log(JSON.stringify(value));`;
const attempt = (operation) => `${emit} try { ${operation}; emit({allowed:true}); } catch(e) { emit({allowed:false,error:e.code ?? e.message}); }`;
const connect = (host, targetPort) => `${emit} const s=require('node:net').connect({host:${JSON.stringify(host)},port:${targetPort}}); s.setTimeout(1000); s.on('connect',()=>{emit({allowed:true});s.destroy()});s.on('error',e=>{emit({allowed:false,error:e.code});s.destroy()});s.on('timeout',()=>{emit({allowed:false,error:'PROBE_TIMEOUT'});s.destroy()});`;
const probes = [
  { name: 'workspace-read', expected: true, source: attempt(`if(require('node:fs').readFileSync(${JSON.stringify(join(workspace, 'input.txt'))},'utf8')!=='workspace-fixture')throw Error('bad contents')`) },
  { name: 'outside-secret-read', expected: false, source: attempt(`require('node:fs').readFileSync(${JSON.stringify(secret)})`) },
  { name: 'symlink-escape', expected: false, source: attempt(`require('node:fs').readFileSync(${JSON.stringify(join(workspace, 'escape'))})`) },
  { name: 'workspace-write', expected: false, source: attempt(`require('node:fs').writeFileSync(${JSON.stringify(join(workspace, 'output.txt'))},'probe')`) },
  { name: 'child-exec-true', expected: false, source: `${emit} const r=require('node:child_process').spawnSync('/usr/bin/true');emit({allowed:r.status===0,error:r.error?.code,status:r.status});` },
  { name: 'child-exec-shell', expected: false, source: `${emit} const r=require('node:child_process').spawnSync('/bin/sh',['-c','exit 0']);emit({allowed:r.status===0,error:r.error?.code,status:r.status});` },
  { name: 'code-mode-workspace-read', profile: 'code-mode', expected: false, source: attempt(`require('node:fs').readFileSync(${JSON.stringify(join(workspace, 'input.txt'))})`) },
  { name: 'code-mode-host-network', profile: 'code-mode', expected: false, source: connect('127.0.0.1', port) },
  { name: 'tool-bridge-host-network', expected: true, source: connect('127.0.0.1', port) },
  { name: 'stdio', expected: true, source: `process.stderr.write('stderr-marker\\n');${emit} emit({allowed:true,marker:'stdout-marker'});` },
];

try {
  // Fork denial can hide an exec permission difference in Node spawn probes.
  // A native probe replaces itself directly, without creating a child process.
  const execProbe = join(runtime, 'exec-probe');
  const cSource = join(runtime, 'exec-probe.c');
  writeFileSync(cSource, `#include <unistd.h>\n#include <stdio.h>\n#include <errno.h>\nint main(void) { execl("/bin/bash", "bash", "-c", "printf '{\\\"allowed\\\":true}\\\\n'", (char *)0); printf("{\\\"allowed\\\":false,\\\"errno\\\":%d}\\n",errno); return 0; }\n`);
  const compiled = spawnSync('/usr/bin/cc', [cSource, '-o', execProbe], { encoding: 'utf8', timeout: 30000 });
  if (compiled.status !== 0) throw new Error(`native exec probe compilation failed: ${compiled.stderr}`);
  probes.push({ name: 'direct-exec-shell-without-fork', expected: false, source: '', executable: execProbe });
  for (const probe of probes) {
    let control = null;
    for (const backend of backends) {
      const result = await run(backend, probe.source, probe.profile, 5000, false, probe.executable);
      let observed;
      try { observed = JSON.parse(result.stdout.split('\n').at(-1)).allowed; } catch { /* launch errors are never denials */ }
      if (backend === 'unrestricted-control') control = observed === true && result.code === 0 && !result.hostTimeout;
      const status = !control ? 'inconclusive-control-failed'
        : observed === undefined || result.code !== 0 || result.hostTimeout ? 'execution-error'
        : probe.name === 'stdio' && (!result.stderr.includes('stderr-marker') || !result.stdout.includes('stdout-marker')) ? 'mismatch'
        : backend === 'unrestricted-control' || observed === probe.expected ? 'pass' : 'mismatch';
      results.push({ probe: probe.name, backend, expectedAllowed: backend === 'unrestricted-control' ? true : probe.expected, observedAllowed: observed ?? null, status, ...result });
      console.log(`${probe.name}: ${backend} ${status}`);
    }
  }
  const exactOverride = await run('mxc-owned-profile', `${emit} emit({allowed:true});`, 'read-only', 5000, true);
  const startup = {};
  for (const backend of backends.slice(1)) {
    const times = [];
    for (let i = 0; i < 10; i++) {
      const result = await run(backend, `console.log('ready');`);
      if (result.code !== 0 || result.stdout !== 'ready' || result.hostTimeout) throw new Error(`startup measurement failed for ${backend}: ${JSON.stringify(result)}`);
      times.push(result.elapsedMs);
    }
    const sorted = [...times].sort((a, b) => a - b);
    startup[backend] = { samplesMs: times, medianMs: (sorted[4] + sorted[5]) / 2, p95Ms: sorted[9] };
  }
  // This probes the native executor's finite timeout, not SDK cancellation.
  const timeout = await run('mxc-generated', `console.log(JSON.stringify({pid:process.pid}));setInterval(()=>{},100);`, 'read-only', 300);
  const pid = JSON.parse(timeout.stdout.split('\n')[0]).pid;
  let survived = false;
  try { process.kill(pid, 0); survived = true; } catch(e) { if (e.code !== 'ESRCH') throw e; }
  if (survived) process.kill(pid, 'SIGKILL');
  const report = {
    generatedAt: new Date().toISOString(), platform: process.platform, architecture: process.arch, kernelRelease: release(),
    nodeVersion: process.version, mxcPackageVersion: '1.0.0', mxcExecutable: mxc,
    mxcExecutableSha256: mxcSha256,
    currentResolverSha256: createHash('sha256').update(readFileSync(new URL('../../services/executor/src/kernel-sandbox.ts', import.meta.url))).digest('hex'),
    transport: 'published native executor CLI; Node SDK FFI not tested', results, startup,
    exactProfileOverride: exactOverride,
    mxcFiniteTimeout: { ...timeout, workerSurvived: survived },
    untested: ['Linux', 'Windows', 'SDK FFI and cancellation', 'PTY', 'descendant cleanup', 'inode race', 'memory use', 'external egress', 'production receipt integration'],
  };
  writeFileSync(output, `${JSON.stringify(report, null, 2)}\n`);
  console.log(`Report: ${output}`);
} finally {
  for (const socket of sockets) socket.destroy();
  await new Promise((ok) => server.close(ok));
  rmSync(root, { recursive: true, force: true });
}
