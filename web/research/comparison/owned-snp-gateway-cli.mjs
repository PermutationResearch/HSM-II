import { readFileSync, statSync } from 'node:fs';
import { isAbsolute } from 'node:path';
import { createOwnedSnpGateway } from './owned-snp-gateway.mjs';

function required(name) {
  const value = process.env[name];
  if (!value) throw Error(`${name} is required`);
  return value;
}

function checkPrivateFile(path) {
  if (!isAbsolute(path)) throw Error('Private key and credential files require absolute paths');
  if ((statSync(path).mode & 0o077) !== 0) throw Error('Private key and credential files must not be accessible to group or others');
}

try {
  const keyPath = required('OWN_SNP_TLS_KEY_FILE');
  checkPrivateFile(keyPath);
  const credentialPath = required('OWN_SNP_CREDENTIAL_FILE');
  checkPrivateFile(credentialPath);
  const apiKey = readFileSync(credentialPath, 'utf8').trim();
  const port = Number(process.env.OWN_SNP_PORT ?? '8443');
  if (!Number.isInteger(port) || port < 0 || port > 65535) throw Error('OWN_SNP_PORT must be a valid port');
  const gateway = createOwnedSnpGateway({
    certPath: required('OWN_SNP_TLS_CERT_FILE'), keyPath,
    quoteBinary: required('OWN_SNP_QUOTE_BINARY'), apiKey,
    allowedModels: required('OWN_SNP_ALLOWED_MODELS').split(',').map(s => s.trim()).filter(Boolean),
    inferenceOrigin: required('OWN_SNP_INFERENCE_ORIGIN'),
    maxOutputTokens: Number(required('OWN_SNP_MAX_OUTPUT_TOKENS')),
  });
  gateway.on('error', () => { process.stderr.write('Guest gateway could not start\n'); process.exitCode = 1; });
  gateway.listen(port, process.env.OWN_SNP_BIND_HOST || '127.0.0.1', () => process.stdout.write(`Guest gateway listening on port ${gateway.address().port}\n`));
  process.on('SIGTERM', () => gateway.close());
  process.on('SIGINT', () => gateway.close());
} catch (error) {
  process.stderr.write(`${error.message}\n`);
  process.exitCode = 1;
}
