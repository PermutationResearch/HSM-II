import assert from 'node:assert/strict';
import { chmod, mkdir, mkdtemp, readFile, stat, writeFile, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { spawnSync } from 'node:child_process';
import { test } from 'node:test';

const root = new URL('..', import.meta.url).pathname.replace(/\/$/, '');
const installer = join(root, 'install.sh');
const image = 'fixture.example/company-os@sha256:' + 'a'.repeat(64);
const providerKey = 'sk-or-v1-' + 'k'.repeat(48);

function run(args, env = {}) {
  return spawnSync('bash', [installer, ...args], {
    cwd: root,
    encoding: 'utf8',
    env: { ...process.env, ...env },
  });
}

async function createStartedSecureFixture(boundary, gatewayStatus = 'healthy') {
  const directory = await mkdtemp(join(tmpdir(), 'hsm-credential-started-'));
  const keyFile = join(directory, 'provider-key');
  const installDir = join(directory, 'install');
  await writeFile(keyFile, `${providerKey}\n`, { mode: 0o600 });
  const prepared = run([
    '--dir', installDir,
    '--image', image,
    '--profile', 'full',
    '--credential-gateway',
    '--provider-key-file', keyFile,
    '--no-start',
    '--no-open',
  ], { DEFAULT_LLM_MODEL: 'openai/gpt-oss-120b:free' });
  assert.equal(prepared.status, 0, prepared.stderr || prepared.stdout);

  const fakeBin = join(directory, 'fake-bin');
  const captureFile = join(directory, 'compose-env-capture');
  await mkdir(fakeBin);
  await writeFile(join(fakeBin, 'docker'), `#!/usr/bin/env bash
if [[ "\${1:-}" == "compose" ]]; then
  printf '%s|%s|%s|%s|%s|%s|%s|%s\\n' "\${COMPANY_OS_PROFILE:-}" "\${HSM_CREDENTIAL_GATEWAY_TOKEN:-}" "\${HSM_CREDENTIAL_GATEWAY_SECRETS_DIR:-}" "\${OPENROUTER_API_KEY:-}" "\${DEFAULT_LLM_MODEL:-}" "\${COMPANY_OS_IMAGE:-}" "\${HSM_OPTIONAL_BACKGROUND_WORKERS:-}" "\${COMPOSE_PROJECT_NAME:-}" >> "\${FAKE_CAPTURE:-/dev/null}"
  if [[ " $* " == *" ps -q credential-gateway "* ]]; then printf 'gateway-id\\n'; fi
  if [[ " $* " == *" ps -q api "* ]]; then printf 'api-id\\n'; fi
  exit 0
fi
if [[ "\${1:-}" == "inspect" ]]; then printf '%s\\n' '${gatewayStatus}'; exit 0; fi
exit 0
`, 'utf8');
  await writeFile(join(fakeBin, 'curl'), `#!/usr/bin/env bash
url="\${@: -1}"
case "$url" in
  */api/company/health) printf '%s\\n' '{"postgres_configured":true,"postgres_ok":true}' ;;
  */api/health) printf '%s\\n' '${boundary}' ;;
  */api/company/companies) printf '%s\\n' '{}' ;;
  *) exit 0 ;;
esac
`, 'utf8');
  await chmod(join(fakeBin, 'docker'), 0o755);
  await chmod(join(fakeBin, 'curl'), 0o755);
  return { directory, installDir, fakeBin, captureFile };
}

function mode(value) {
  return value.mode & 0o777;
}

test('credential gateway installer keeps provider key outside env and Compose API config', async (t) => {
  const directory = await mkdtemp(join(tmpdir(), 'hsm-credential-install-'));
  const keyFile = join(directory, 'provider-key');
  const installDir = join(directory, 'install');
  await writeFile(keyFile, `${providerKey}\n`, { mode: 0o600 });
  try {
    const fresh = run([
      '--dir', installDir,
      '--image', image,
      '--profile', 'full',
      '--credential-gateway',
      '--provider-key-file', keyFile,
      '--no-start',
      '--no-open',
    ], { DEFAULT_LLM_MODEL: 'openai/gpt-oss-120b:free' });
    assert.equal(fresh.status, 0, fresh.stderr || fresh.stdout);
    assert.doesNotMatch(`${fresh.stdout}${fresh.stderr}`, new RegExp(providerKey));

    const envText = await readFile(join(installDir, '.env'), 'utf8');
    const overlay = await readFile(join(installDir, 'docker-compose.credential-gateway.yml'), 'utf8');
    const installedKey = await readFile(join(installDir, 'secrets', 'openrouter-key'), 'utf8');
    const token = envText.match(/^HSM_CREDENTIAL_GATEWAY_TOKEN=(.+)$/m)?.[1];
    const projectName = envText.match(/^COMPOSE_PROJECT_NAME=(.+)$/m)?.[1];
    assert.match(token ?? '', /^hsmgw_[0-9a-f]{48}$/);
    assert.match(projectName ?? '', /^company-os-secured-[0-9a-f]{12}$/);
    assert.equal(installedKey, `${providerKey}\n`);
    assert.equal(mode(await stat(join(installDir, 'secrets'))), 0o700);
    assert.equal(mode(await stat(join(installDir, 'secrets', 'openrouter-key'))), 0o400);
    assert.equal(mode(await stat(join(installDir, 'secrets', 'gateway-token'))), 0o400);
    assert.doesNotMatch(envText, new RegExp(providerKey));
    assert.doesNotMatch(overlay, new RegExp(providerKey));
    assert.match(envText, /^OPENROUTER_API_KEY=hsmgw_[0-9a-f]{48}$/m);
    assert.match(envText, /^OPENROUTER_BASE_URL=http:\/\/credential-gateway:3850\/api\/v1$/m);
    assert.match(envText, /^OPENROUTER_API_BASE=http:\/\/credential-gateway:3850\/api\/v1$/m);
    assert.match(envText, /^HSM_LLM_PROVIDER_ORDER=openrouter$/m);

    assert.match(overlay, /postgres:\n\s+networks: \[control\]/);
    assert.match(overlay, /api:\n\s+networks: \[control\]/);
    assert.match(overlay, /console:\n\s+networks: \[control\]/);
    assert.match(overlay, /control:\n\s+internal: true/);
    assert.match(overlay, /credential-gateway:\n[\s\S]*healthcheck:/);
    assert.match(overlay, /credential-gateway:\n[\s\S]*cap_drop: \[ALL\]/);
    assert.match(overlay, /credential-gateway:\n[\s\S]*read_only: true/);
    assert.match(overlay, /credential-gateway:\n[\s\S]*security_opt: \[no-new-privileges:true\]/);
    assert.match(overlay, /credential-gateway:\n[\s\S]*openrouter-key:\/run\/secrets\/openrouter-key:ro/);
    assert.match(overlay, /credential-gateway:\n[\s\S]*gateway-token:\/run\/secrets\/gateway-token:ro/);
    assert.doesNotMatch(overlay, /credential-gateway:\n[\s\S]*ports:/);
    assert.match(overlay, /credential-gateway:\n[\s\S]*condition: service_healthy/);
    assert.doesNotMatch(overlay, /docker\.sock|\/app\/data|\/app\/logs|\/home\/hsm/);

    const composeVersion = spawnSync('docker', ['compose', 'version'], { encoding: 'utf8' });
    if (composeVersion.status !== 0) {
      t.skip('docker compose CLI unavailable for resolved configuration assertions');
    } else {
      const resolved = spawnSync('docker', [
        'compose', '--project-directory', installDir, '--env-file', join(installDir, '.env'),
        '-f', join(installDir, 'docker-compose.company-os.yml'),
        '-f', join(installDir, 'docker-compose.credential-gateway.yml'),
        'config', '--format', 'json',
      ], { encoding: 'utf8' });
      assert.equal(resolved.status, 0, resolved.stderr || resolved.stdout);
      const config = JSON.parse(resolved.stdout);
      const api = config.services.api;
      const gateway = config.services['credential-gateway'];
      assert.match(config.name, /^company-os-secured-[0-9a-f]{12}$/);
      assert.deepEqual(Object.keys(api.networks), ['control']);
      assert.equal(config.networks.control.internal, true);
      assert.deepEqual(api.depends_on['credential-gateway'].condition, 'service_healthy');
      assert.equal(gateway.ports, undefined);
      assert.equal(gateway.read_only, true);
      assert.deepEqual(gateway.cap_drop, ['ALL']);
      assert.deepEqual(gateway.security_opt, ['no-new-privileges:true']);
      assert.deepEqual(gateway.environment.HSM_CREDENTIAL_GATEWAY_KEY_FILE, '/run/secrets/openrouter-key');
      assert.deepEqual(gateway.environment.HSM_CREDENTIAL_GATEWAY_TOKEN_FILE, '/run/secrets/gateway-token');
      assert.equal(gateway.volumes.length, 2);
      assert.deepEqual(gateway.volumes.map((mount) => mount.target).sort(), ['/run/secrets/gateway-token', '/run/secrets/openrouter-key']);
      assert.ok(gateway.volumes.every((mount) => mount.type === 'bind' && mount.read_only === true));
      assert.ok(api.volumes.every((mount) => mount.type === 'volume'));
      assert.equal(api.environment.OPENROUTER_BASE_URL, 'http://credential-gateway:3850/api/v1');
      assert.equal(api.environment.OPENROUTER_API_BASE, 'http://credential-gateway:3850/api/v1');
      assert.match(api.environment.OPENROUTER_API_KEY, /^hsmgw_[0-9a-f]{48}$/);
      assert.equal(config.services.console.environment.HSM_CONSOLE_CODE_AGENT, 'hsm_native_worker');
      assert.doesNotMatch(JSON.stringify(config), new RegExp(providerKey));
    }

    const repeat = run(['--dir', installDir, '--no-start', '--no-open']);
    assert.equal(repeat.status, 0, repeat.stderr || repeat.stdout);
    assert.equal(await readFile(join(installDir, 'secrets', 'openrouter-key'), 'utf8'), `${providerKey}\n`);
    assert.equal((await readFile(join(installDir, '.env'), 'utf8')).match(/^HSM_CREDENTIAL_GATEWAY_TOKEN=(.+)$/m)?.[1], token);
    assert.equal((await readFile(join(installDir, '.env'), 'utf8')).match(/^COMPOSE_PROJECT_NAME=(.+)$/m)?.[1], projectName);

    const secondInstall = join(directory, 'install-two');
    const second = run([
      '--dir', secondInstall,
      '--image', image,
      '--profile', 'full',
      '--credential-gateway',
      '--provider-key-file', keyFile,
      '--no-start',
      '--no-open',
    ], { DEFAULT_LLM_MODEL: 'openai/gpt-oss-120b:free' });
    assert.equal(second.status, 0, second.stderr || second.stdout);
    const secondEnv = await readFile(join(secondInstall, '.env'), 'utf8');
    const secondProjectName = secondEnv.match(/^COMPOSE_PROJECT_NAME=(.+)$/m)?.[1];
    assert.match(secondProjectName ?? '', /^company-os-secured-[0-9a-f]{12}$/);
    assert.notEqual(secondProjectName, projectName);

    const repeatWithKey = run([
      '--dir', installDir,
      '--profile', 'full',
      '--credential-gateway',
      '--provider-key-file', keyFile,
      '--no-start',
      '--no-open',
    ], { DEFAULT_LLM_MODEL: 'openai/gpt-oss-120b:free' });
    assert.equal(repeatWithKey.status, 0, repeatWithKey.stderr || repeatWithKey.stdout);

    const downgrade = run(['--dir', installDir, '--profile', 'companion', '--no-start', '--no-open']);
    assert.notEqual(downgrade.status, 0);
    assert.match(`${downgrade.stdout}${downgrade.stderr}`, /refusing to change it silently|profile/);
  } finally {
    await rm(directory, { recursive: true, force: true });
  }
});

test('started secure installs require boundary attestation and healthy gateway', async () => {
  const cases = [
    {
      name: 'legacy health is rejected',
      boundary: '{"status":"ok"}',
      gatewayStatus: 'healthy',
      expectedStatus: 1,
      expectedOutput: /credential boundary health contract was not satisfied/,
    },
    {
      name: 'valid attestation starts',
      boundary: '{"status":"ok","credential_boundary":"openrouter-gateway-v1","credential_boundary_valid":true,"credential_boundary_native_worker_backend":"hsm_native_worker"}',
      gatewayStatus: 'healthy',
      expectedStatus: 0,
      expectedOutput: /Company OS is running|gateway\s+healthy/,
    },
    {
      name: 'unhealthy gateway is rejected',
      boundary: '{"status":"ok","credential_boundary":"openrouter-gateway-v1","credential_boundary_valid":true,"credential_boundary_native_worker_backend":"hsm_native_worker"}',
      gatewayStatus: 'unhealthy',
      expectedStatus: 1,
      expectedOutput: /credential gateway is not healthy/,
    },
  ];
  for (const scenario of cases) {
    const fixture = await createStartedSecureFixture(scenario.boundary, scenario.gatewayStatus);
    try {
      const result = run(['--dir', fixture.installDir, '--no-open'], {
        PATH: `${fixture.fakeBin}:${process.env.PATH ?? ''}`,
        FAKE_CAPTURE: fixture.captureFile,
        COMPANY_OS_PROFILE: 'companion',
        HSM_CREDENTIAL_GATEWAY_TOKEN: 'hsmgw_ffffffffffffffffffffffffffffffffffffffffffffffff',
        HSM_CREDENTIAL_GATEWAY_SECRETS_DIR: '/ambient/secrets',
        COMPOSE_PROJECT_NAME: 'ambient-project',
        OPENROUTER_API_KEY: 'hsmgw_eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee',
        DEFAULT_LLM_MODEL: 'ambient/model',
        HSM_OPTIONAL_BACKGROUND_WORKERS: '1',
      });
      assert.equal(result.status, scenario.expectedStatus, `${scenario.name}: ${result.stderr}`);
      assert.match(`${result.stdout}${result.stderr}`, scenario.expectedOutput);
      if (scenario.expectedStatus !== 0) {
        assert.doesNotMatch(result.stdout, /Company OS is running/);
      }
      if (scenario.expectedStatus === 0) {
        assert.match(result.stdout, /--env-file/);
        assert.match(result.stdout, /docker-compose\.credential-gateway\.yml/);
        assert.match(result.stdout, /@sha256:YOUR_REVIEWED_DIGEST/);
      }
      const composeCapture = await readFile(fixture.captureFile, 'utf8');
      assert.match(composeCapture, /^\|{7}$/m);
    } finally {
      await rm(fixture.directory, { recursive: true, force: true });
    }
  }
});

test('credential gateway installer rejects invalid input before creating an install', async () => {
  const directory = await mkdtemp(join(tmpdir(), 'hsm-credential-install-invalid-'));
  const keyFile = join(directory, 'provider-key');
  const installDir = join(directory, 'install');
  await writeFile(keyFile, '', { mode: 0o600 });
  try {
    const result = run([
      '--dir', installDir,
      '--image', image,
      '--profile', 'full',
      '--credential-gateway',
      '--provider-key-file', keyFile,
      '--no-start',
      '--no-open',
    ], { DEFAULT_LLM_MODEL: 'openai/gpt-oss-120b:free' });
    assert.notEqual(result.status, 0);
    assert.match(`${result.stdout}${result.stderr}`, /provider key input/);
    await assert.rejects(stat(installDir));
  } finally {
    await rm(directory, { recursive: true, force: true });
  }
});

test('credential gateway key validation rejects controls, whitespace, and short tokens', async () => {
  const directory = await mkdtemp(join(tmpdir(), 'hsm-credential-install-key-contract-'));
  const invalidKeys = [
    Buffer.from(`${'sk-or-v1-' + 'k'.repeat(40)} \n`),
    Buffer.concat([Buffer.from('sk-or-v1-' + 'k'.repeat(40)), Buffer.from([0x01]), Buffer.from('\n')]),
    Buffer.from('sk-or-v1-short\n'),
    Buffer.from(`${'sk-or-v1-' + 'k'.repeat(40)}\n\n`),
  ];
  try {
    for (const [index, contents] of invalidKeys.entries()) {
      const keyFile = join(directory, `provider-key-${index}`);
      const installDir = join(directory, `install-${index}`);
      await writeFile(keyFile, contents, { mode: 0o600 });
      const result = run([
        '--dir', installDir,
        '--image', image,
        '--profile', 'full',
        '--credential-gateway',
        '--provider-key-file', keyFile,
        '--no-start',
        '--no-open',
      ], { DEFAULT_LLM_MODEL: 'openai/gpt-oss-120b:free' });
      assert.notEqual(result.status, 0, `invalid key case ${index} unexpectedly passed`);
      await assert.rejects(stat(installDir));
    }
  } finally {
    await rm(directory, { recursive: true, force: true });
  }
});

test('credential gateway cannot be enabled over an unsealed install', async () => {
  const directory = await mkdtemp(join(tmpdir(), 'hsm-credential-install-unsealed-'));
  const keyFile = join(directory, 'provider-key');
  const installDir = join(directory, 'install');
  await writeFile(keyFile, `${providerKey}\n`, { mode: 0o600 });
  await mkdirInstall(installDir);
  await writeFile(join(installDir, '.env'), 'COMPANY_OS_PROFILE=full\n', { mode: 0o600 });
  try {
    const result = run([
      '--dir', installDir,
      '--profile', 'full',
      '--credential-gateway',
      '--provider-key-file', keyFile,
      '--no-start',
      '--no-open',
    ], { DEFAULT_LLM_MODEL: 'openai/gpt-oss-120b:free' });
    assert.notEqual(result.status, 0);
    assert.match(`${result.stdout}${result.stderr}`, /unsealed install/);
    assert.equal(await readFile(join(installDir, '.env'), 'utf8'), 'COMPANY_OS_PROFILE=full\n');
  } finally {
    await rm(directory, { recursive: true, force: true });
  }
});

async function mkdirInstall(path) {
  await mkdir(path, { recursive: true });
}

test('credential gateway installs write finite model-gateway ceilings into .env', async () => {
  const directory = await mkdtemp(join(tmpdir(), 'hsm-credential-ceilings-'));
  const keyFile = join(directory, 'provider-key');
  const installDir = join(directory, 'install');
  await writeFile(keyFile, `${providerKey}\n`, { mode: 0o600 });
  try {
    const result = run([
      '--dir', installDir,
      '--image', image,
      '--profile', 'full',
      '--credential-gateway',
      '--provider-key-file', keyFile,
      '--no-start',
      '--no-open',
    ], { DEFAULT_LLM_MODEL: 'openai/gpt-oss-120b:free' });
    assert.equal(result.status, 0, result.stderr || result.stdout);
    const envText = await readFile(join(installDir, '.env'), 'utf8');
    for (const name of [
      'HSM_GATEWAY_DEFAULT_DAILY_SPEND_CAP_USD',
      'HSM_GATEWAY_DEFAULT_MONTHLY_SPEND_CAP_USD',
      'HSM_GATEWAY_DEFAULT_MAX_THREAD_TURNS',
      'HSM_GATEWAY_DEFAULT_MAX_COMPLETION_TOKENS_PER_RUN',
    ]) {
      const match = envText.match(new RegExp(`^${name}=(.*)$`, 'm'));
      assert.ok(match, `${name} must be written; an absent gateway ceiling is unbounded`);
      assert.ok(Number(match[1]) > 0, `${name} must be a finite positive number`);
    }
    const price = envText.match(/^HSM_LLM_PRICE_PER_1K_OUTPUT_TOKENS_USD=(.*)$/m);
    assert.ok(price && Number.isFinite(Number(price[1])) && Number(price[1]) >= 0, 'secured .env must carry a finite output price');
  } finally {
    await rm(directory, { recursive: true, force: true });
  }
});
