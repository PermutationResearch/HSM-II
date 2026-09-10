#!/usr/bin/env node
import { fileURLToPath } from 'node:url';
import { runCanonical, persistEvidenceArtifact } from './execution-contracts/runner.mjs';

try {
  const args = process.argv.slice(2);
  const options = {};
  const seen = new Set();
  for (let i = 0; i < args.length; i++) {
    const arg = args[i];
    if (seen.has(arg)) throw new Error('Repeated option');
    seen.add(arg);
    if (arg === '--run') options.run = true;
    else if (arg === '--list') { /* default plan */ }
    else if (arg === '--ack-disposable-database') options.acknowledgeDisposable = true;
    else if (arg === '--only') {
      if (args[i + 1] === undefined || args[i + 1].startsWith('--')) throw new Error('--only requires case IDs');
      options.only = args[++i].split(',').filter(Boolean);
    } else throw new Error('Unknown option; use --list, --only IDs, --run, --ack-disposable-database');
  }
  if (seen.has('--list') && options.run) throw new Error('--list and --run are mutually exclusive');
  const report = await runCanonical(options);
  if (options.run) {
    const evidenceDirectory = fileURLToPath(new URL('../docs/company-os/evidence/execution-contracts/', import.meta.url));
    const artifact = await persistEvidenceArtifact(report, evidenceDirectory);
    console.error(`execution-contract evidence: ${artifact.path} sha256=${artifact.sha256}`);
  }
  console.log(JSON.stringify(report, null, 2));
  process.exitCode = options.run && report.overall !== 'passed' ? 1 : 0;
} catch (error) {
  console.log(JSON.stringify({ schema: 'hsm.execution_contracts.v1', overall: 'incomplete', error: error.message }));
  process.exitCode = 2;
}
