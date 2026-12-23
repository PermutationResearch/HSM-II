#!/usr/bin/env node
// Publish or re-check an owned SNP key record. Every setting is trusted local
// environment; nothing comes from a model, a prompt or an HTTP request.
//
//   node owned-snp-record-cli.mjs publish             sends one Solana transaction
//   node owned-snp-record-cli.mjs verify <signature>  reads only
import { readFileSync, statSync, writeFileSync } from 'node:fs';
import { isAbsolute } from 'node:path';
import { createOwnedSnpKeyRecord, publishOwnedSnpKeyRecord, recordMemo, verifyPublishedOwnedSnpKeyRecord } from './owned-snp-record.mjs';
import { createSolanaRpc, solanaSigner } from './solana-memo.mjs';

function required(name) {
  const value = process.env[name];
  if (!value) throw Error(`${name} is required`);
  return value;
}

function absolute(name) {
  const path = required(name);
  if (!isAbsolute(path)) throw Error(`${name} must be an absolute path`);
  return path;
}

function seconds(name) {
  const value = Number(required(name));
  if (!Number.isSafeInteger(value) || value < 1) throw Error(`${name} must be a positive number of seconds`);
  return value;
}

try {
  const [command, signature, ...extra] = process.argv.slice(2);
  if (extra.length || !['publish', 'verify'].includes(command) || (command === 'verify') !== Boolean(signature)) throw Error('Usage: owned-snp-record-cli.mjs publish | verify <signature>');
  const policy = { measurement: required('OWN_SNP_MEASUREMENT'), minimum_tcb: required('OWN_SNP_MINIMUM_TCB'), minimum_launch_tcb: required('OWN_SNP_MINIMUM_LAUNCH_TCB') };
  const verifierPath = absolute('OWN_SNP_VERIFIER_BINARY');
  const recordPath = absolute('OWN_SNP_RECORD_FILE');
  const rpc = createSolanaRpc(required('SOLANA_RPC_URL'));
  if (command === 'verify') {
    const record = JSON.parse(readFileSync(recordPath, 'utf8'));
    const verdict = await verifyPublishedOwnedSnpKeyRecord({ signature, record, policy, verifierPath, rpc, maxValiditySeconds: seconds('OWN_SNP_RECORD_MAX_VALIDITY_SECONDS') });
    process.stdout.write(`${JSON.stringify(verdict, null, 2)}\n`);
  } else {
    const keypairPath = absolute('SOLANA_KEYPAIR_FILE');
    if ((statSync(keypairPath).mode & 0o077) !== 0) throw Error('SOLANA_KEYPAIR_FILE must not be accessible to group or others');
    const payer = solanaSigner(JSON.parse(readFileSync(keypairPath, 'utf8')));
    const record = await createOwnedSnpKeyRecord({ origin: required('OWN_SNP_ORIGIN'), ca: readFileSync(absolute('OWN_SNP_CA_FILE')), policy, verifierPath, rpc, validitySeconds: seconds('OWN_SNP_RECORD_VALIDITY_SECONDS') });
    // Written before sending and never overwritten: the file is what readers need.
    writeFileSync(recordPath, `${JSON.stringify(record, null, 2)}\n`, { flag: 'wx', mode: 0o644 });
    const sent = await publishOwnedSnpKeyRecord({ record, payer, rpc });
    process.stdout.write(`Record file: ${recordPath}\nTransaction: ${sent.signature}\nMemo: ${recordMemo(record)}\nIt can be re-checked once the transaction is finalized, usually within a minute.\n`);
  }
} catch (error) {
  process.stderr.write(`${error.message}\n`);
  process.exitCode = 1;
}
