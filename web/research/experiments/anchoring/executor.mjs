#!/usr/bin/env node
import { execFile } from 'node:child_process';
import { createHash } from 'node:crypto';
import { closeSync, constants, fstatSync, lstatSync, openSync, readFileSync, realpathSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { hash } from './replay.mjs';
import { runQualification } from './runner.mjs';
import { qualificationReport } from './report.mjs';
import { executeApproved, noEvidence, readPending, signingMessage, stageSubmission } from './executor-store.mjs';

const installation = '/usr/local/libexec/hsm-anchoring';
const state = '/Library/Application Support/HSMAnchoring';

export function assertProtectedPath(path, owners) {
  let current = resolve(path);
  while (true) {
    const stat = lstatSync(current);
    if (stat.isSymbolicLink() || !owners.includes(stat.uid) || (stat.mode & 0o022)) {
      throw Error('Unprotected executor path: ' + current);
    }
    if (dirname(current) === current) break;
    current = dirname(current);
  }
}

function runtimeDigest(config) {
  const files = config.runtime_files.map(name => {
    if (!/^[a-z0-9.-]+$/.test(name)) throw Error('Invalid installed runtime file');
    const path = join(installation, name);
    assertProtectedPath(path, [0]);
    return { name, sha256: createHash('sha256').update(readFileSync(path)).digest('hex') };
  });
  if (hash(files) !== config.runtime_sha256) throw Error('Installed runtime changed; owner must install a reviewed release');
  const profiles = config.profiles.map(profile => {
    assertProtectedPath(profile.executable, [0]);
    return { pin: profile.pin, executable: profile.executable,
      executable_sha256: createHash('sha256').update(readFileSync(profile.executable)).digest('hex'),
      timeout_ms: profile.timeout_ms ?? 120_000, environment_sha256: hash(profile.environment ?? {}) };
  });
  return hash({ files, profiles });
}

function installedAdapter(protocol, profiles) {
  const executableHashes = new Map(profiles.map(p => [p.executable,
    createHash('sha256').update(readFileSync(p.executable)).digest('hex')]));
  async function invoke(stage, input, { pin, purpose, signal, onUsage }) {
    const profile = profiles.find(p => hash(p.pin) === hash(pin));
    if (!profile) throw Error('No installed provider profile');
    assertProtectedPath(profile.executable, [0]);
    if (createHash('sha256').update(readFileSync(profile.executable)).digest('hex') !== executableHashes.get(profile.executable)) {
      throw Error('Installed provider changed during execution');
    }
    const request = stage === 'generator' ? {
      system: input.system, question: input.question, history: input.history,
      evidence: input.tools.catalog.map(r => ({ ...r, body: input.tools.get(r.id) })),
      ...(input.repair ? { repair: input.repair } : {}),
    } : input;
    const stdout = await new Promise((done, reject) => {
      const child = execFile(profile.executable, [], {
        signal, timeout: profile.timeout_ms ?? 120_000, maxBuffer: 8 * 1024 * 1024,
        killSignal: 'SIGKILL', env: { HOME: state, PATH: '/usr/bin:/bin', ...profile.environment },
      }, (error, output) => error ? reject(error) : done(output));
      child.stdin.on('error', () => {});
      child.stdin.end(JSON.stringify({ ...request, pin, purpose, stage }));
    });
    const envelope = JSON.parse(stdout);
    if (!Array.isArray(envelope.usage)) throw Error('Provider did not report usage');
    for (const call of envelope.usage) onUsage(call);
    return envelope.response;
  }
  return {
    identity: { generator: protocol.generator, grader: protocol.grader },
    generate: (input, options) => invoke('generator', input, options),
    grade: (input, options) => invoke('grader', input, options),
  };
}

export async function main([command, value, signature]) {
  assertProtectedPath(join(installation, 'config.json'), [0]);
  const config = JSON.parse(readFileSync(join(installation, 'config.json'), 'utf8'));
  if (process.getuid() !== config.executor_uid || config.executor_uid === config.submitter_uid || process.getuid() === 0) {
    throw Error('Run only as the isolated executor account');
  }
  assertProtectedPath(state, [0, config.executor_uid]);
  const keyPath = join(installation, 'owner-public.pem');
  assertProtectedPath(keyPath, [0]);
  const publicKey = readFileSync(keyPath, 'utf8'), runtimeHash = runtimeDigest(config);
  if (command === 'stage') {
    const input = realpathSync(value);
    if (!input.startsWith('/Users/Shared/HSMAnchoringInbox/')) throw Error('Submit a regular file through the inbox');
    const descriptor = openSync(input, constants.O_RDONLY | constants.O_NOFOLLOW);
    let submission;
    try {
      if (!fstatSync(descriptor).isFile()) throw Error('Submission must be a regular JSON file');
      submission = JSON.parse(readFileSync(descriptor, 'utf8'));
    } finally { closeSync(descriptor); }
    const record = stageSubmission({ directory: state, submission, profiles: config.profiles, runtimeHash, publicKey });
    return { experiment_id: record.experiment_id, seal_sha256: hash(record), status: 'awaiting_owner_signature' };
  }
  const record = readPending(state, value);
  if (command === 'review') return { record, signing_message: signingMessage(record) };
  if (command !== 'execute') throw Error('Use stage, review or execute');
  return executeApproved({ directory: state, record, signature, publicKey, runtimeHash, profiles: config.profiles,
    execute: async (bundle, directory, reservation) => {
      // This object satisfies the diagnostic harness's legacy adoption schema.
      // Execution authority comes exclusively from the verified signature above.
      const approval = { decision: 'adopted', bundle_sha256: hash(bundle), reviewer: 'owner-signature', adopted_at: reservation.reserved_at };
      const adapter = installedAdapter(bundle.protocol, config.profiles);
      const results = await runQualification({ bundle, approval, adapter, onRecord: async row => {
        // User-supplied case IDs are not used as paths.
        const name = hash([row.case_id, row.arm, row.repetition]) + '.json';
        writeFileSync(join(directory, name), JSON.stringify(row), { mode: 0o600, flag: 'wx' });
      } });
      if (runtimeDigest(config) !== runtimeHash) {
        results.complete = false;
        results.stop_reason = 'executor_changed_during_run';
      }
      results.enforcement = 'protected_executor';
      results.execution_enforcement = 'signature_verified';
      results.approval_status = 'owner_signature_verified_before_run';
      writeFileSync(join(directory, 'results.json'), JSON.stringify(results), { mode: 0o600, flag: 'wx' });
      const diagnostic = qualificationReport(bundle, approval, results);
      const report = { ...diagnostic, execution_enforcement: 'signature_verified',
        approval_status: 'owner_signature_verified_before_run', status: diagnostic.diagnostic_status,
        enforcement: 'protected_executor', adoption: 'not_adopted', evidence_eligibility: noEvidence,
        experiment_id: record.experiment_id, bundle_sha256: hash(bundle), seal_sha256: hash(record) };
      writeFileSync(join(directory, 'report.json'), JSON.stringify(report, null, 2), { mode: 0o600, flag: 'wx' });
      return report;
    },
  });
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  try { console.log(JSON.stringify(await main(process.argv.slice(2)), null, 2)); }
  catch (error) { console.error(error.message); process.exitCode = 1; }
}
