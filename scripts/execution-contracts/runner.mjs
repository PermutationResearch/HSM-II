import { spawn } from 'node:child_process';
import { readFile, statfs, realpath, access, mkdir, mkdtemp, symlink, writeFile, rm } from 'node:fs/promises';
import { join, delimiter, basename } from 'node:path';
import { createHash, randomUUID } from 'node:crypto';
import { execFileSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { cases } from './catalog.mjs';
import { inputHashes as sourceHashes, workspaceInputs } from './input-inventory.mjs';

async function runCase(options) {
  let before;
  try { before = await sourceHashes(options.root, options.sourceFiles); }
  catch { return { status: 'blocked', reason: 'Missing or unreadable source input' }; }
  const result = { ...await execute(options), sourcesBefore: before };
  try {
    result.sourcesAfter = await sourceHashes(options.root, options.sourceFiles);
    if (JSON.stringify(before) !== JSON.stringify(result.sourcesAfter)) {
      result.status = 'failed'; result.reason = 'Source changed during execution';
    }
  } catch { result.status = 'failed'; result.reason = 'Source changed or disappeared during execution'; }
  return result;
}

async function execute({ root, command, args, env = {}, expectedTest,
  maxOutputBytes = 1024 * 1024, timeoutMs = 30 * 60 * 1000 }) {
  return new Promise(resolve => {
    const grouped = process.platform !== 'win32';
    const child = spawn(command, args, { cwd: root, env, detached: grouped, stdio: ['ignore', 'pipe', 'pipe'] });
    let output = '', bytes = 0, truncated = false, timedOut = false, reaped = false, done = false, interrupted;
    let cleanupTimer, groupPoll;
    let groupAbsent = false, residualGroupDetected = false, groupKillAttempted = false, streamsClosed = false;
    const capture = chunk => {
      const available = Math.max(0, maxOutputBytes - bytes);
      output += chunk.subarray(0, available).toString();
      bytes += chunk.length;
      if (bytes > maxOutputBytes) truncated = true;
    };
    child.stdout.on('data', capture);
    child.stderr.on('data', capture);
    const finish = (exitCode, signal, spawnError) => {
      if (done) return;
      done = true; clearTimeout(timer); clearTimeout(cleanupTimer); clearInterval(groupPoll);
      process.removeListener('SIGINT', onInterrupt); process.removeListener('SIGTERM', onTerminate);
      const matches = [...output.matchAll(/^test (\S+) \.\.\. (ok|FAILED|ignored).*$/gm)];
      const tests = matches.map(m => ({ name: m[1], result: m[2] }));
      const summary = output.match(/^test result: (?:ok|FAILED)\. (\d+) passed; (\d+) failed; (\d+) ignored; (\d+) measured; (\d+) filtered out;/m);
      const counts = summary ? Object.fromEntries(['passed', 'failed', 'ignored', 'measured', 'filteredOut']
        .map((key, index) => [key, Number(summary[index + 1])])) : null;
      resolve({ status: spawnError ? 'blocked' : exitCode === 0 && !signal && !truncated && !timedOut && !interrupted
        && groupAbsent && reaped && streamsClosed && !residualGroupDetected && tests.length === 1
        && tests[0].name === expectedTest && tests[0].result === 'ok'
        && (output.match(/^test result:/gm) || []).length === 1
        && /^test result: ok\. 1 passed; 0 failed; 0 ignored; 0 measured; \d+ filtered out; finished in .+$/m.test(output)
        ? 'passed' : 'failed', exitCode, signal, output, tests, counts, truncated, timedOut, interrupted,
      residualGroupDetected, groupKillAttempted,
      reason: spawnError ? `Child launch failed: ${spawnError.code}` : undefined,
      cleanup: reaped && streamsClosed && groupAbsent ? 'process_group_absent_escaped_descendants_unverified' : 'unconfirmed' });
    };
    const groupState = () => {
      if (!grouped || !child.pid) return 'unknown';
      try { process.kill(-child.pid, 0); return 'present'; }
      catch (error) { return error.code === 'ESRCH' ? 'absent' : 'unknown'; }
    };
    const maybeFinish = () => {
      groupAbsent = groupState() === 'absent';
      if (groupAbsent && reaped && streamsClosed) finish(child.exitCode, child.signalCode);
    };
    const stop = (normalExit = false) => {
      if (cleanupTimer || done) return;
      const state = groupState();
      residualGroupDetected = normalExit && state === 'present';
      groupKillAttempted = grouped && state !== 'absent';
      try {
        if (groupKillAttempted) process.kill(-child.pid, 'SIGKILL');
        else if (!grouped) child.kill('SIGKILL');
      } catch { /* report unconfirmed */ }
      cleanupTimer = setTimeout(() => {
        child.stdout.destroy(); child.stderr.destroy(); child.unref();
        groupAbsent = groupState() === 'absent';
        finish(child.exitCode, child.signalCode);
      }, 1000);
      groupPoll = setInterval(maybeFinish, 20);
      maybeFinish();
    };
    const timer = setTimeout(() => { timedOut = true; stop(); }, timeoutMs);
    const onInterrupt = () => { interrupted = 'SIGINT'; stop(); };
    const onTerminate = () => { interrupted = 'SIGTERM'; stop(); };
    process.on('SIGINT', onInterrupt); process.on('SIGTERM', onTerminate);
    child.on('error', error => finish(null, null, error));
    child.on('exit', () => { reaped = true; stop(!timedOut && !interrupted); });
    child.on('close', () => { streamsClosed = true; maybeFinish(); });
  });
}

export async function runReporterFixture(options) {
  return redact({ evidenceKind: 'reporter_fixture_only', overall: 'incomplete', result: await runCase(options) }, options.databaseUrl);
}

export async function runReporterFixtureSequence(options) {
  const inventory = () => options.workspaceInventory ? workspaceInputs(options.root, cleanEnvironment())
    : [...new Set(options.steps.flatMap(step => step.sourceFiles))].sort();
  const sourceFiles = await inventory();
  const baseline = await sourceHashes(options.root, sourceFiles);
  const results = [];
  for (const step of options.steps) results.push(await runCase({ ...options, ...step,
    ...(options.workspaceInventory ? { sourceFiles: await inventory() } : {}) }));
  const report = { evidenceKind: 'reporter_fixture_only', overall: 'incomplete', cases: results, inputInventory: sourceFiles };
  bindCommonRevision(report, baseline, await sourceHashes(options.root, await inventory()));
  return redact(report, options.databaseUrl);
}

function bindCommonRevision(report, baseline, final) {
  report.sources = baseline;
  report.sourceCoherent = report.sourceCoherent !== false && JSON.stringify(baseline) === JSON.stringify(final)
    && report.cases.every(row => [row.sourcesBefore, row.sourcesAfter].filter(Boolean)
      .every(hashes => Object.entries(hashes).every(([path, hash]) => baseline[path] === hash)));
  if (!report.sourceCoherent) for (const row of report.cases) if (row.status === 'passed') {
    row.status = 'failed'; row.reason = 'Source changed across run; mixed revisions cannot qualify';
  }
}

const minimumFreeBytes = 24 * 1024 ** 3;
function cleanEnvironment(databaseUrl, isolation = {}) {
  // Allowlist, not a credential denylist. Never inherit HSM_*, PG*, DATABASE_URL,
  // Cargo overrides, provider keys, NODE_OPTIONS, or arbitrary command wrappers.
  const env = { PATH: '/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin',
    CARGO_BUILD_JOBS: '1', HSM_CARGO_MIN_FREE_KIB: '25165824',
    CARGO_NET_OFFLINE: 'true', RUSTUP_AUTO_INSTALL: '0', CARGO_TERM_COLOR: 'never', RUST_BACKTRACE: '0' };
  for (const key of ['TMPDIR', 'CODEX_SANDBOX']) if (process.env[key]) env[key] = process.env[key];
  if (isolation.home) env.HOME = isolation.home;
  if (isolation.cargoHome) env.CARGO_HOME = isolation.cargoHome;
  if (isolation.rustupHome) env.RUSTUP_HOME = isolation.rustupHome;
  // Locate rustup shims without making the host Cargo home a configuration root.
  if (isolation.cargoBin) env.PATH = `${isolation.cargoBin}:${env.PATH}`;
  if (databaseUrl) env.DATABASE_URL = databaseUrl;
  return env;
}

async function optionalFileHash(path) {
  try { return createHash('sha256').update(await readFile(path)).digest('hex'); }
  catch (error) { if (error.code === 'ENOENT') return null; throw error; }
}

export async function prepareIsolatedCargoEnvironment({ hostEnv = process.env, tempBase } = {}) {
  const hostHome = hostEnv.HOME;
  if (!hostHome) throw new Error('HOME is required to locate the admitted Rust toolchain');
  const hostCargoHome = hostEnv.CARGO_HOME || join(hostHome, '.cargo');
  const rustupHome = hostEnv.RUSTUP_HOME || join(hostHome, '.rustup');
  const root = await mkdtemp(join(tempBase || hostEnv.TMPDIR || '/tmp', 'hsm-execution-contracts-'));
  const home = join(root, 'home');
  const cargoHome = join(root, 'cargo');
  await mkdir(home, { mode: 0o700 });
  await mkdir(cargoHome, { mode: 0o700 });
  const admittedCaches = [];
  for (const name of ['registry', 'git']) {
    const source = join(hostCargoHome, name);
    try {
      const resolved = await realpath(source);
      await symlink(resolved, join(cargoHome, name));
      admittedCaches.push({ name, resolved, access: 'shared_offline_cache' });
    } catch (error) {
      if (error.code !== 'ENOENT') throw error;
    }
  }
  const isolation = { home, cargoHome, rustupHome, cargoBin: join(hostCargoHome, 'bin') };
  return {
    env: cleanEnvironment(undefined, isolation),
    isolation,
    provenance: {
      policy: 'isolated_cargo_configuration_v1',
      inheritedCargoConfiguration: false,
      inheritedRustcWrapper: false,
      isolatedHome: home,
      isolatedCargoHome: cargoHome,
      rustupHome,
      rustupSettingsSha256: await optionalFileHash(join(rustupHome, 'settings.toml')),
      admittedCaches,
    },
    cleanup: () => rm(root, { recursive: true, force: true }),
  };
}

export async function persistEvidenceArtifact(report, directory) {
  const encoded = `${JSON.stringify(report, null, 2)}\n`;
  const sha256 = createHash('sha256').update(encoded).digest('hex');
  const timestamp = String(report.finishedAt || report.startedAt || new Date().toISOString())
    .replace(/[^0-9A-Za-z.-]/g, '-');
  const runId = String(report.runId || randomUUID()).replace(/[^0-9A-Za-z-]/g, '-');
  await mkdir(directory, { recursive: true, mode: 0o755 });
  const path = join(directory, `${timestamp}-${runId}-sha256-${sha256}.json`);
  await writeFile(path, encoded, { flag: 'wx', mode: 0o600 });
  return { path, sha256 };
}

function redact(value, databaseUrl) {
  let secrets = [];
  if (databaseUrl) {
    const url = new URL(databaseUrl);
    secrets = [databaseUrl, url.username, url.password, decodeURIComponent(url.username),
      decodeURIComponent(url.password)].filter(Boolean).sort((a, b) => b.length - a.length);
  }
  const visit = (item, key) => {
    if (Array.isArray(item)) return item.map(value => visit(value, key));
    if (item && typeof item === 'object') return Object.fromEntries(Object.entries(item).map(([key, value]) => [key, visit(value, key)]));
    if (typeof item !== 'string' || !['output', 'reason', 'error', 'version', 'name'].includes(key)) return item;
    let text = item.replace(/(?:postgres(?:ql)?|https?):\/\/[^\s"\\]+/gi, '[REDACTED_URL]');
    for (const secret of secrets) text = text.split(secret).join('[REDACTED]');
    return text;
  };
  return visit(value);
}

async function identity(executable, env, root) {
  const path = executable.includes('/') ? executable : (await Promise.all(env.PATH.split(delimiter).map(async dir => {
    const candidate = join(dir, executable);
    try { await access(candidate, 1); return candidate; } catch { return null; }
  }))).find(Boolean);
  if (!path) throw new Error(`Missing executable: ${executable}`);
  const resolved = await realpath(path);
  const actual = basename(resolved) === 'rustup'
    ? execFileSync(resolved, ['which', executable], { cwd: root, env, encoding: 'utf8', timeout: 5000, maxBuffer: 65536 }).trim()
    : resolved;
  return { path, resolved,
    launcherSha256: createHash('sha256').update(await readFile(resolved)).digest('hex'),
    actual, sha256: createHash('sha256').update(await readFile(actual)).digest('hex'),
    version: execFileSync(path, ['--version'], { cwd: root, env, encoding: 'utf8', timeout: 5000, maxBuffer: 65536 }).trim() };
}

function wrapperEnvironment(env, prefix = '/opt/homebrew/bin:/usr/local/bin:/opt/homebrew/sbin:/usr/local/sbin') {
  // Must match cargo-reliable.sh's PATH prepend before `exec cargo`.
  return { ...env, PATH: `${prefix}:${env.PATH}` };
}

export async function inspectReporterToolchainFixture({ root, executable, env, wrapperPathPrefix }) {
  return { evidenceKind: 'reporter_fixture_only', overall: 'incomplete',
    identity: await identity(executable, wrapperEnvironment(env, wrapperPathPrefix), root) };
}

export async function runCanonical({ run = false, only, acknowledgeDisposable = false }) {
  const root = fileURLToPath(new URL('../../', import.meta.url));
  const selected = only === undefined ? cases.map(c => c.id) : only;
  const unknown = selected.filter(id => !cases.some(c => c.id === id));
  if (!selected.length || unknown.length || new Set(selected).size !== selected.length) throw new Error('Empty, unknown or duplicate case selection');
  const report = { schema: 'hsm.execution_contracts.v1', runId: randomUUID(), startedAt: new Date().toISOString(),
    evidenceKind: 'canonical_behavioral_runner', mode: run ? 'run' : 'plan', overall: 'incomplete',
    releaseAuthority: false, node: { executable: process.execPath, version: process.version },
    catalogSha256: createHash('sha256').update(JSON.stringify(cases)).digest('hex'),
    requiredCount: cases.length, selectedCount: selected.length, cases: [] };
  let databaseUrl;
  let commonSources;
  let cargoIsolation;
  if (acknowledgeDisposable) {
    databaseUrl = process.env.HSM_EXECUTION_CONTRACTS_DISPOSABLE_DATABASE_URL;
    if (databaseUrl) {
      const url = new URL(databaseUrl);
      if (!['postgres:', 'postgresql:'].includes(url.protocol) || !url.hostname || url.pathname.length < 2) {
        throw new Error('Disposable database must be an explicit PostgreSQL URL with database name');
      }
    }
  }
  if (run) {
    cargoIsolation = await prepareIsolatedCargoEnvironment();
    report.environment = cargoIsolation.provenance;
  }
  try {
  for (const definition of cases) {
    const row = { ...definition, selected: selected.includes(definition.id), status: 'not_run' };
    report.cases.push(row);
    if (!row.selected) { row.reason = 'Required case omitted by selection'; continue; }
    if (report.cases.some(c => c.interrupted)) { row.reason = 'Earlier child interrupted; remaining cases not run'; continue; }
    if (!run) { row.reason = definition.pending || 'Plan only; no behavioral execution'; continue; }
    if (definition.pending) { row.status = 'blocked'; row.reason = definition.pending; continue; }
    if (definition.database && (!acknowledgeDisposable || !databaseUrl)) {
      row.status = 'blocked'; row.reason = 'Requires explicit disposable database URL and acknowledgement; SQLx creates/drops databases'; continue;
    }
    try {
      const disk = await statfs(root);
      row.resources = { freeBytes: Number(disk.bavail) * Number(disk.bsize), minimumFreeBytes };
      if (row.resources.freeBytes < minimumFreeBytes) {
        row.status = 'blocked'; row.reason = '24 GiB pre-build disk requirement; no child launched'; continue;
      }
      const env = { ...(cargoIsolation?.env || cleanEnvironment()),
        ...(definition.database ? { DATABASE_URL: databaseUrl } : {}) };
      const sourceFiles = await workspaceInputs(root, env);
      const before = await sourceHashes(root, sourceFiles);
      const effectiveEnv = wrapperEnvironment(env);
      row.toolchain = { bash: await identity('/bin/bash', effectiveEnv, root), cargo: await identity('cargo', effectiveEnv, root), rustc: await identity('rustc', effectiveEnv, root) };
      if (JSON.stringify(before) !== JSON.stringify(await sourceHashes(root, sourceFiles))) {
        row.status = 'blocked'; row.reason = 'Source changed during toolchain provenance inspection'; continue;
      }
      if (!commonSources) { commonSources = before; report.inputInventory = sourceFiles; }
      if (JSON.stringify(commonSources) !== JSON.stringify(before)) {
        report.sourceCoherent = false;
        row.status = 'blocked'; row.reason = 'Source differs from common run revision'; continue;
      }
      const source = await readFile(join(root, definition.source), 'utf8');
      if (!source.includes(`fn ${definition.expectedTest.split('::').at(-1)}(`)) {
        row.status = 'blocked'; row.reason = 'Canonical test source population mismatch'; continue;
      }
      const launchDisk = await statfs(root);
      if (Number(launchDisk.bavail) * Number(launchDisk.bsize) < minimumFreeBytes) {
        row.status = 'blocked'; row.reason = '24 GiB disk requirement failed immediately before launch'; continue;
      }
      Object.assign(row, await runCase({ root, ...definition, sourceFiles, env }));
      const afterFiles = await workspaceInputs(root, env);
      if (JSON.stringify(afterFiles) !== JSON.stringify(sourceFiles)
        || JSON.stringify(before) !== JSON.stringify(row.sourcesAfter)) {
        row.status = 'failed'; row.reason = 'Source changed, disappeared, or population changed during execution';
      }
    } catch (error) {
      row.status = 'blocked'; row.reason = error.code === 'EXECUTION_INPUT_REPOSITORY_MISSING' ? error.message
        : `Prerequisite or provenance check failed (${error.code || error.name}); no qualification`;
    }
  }
  if (commonSources) {
    try {
      const finalFiles = await workspaceInputs(root, cargoIsolation?.env || cleanEnvironment());
      bindCommonRevision(report, commonSources, await sourceHashes(root, finalFiles));
    } catch { bindCommonRevision(report, commonSources, {}); }
  }
  report.finishedAt = new Date().toISOString();
  report.executedCount = report.cases.filter(c => c.exitCode !== undefined).length;
  report.passedCount = report.cases.filter(c => c.status === 'passed').length;
  if (report.cases.some(c => c.status === 'failed')) report.overall = 'failed';
  else if (selected.length > 0 && report.cases.every(c => c.status === 'passed')) report.overall = 'passed';
  return redact(report, databaseUrl);
  } finally {
    await cargoIsolation?.cleanup();
  }
}
