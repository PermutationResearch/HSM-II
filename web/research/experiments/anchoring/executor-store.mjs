// Installed executor code. Submissions are JSON data, never imported modules.
import { createPublicKey, verify } from 'node:crypto';
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { hash } from './replay.mjs';
import { validateContents } from './protocol.mjs';

export const SIGNING_DOMAIN = 'hsm-anchoring-owner-adoption/v1';
export const noEvidence = Object.freeze({ adopted_evidence: false, product_cases: false, reporting: false });

export function experimentId(value) {
  if (typeof value !== 'string' || !/^[a-zA-Z0-9_-]{1,80}$/.test(value)) throw Error('Invalid experiment ID');
  return value;
}

export function validateSubmission(submission, profiles) {
  experimentId(submission.experiment_id);
  const bundle = submission.bundle;
  if (!bundle || bundle.adapter) throw Error('Submitted executable adapters are forbidden');
  validateContents(bundle);
  for (const role of ['generator', 'grader']) {
    const pin = bundle.protocol[role];
    const profile = profiles.find(p => hash(p.pin) === hash(pin));
    if (!profile) throw Error('Model pin has no installed provider profile: ' + role);
    if (pin.settings.command) throw Error('Submitted provider commands are forbidden');
  }
  const paths = [
    'protocol.stop_rule', 'protocol.budget', 'protocol.prompt', 'protocol.grader_prompt',
    'protocol.generator', 'protocol.grader', 'protocol.grading',
    ...Object.keys(bundle.protocol.limits).map(k => 'protocol.limits.' + k),
    ...bundle.cases.flatMap(c => ['cases.' + c.id + '.checks', 'cases.' + c.id + '.criteria']),
  ];
  for (const path of paths) {
    const record = bundle.authorship?.[path];
    if (!record?.author?.trim() || !Number.isFinite(Date.parse(record.authored_at))) {
      throw Error('Declared author and authored_at required: ' + path);
    }
  }
}

export function stageSubmission({ directory, submission, profiles, runtimeHash, publicKey }) {
  validateSubmission(submission, profiles);
  const record = {
    schema: SIGNING_DOMAIN, experiment_id: submission.experiment_id,
    bundle_sha256: hash(submission.bundle), runtime_sha256: runtimeHash,
    public_key_sha256: hash(publicKey), sealed_at: new Date().toISOString(),
    bundle: submission.bundle,
  };
  mkdirSync(join(directory, 'pending'), { recursive: true, mode: 0o700 });
  writeFileSync(join(directory, 'pending', record.experiment_id + '.json'), JSON.stringify(record), { mode: 0o600, flag: 'wx' });
  return record;
}

export function signingMessage(record) {
  return SIGNING_DOMAIN + '\n' + hash(record) + '\n';
}

export function readPending(directory, id) {
  return JSON.parse(readFileSync(join(directory, 'pending', experimentId(id) + '.json'), 'utf8'));
}

export function verifyAdoption({ record, signature, publicKey, runtimeHash }) {
  if (record.schema !== SIGNING_DOMAIN || record.bundle_sha256 !== hash(record.bundle)
    || record.runtime_sha256 !== runtimeHash || record.public_key_sha256 !== hash(publicKey)) {
    throw Error('Sealed content, key or executor version changed');
  }
  const key = createPublicKey(publicKey);
  if (key.asymmetricKeyType !== 'ec' || key.asymmetricKeyDetails.namedCurve !== 'prime256v1') throw Error('Require pinned P-256 public key');
  if (typeof signature !== 'string' || !verify('sha256', Buffer.from(signingMessage(record)), key, Buffer.from(signature, 'base64'))) {
    throw Error('Owner signature verification failed');
  }
}

// Directory creation reserves an ID atomically, before the first provider call.
// Reservation survives exceptions, process death and interrupted executions.
export async function executeApproved({ directory, record, signature, publicKey, runtimeHash, profiles, execute }) {
  verifyAdoption({ record, signature, publicKey, runtimeHash });
  validateSubmission({ experiment_id: record.experiment_id, bundle: record.bundle }, profiles);
  mkdirSync(join(directory, 'runs'), { recursive: true, mode: 0o700 });
  const runDirectory = join(directory, 'runs', experimentId(record.experiment_id));
  mkdirSync(runDirectory, { mode: 0o700 });
  const reservation = {
    experiment_id: record.experiment_id, bundle_sha256: record.bundle_sha256,
    seal_sha256: hash(record), signature, reserved_at: new Date().toISOString(),
    declared_authors: record.bundle.authorship, execution_enforcement: 'signature_verified',
    adoption: 'not_adopted', evidence_eligibility: noEvidence,
  };
  writeFileSync(join(runDirectory, 'reservation.json'), JSON.stringify(reservation, null, 2), { mode: 0o600, flag: 'wx' });
  try {
    const result = await execute(record.bundle, runDirectory, reservation);
    writeFileSync(join(runDirectory, 'completion.json'), JSON.stringify({ completed_at: new Date().toISOString(), result }), { mode: 0o600, flag: 'wx' });
    return result;
  } catch (error) {
    writeFileSync(join(runDirectory, 'failure.json'), JSON.stringify({ failed_at: new Date().toISOString(), error: String(error.message) }), { mode: 0o600, flag: 'wx' });
    throw error;
  }
}
