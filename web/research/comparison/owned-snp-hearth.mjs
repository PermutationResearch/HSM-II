#!/usr/bin/env node
// A single Hearth-owned call. The control plane provides host configuration on
// stdin, never through model-generated tool arguments or process arguments.
import { createOwnedSnpCall } from './owned-snp-transport.mjs';

try {
  let input = '';
  process.stdin.setEncoding('utf8');
  for await (const chunk of process.stdin) {
    input += chunk;
    if (Buffer.byteLength(input) > 2 * 1024 * 1024) throw Error('Input too large');
  }
  const { config, system, prompt } = JSON.parse(input);
  if (typeof system !== 'string' || typeof prompt !== 'string') throw Error('Invalid input');
  const call = createOwnedSnpCall(config);
  const reply = await call({ messages: [{ role: 'system', content: system }, { role: 'user', content: prompt }] });
  process.stdout.write(JSON.stringify(reply));
} catch {
  process.stderr.write('Owned inference unavailable\n');
  process.exitCode = 1;
}
