#!/usr/bin/env node
import { readFileSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { pathToFileURL, fileURLToPath } from 'node:url';
import { execFileSync } from 'node:child_process';
import { userInfo } from 'node:os';
import { researchHome } from '../../core/research-home.mjs';
import { hash } from './replay.mjs';
import { validateBundle } from './protocol.mjs';
import { runQualification } from './runner.mjs';
import { qualificationReport } from './report.mjs';
import { experimentDirectory, inventory, draftProtocol, writePrivate, sealDraft, verifySource, journal } from './workspace.mjs';

export async function main(args, env = process.env) {
  const [command, name, ...rest] = args;
  const read = path => JSON.parse(readFileSync(path, 'utf8'));
  if (!command || command === 'help') return {
    commands: [
      'prepare <name> [source-research-home] — read-only inventory; writes a review draft under RESEARCH_HOME',
      'seal <new-name> <reviewed-draft.json> <self-contained-adapter.mjs> — freeze protocol, cases, source and adapter',
      'adopt <name> <bundle-sha256> — record unprotected owner intent for the exact sealed bundle',
      'run <name> — execute the fixed sample as an unenforced diagnostic',
      'report <name> — recompute an unenforced diagnostic from saved records',
    ],
  };
  const directory = experimentDirectory(name, env);
  if (command === 'prepare') {
    const selected = inventory(resolve(rest[0] ?? researchHome(env)));
    const draft = { status: 'draft_not_adopted', protocol: draftProtocol(), inventory: { ...selected, cases: undefined }, cases: selected.cases };
    const path = join(directory, 'draft.json'); writePrivate(path, draft);
    return { draft: path, counts: selected.counts, exclusions: selected.exclusions, next: 'Review case selection, provenance/leaks, checks, criteria, pins, sample size, thresholds and budget before sealing. No model was called.' };
  }
  if (command === 'seal') {
    if (rest.length !== 2) throw Error('seal requires a reviewed draft and a self-contained adapter');
    const root = execFileSync('git', ['rev-parse', '--show-toplevel'], { encoding: 'utf8' }).trim();
    const bundle = sealDraft(read(rest[0]), root, directory, resolve(rest[1]));
    return { bundle: join(directory, 'bundle.json'), bundle_sha256: hash(bundle), status: 'awaiting_owner_adoption' };
  }
  const bundle = read(join(directory, 'bundle.json'));
  if (command === 'adopt') {
    if (!process.stdin.isTTY || !process.stdout.isTTY) throw Error('Owner adoption must run in the owner terminal; agents never invoke this command');
    if (rest[0] !== hash(bundle)) throw Error('Name the exact reviewed bundle hash');
    const approval = { decision: 'adopted', reviewer: userInfo().username, adopted_at: new Date().toISOString(), bundle_sha256: hash(bundle), enforcement: 'unenforced' };
    validateBundle(bundle, approval); writePrivate(join(directory, 'approval.json'), approval);
    return { status: 'recorded_unenforced', enforcement: 'unenforced', bundle_sha256: hash(bundle), evidence_eligibility: { adopted_evidence: false, product_cases: false, reporting: false } };
  }
  const approval = read(join(directory, 'approval.json'));
  validateBundle(bundle, approval);
  if (command === 'report') return qualificationReport(bundle, approval, read(join(directory, 'results.json')));
  if (command !== 'run') throw Error('Unknown command');
  const root = execFileSync('git', ['rev-parse', '--show-toplevel'], { encoding: 'utf8' }).trim();
  verifySource(bundle.source, root);
  const adapterPath = join(directory, bundle.adapter.file);
  if (hash(readFileSync(adapterPath, 'utf8')) !== bundle.adapter.sha256) throw Error('Adapter changed after sealing');
  const { createAdapter } = await import(pathToFileURL(adapterPath).href);
  writePrivate(join(directory, 'records.jsonl'), '');
  const adapter = await createAdapter({ protocol: structuredClone(bundle.protocol) });
  const results = await runQualification({ bundle, approval, adapter, onRecord: row => journal(join(directory, 'records.jsonl'), row) });
  results.enforcement = 'unenforced';
  results.approval_status = 'recorded_unprotected';
  results.evidence_eligibility = { adopted_evidence: false, product_cases: false, reporting: false };
  try { verifySource(bundle.source, root); }
  catch { results.complete = false; results.stop_reason = 'source_changed_during_run'; }
  writePrivate(join(directory, 'results.json'), results);
  const report = qualificationReport(bundle, approval, results);
  writePrivate(join(directory, 'report.json'), report);
  return { report: join(directory, 'report.json'), status: report.status, diagnostic_status: report.diagnostic_status, enforcement: report.enforcement, evidence_eligibility: report.evidence_eligibility, reasons: report.reasons };
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  try { console.log(JSON.stringify(await main(process.argv.slice(2)), null, 2)); }
  catch (error) { console.error(error.message); process.exitCode = 1; }
}
