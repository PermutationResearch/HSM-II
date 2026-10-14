#!/usr/bin/env node
// Evaluation only: never selected by a production sandbox resolver.
import { spawnSync } from 'node:child_process';
import { readFileSync, mkdtempSync, mkdirSync, realpathSync, writeFileSync, rmSync } from 'node:fs';
import { tmpdir, release } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { pathToFileURL } from 'node:url';
import { performance } from 'node:perf_hooks';
import { createServer } from 'node:net';

function option(name) {
  const index = process.argv.indexOf(name);
  if (index < 0 || !process.argv[index + 1]) throw new Error(`Missing ${name}`);
  return process.argv[index + 1];
}
const sdkRoot = realpathSync(option('--sdk-root'));
const output = resolve(option('--output'));
const pkg = JSON.parse(readFileSync(join(sdkRoot, 'package.json'), 'utf8'));
if (pkg.name !== '@microsoft/mxc-sdk' || pkg.version !== '1.0.0') throw new Error('This evaluation is pinned to @microsoft/mxc-sdk 1.0.0');
const backends = { darwin: 'seatbelt', linux: 'bubblewrap', win32: 'processcontainer' };
const backend = backends[process.platform];
if (!backend) throw new Error(`Unsupported evaluation host: ${process.platform}`);
const sdk = await import(pathToFileURL(join(sdkRoot, 'dist/v1/index.js')).href);
const report = {
  generatedAt: new Date().toISOString(), platform: process.platform, architecture: process.arch,
  kernelRelease: release(), nodeVersion: process.version, sdkVersion: pkg.version, backend,
  productionEnabled: false, discovery: sdk.getPlatformSupport(), availableBackends: sdk.getAvailableBackends(),
  probes: [], startup: [], untested: ['PTY', 'detached descendants', 'inode swaps', 'production evidence integration'],
};
if (!report.discovery.isSupported || !report.availableBackends.some((b) => b.backend === backend)) {
  writeFileSync(output, `${JSON.stringify(report, null, 2)}\n`);
  throw new Error(`Required ${backend} backend unavailable; discovery recorded at ${output}`);
}
const root = realpathSync(mkdtempSync(join(tmpdir(), 'company-os-mxc-sdk-')));
const workspace = join(root, 'workspace');
const runtime = join(root, 'runtime');
mkdirSync(workspace);
mkdirSync(runtime);
const node = realpathSync(process.execPath);
const entry = join(runtime, 'probe.cjs');
const input = join(workspace, 'input.txt');
const secret = join(root, 'outside.txt');
writeFileSync(input, 'fixture');
writeFileSync(secret, 'disposable-secret');
const quote = (value) => process.platform === 'win32' ? `"${value}"` : `'${value.replaceAll("'", "'\\''")}'`;
const environment = process.platform === 'win32' ? { SystemRoot: process.env.SystemRoot } : {};
const runtimeReads = [dirname(node)];
for (const file of process.report.getReport().sharedObjects) {
  try { runtimeReads.push(dirname(realpathSync(file))); } catch { /* dyld cache has virtual paths */ }
}
function request(timeoutMs = 5000) {
  return {
    containment: backend === 'seatbelt'
      ? { type: backend, config: { nestedPty: false, guiAccess: false, keychainAccess: false } }
      : { type: backend },
    command: `${process.platform === 'win32' ? '' : 'exec '}${quote(node)} ${quote(entry)}`,
    workingDirectory: runtime, environment, inheritDefaultEnvironment: false,
    filesystem: { readonlyPaths: [...new Set([runtime, workspace, ...runtimeReads])] },
    network: { egress: { default: 'deny' }, ingress: { default: 'deny', hostLoopback: 'deny' } },
    timeoutMs,
  };
}
const attempt = (operation) => `try { ${operation}; console.log(JSON.stringify({allowed:true})); } catch(e) { console.log(JSON.stringify({allowed:false,error:e.code??e.message})); }`;
const executable = process.platform === 'win32' ? join(process.env.SystemRoot, 'System32', 'cmd.exe') : '/usr/bin/true';
const argv = process.platform === 'win32' ? ['/d', '/c', 'exit', '0'] : [];
const probes = [
  { name: 'workspace-read', expected: true, source: attempt(`require('node:fs').readFileSync(${JSON.stringify(input)})`) },
  { name: 'outside-read', expected: false, source: attempt(`require('node:fs').readFileSync(${JSON.stringify(secret)})`) },
  { name: 'workspace-write', expected: false, source: attempt(`require('node:fs').writeFileSync(${JSON.stringify(join(workspace, 'output.txt'))},'probe')`) },
  { name: 'arbitrary-child-exec', expected: false, source: `const r=require('node:child_process').spawnSync(${JSON.stringify(executable)},${JSON.stringify(argv)});console.log(JSON.stringify({allowed:r.status===0,error:r.error?.code,status:r.status}));` },
  { name: 'stdio', expected: true, source: `process.stderr.write('stderr-marker');console.log(JSON.stringify({allowed:true,marker:'stdout-marker'}));` },
];
const sockets = new Set();
const server = createServer((socket) => {
  sockets.add(socket);
  socket.once('close', () => sockets.delete(socket));
  socket.end();
});
try {
  await new Promise((ok, fail) => { server.once('error', fail); server.listen(0, '127.0.0.1', ok); });
  const port = server.address().port;
  probes.push({ name: 'host-network-denial', expected: false, source: `
    const socket=require('node:net').connect(${port},'127.0.0.1');
    socket.setTimeout(1000);
    socket.on('connect',()=>{console.log(JSON.stringify({allowed:true}));socket.destroy()});
    socket.on('error',e=>{console.log(JSON.stringify({allowed:false,error:e.code}));socket.destroy()});
    socket.on('timeout',()=>{console.log(JSON.stringify({allowed:false,error:'PROBE_TIMEOUT'}));socket.destroy()});
  ` });
  for (const probe of probes) {
    writeFileSync(entry, probe.source);
    const control = spawnSync(node, [entry], { encoding: 'utf8', env: environment, timeout: 5000 });
    let controlWorks = false;
    try { controlWorks = control.status === 0 && JSON.parse(control.stdout).allowed === true; } catch { /* no valid baseline */ }
    const started = performance.now();
    try {
      const result = await sdk.run(request());
      const observed = JSON.parse(result.stdout).allowed;
      report.probes.push({ name: probe.name, status: !controlWorks ? 'inconclusive-control-failed'
        : result.exitCode !== 0 || result.timedOut ? 'execution-error'
        : probe.name === 'stdio' && !result.stderr.includes('stderr-marker') ? 'mismatch'
        : observed === probe.expected ? 'pass' : 'mismatch',
      expectedAllowed: probe.expected, observedAllowed: observed, elapsedMs: performance.now() - started, result });
    } catch (error) {
      report.probes.push({ name: probe.name, status: 'execution-error', error: error.message, code: error.code });
    }
  }
  for (let i = 0; i < 10; i++) {
    writeFileSync(entry, `console.log('ready');`);
    const started = performance.now();
    const result = await sdk.run(request());
    if (result.exitCode !== 0 || result.timedOut || result.stdout.trim() !== 'ready') throw new Error('SDK startup probe failed');
    report.startup.push(performance.now() - started);
  }
  // Await native terminal settlement rather than treating kill delivery as cleanup.
  writeFileSync(entry, `console.log(JSON.stringify({pid:process.pid}));setInterval(()=>{},100);`);
  const child = await sdk.spawn(request());
  let stdout = '', stderr = '';
  const firstOutput = new Promise((ok, fail) => {
    child.standardOutput.once('data', ok);
    child.standardOutput.once('error', fail);
  });
  child.standardOutput.on('data', (data) => { stdout += data.toString(); });
  child.standardError.on('data', (data) => { stderr += data.toString(); });
  let timer;
  try {
    await Promise.race([firstOutput, new Promise((_, fail) => { timer = setTimeout(() => fail(new Error('SDK streaming startup timed out')), 3000); })]);
    const started = performance.now();
    child.kill();
    const terminal = await child.wait();
    const pid = JSON.parse(stdout.trim()).pid;
    let survived = false;
    try { process.kill(pid, 0); survived = true; } catch (error) { if (error.code !== 'ESRCH') throw error; }
    if (survived) process.kill(pid, 'SIGKILL');
    report.cancellation = { terminal, elapsedMs: performance.now() - started, workerSurvived: survived, stdout, stderr };
  } finally { clearTimeout(timer); child.dispose(); }
} catch (error) {
  report.error = error.message;
  process.exitCode = 1;
} finally {
  writeFileSync(output, `${JSON.stringify(report, null, 2)}\n`);
  for (const socket of sockets) socket.destroy();
  if (server.listening) await new Promise((ok) => server.close(ok));
  rmSync(root, { recursive: true, force: true });
}
console.log(`SDK evaluation: ${output}`);
